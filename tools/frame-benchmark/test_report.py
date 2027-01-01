import copy
from pathlib import Path
import tempfile
import unittest

from report import assess, compare, display_intervals, metrics, summarize


class ReportTests(unittest.TestCase):
    def test_nearest_rank_and_missing_values(self):
        self.assertEqual(metrics(list(range(1, 101))),
                         {"count": 100, "p50": 50, "p95": 95, "p99": 99})
        self.assertIsNone(metrics([]))
        with self.assertRaises(ValueError):
            metrics([-1])

    def test_capture_filters_pid_chain_and_warmup_and_counts_dropped(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "trace.csv"
            path.write_text(
                "ProcessID,SwapChainAddress,DisplayedTime\n"
                "83,0x3,9\n22,0x4,9\n22,0x1,7\n"
                "22,0x1,5.25\n22,0x1,NA\n22,0x1,5.00\n22,0x1,NA\n",
                encoding="utf-8",
            )
            self.assertEqual(display_intervals(path, 22, "0x1", 1, 4), ([5_250_000, 5_000_000], 1))
            with self.assertRaises(ValueError):
                display_intervals(path, 22, None, 1, 4)
            with self.assertRaises(ValueError):
                display_intervals(path, 22, "0x1", 1, 5)

    def test_tail_keeps_last_measured_duration(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "tail.csv"
            path.write_text("ProcessID,SwapChainAddress,DisplayedTime\n"
                            "22,0x1,4\n22,0x1,5\n22,0x1,6\n"
                            + "22,0x1,7\n" * 14, encoding="utf-8")
            self.assertEqual(display_intervals(path, 22, None, 1, 2, 16),
                             ([5_000_000, 6_000_000], 0))
            with self.assertRaises(ValueError):
                display_intervals(path, 22, None, 1, 16, 16)

    def run_data(self):
        sample = {"app_interval_ns": 5_000_000, "scene_cpu_ns": 200_000,
                  "surface_ns": 25_000, "renderer_cpu_ns": 800_000,
                  "gpu_wait_ns": 3_000_000, "full_frame_ns": 4_000_000}
        return {
            "mode": "work", "engine_version": "test", "run_id": "test-run",
            "scene": "sprites", "target_os": "windows",
            "release": True, "size": [1920, 1080], "present_mode": "Immediate",
            "device": {"device_type": "DiscreteGpu", "name": "GPU", "backend": "Vulkan",
                       "driver_info": "1.2", "refresh_millihertz": 200000},
            "warmup": 1, "skipped": 0, "pid": 42,
            "counts": {"sprites": 10000, "lights": 0, "occluders": 0, "particles": 0},
            "samples": [sample] * 1002, "main_pass_ns": [500_000] * 1002, "shadow_mask_ns": [],
        }

    def test_hardware_qualification_and_strict_five_percent(self):
        raw = self.run_data()
        baseline = summarize(raw)
        self.assertTrue(baseline["qualified"])
        self.assertTrue(assess([dict(baseline, run_id=f"run-{i}") for i in range(3)])["passed"])
        candidate = copy.deepcopy(baseline)

        def evaluate():
            return compare([dict(baseline, run_id=f"base-{i}") for i in range(3)],
                           [dict(candidate, run_id=f"next-{i}") for i in range(3)])

        candidate["metrics"]["full_frame_ns"]["p95"] = 4_200_000
        self.assertTrue(evaluate()["passed"])
        candidate["metrics"]["full_frame_ns"]["p95"] += 1
        self.assertFalse(evaluate()["passed"])
        candidate["metrics"]["full_frame_ns"]["p95"] = 4_000_000
        candidate["metrics"]["main_pass_ns"]["p99"] = 530_000
        self.assertTrue(evaluate()["metrics"]["main_pass_ns.p99"]["regression"])
        with self.assertRaises(ValueError):
            compare([baseline] * 3, [candidate] * 3)
        candidate["metrics"]["full_frame_ns"]["p99"] = 5_000_001
        self.assertFalse(assess([dict(candidate, run_id=f"run-{i}") for i in range(3)])["passed"])
        raw["main_pass_ns"] = [0] * 1002
        self.assertFalse(summarize(raw)["qualified"])
        raw["samples"] = [{}] * 1002
        with self.assertRaises(KeyError):
            summarize(raw)

    def test_mixed_effects_workload_is_distinct(self):
        raw = self.run_data()
        raw.update(scene="mixed-effects", counts={"sprites": 10003, "lights": 4,
                                                  "occluders": 96, "particles": 10000})
        raw["shadow_mask_ns"] = [90000] * len(raw["samples"])
        report = summarize(raw)
        self.assertTrue(report["qualified"])
        self.assertEqual(report["config"]["scene"], "mixed-effects")
        raw["scene"] = "mixed"
        with self.assertRaises(ValueError):
            summarize(raw)

    def test_display_budget_and_wrong_refresh(self):
        raw = self.run_data()
        raw.update(mode="display", present_mode="Fifo", main_pass_ns=[])
        sample = {key: None for key in raw["samples"][0]}
        sample.update(app_interval_ns=5_000_000, scene_cpu_ns=200_000)
        raw["samples"] = [sample] * 1002
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "trace.csv"
            path.write_text("ProcessID,SwapChainAddress,DisplayedTime\n" +
                            "42,0x1,5.000\n" * 1001 + "42,0x1,7.600\n" +
                            "42,0x1,NA\n", encoding="utf-8")
            result = summarize(raw, path, 200)
            self.assertTrue(result["qualified"])
            self.assertEqual(result["limits"]["display_ns.p99"], 5_500_000)
            self.assertEqual(result["metrics"]["long_intervals"]["count"], 1)
            raw["device"]["refresh_millihertz"] = 60000
            self.assertFalse(summarize(raw, path, 60)["qualified"])


if __name__ == "__main__":
    unittest.main()
