import unittest
from unittest.mock import patch

from ab import summarize
from measure import measure


def run(profile, hz, transport, loss, pause_count, gap, cpu=1, rate=1, ack=1):
    return {
        "profile": profile, "simulation_hz": hz, "transport": transport,
        "sample_seconds": 59, "requested_seconds": 60, "snapshot_hz": 20,
        "server_tick_wall_ms": {"p99": 1, "count": 1100},
        "snapshot_tail_age_ms": 50, "full_snapshots_received": 60, "delta_snapshots_received": 1100,
        "netem_drops": loss, "replay_steps": 1,
        "cpu_seconds_per_second": cpu, "transmit_bytes_per_second": rate,
        "snapshot_gap_ms": {"p99": gap, "count": 1100}, "snapshot_gaps_over_150ms": pause_count,
        "input_to_ack_ms": {"p95": ack, "count": 100},
    }


class Acceptance(unittest.TestCase):
    def matrix(self, **options):
        return [
            dict(item, repeat=repeat)
            for profile in ("loss", "stress")
            for hz in (20, 60)
            for repeat in range(3)
            for item in (run(profile, hz, "tcp", 10, 10, 100),
                         run(profile, hz, "quic", 10, 8, 80, **options))
        ]

    def test_exact_thresholds_pass_in_complete_matrix(self):
        result = summarize(self.matrix(cpu=1.1, rate=1.1, ack=1.1))
        self.assertEqual(result["selected"], "quic")

    def test_above_cpu_threshold_fails(self):
        self.assertEqual(summarize(self.matrix(cpu=1.1001))["selected"], "tcp")

    def test_zero_pauses_and_missing_samples_fail(self):
        data = self.matrix()
        for item in data:
            item["snapshot_gaps_over_150ms"] = 0
        self.assertEqual(summarize(data)["selected"], "tcp")
        data = self.matrix()
        data[1]["netem_drops"] = 0
        self.assertEqual(summarize(data)["selected"], "tcp")

    def test_stalled_or_reliable_only_quic_is_ineligible(self):
        for field, value in (("snapshot_gap_ms", {"p99": 1, "count": 1}),
                             ("snapshot_tail_age_ms", 3000),
                             ("delta_snapshots_received", 0)):
            data = self.matrix()
            data[1][field] = value
            result = summarize(data)
            self.assertEqual(result["profiles"]["loss-20"]["reason"], "incomplete comparison")
            self.assertEqual(result["selected"], "tcp")

    def test_server_tick_budget_blocks_promotion(self):
        data = self.matrix()
        for item in data:
            if item["simulation_hz"] == 60 and item["transport"] == "quic":
                item["server_tick_wall_ms"]["p99"] = 9
        result = summarize(data)
        self.assertFalse(result["profiles"]["loss-60"]["tick_budget_passed"])
        self.assertEqual(result["selected"], "tcp")

    def test_host_namespace_is_rejected_before_touching_network(self):
        with open("/proc/self/ns/net", "rb") as namespace, patch("measure.subprocess.run") as run:
            with self.assertRaisesRegex(RuntimeError, "isolated network namespace"):
                measure(None, None, "loss", 20, 5, namespace.fileno())
            run.assert_not_called()

    def test_pilot_fails_promotion(self):
        self.assertEqual(summarize(self.matrix()[:2])["selected"], "tcp")


if __name__ == "__main__":
    unittest.main()
