"""Paired TCP+TLS / QUIC platformer experiment. Each endpoint pair is isolated."""

import argparse
import json
from pathlib import Path
import statistics
import subprocess
import sys

from measure import PROFILES, measure

REQUIRED_LOSS_PROFILES = ("loss", "stress")


def has_usable_samples(run):
    offered = run["snapshot_hz"] * run["sample_seconds"]
    observed = run["snapshot_gap_ms"]["count"]
    if (run["netem_drops"] <= 0 or run["replay_steps"] <= 0
            or run["sample_seconds"] < run["requested_seconds"] - 1.05
            or run["input_to_ack_ms"]["count"] == 0
            or run["server_tick_wall_ms"]["count"] == 0
            or observed < 0.75 * offered or run["snapshot_tail_age_ms"] > 1000):
        return False
    if run["transport"] == "quic":
        deltas = run["delta_snapshots_received"]
        return run["full_snapshots_received"] > 0 and deltas >= 0.5 * observed
    return True


def summarize(results):
    details = {}
    for hz in sorted({item["simulation_hz"] for item in results}):
        for profile in REQUIRED_LOSS_PROFILES:
            pair = {
                transport: [run for run in results if run["profile"] == profile
                            and run["simulation_hz"] == hz and run["transport"] == transport]
                for transport in ("tcp", "quic")
            }
            tcp, quic = pair["tcp"], pair["quic"]
            requested = {run["requested_seconds"] for run in tcp + quic}
            repetitions = [{run["repeat"] for run in runs} for runs in (tcp, quic)]
            if (not tcp or len(tcp) != len(quic) or len(requested) != 1
                    or repetitions[0] != repetitions[1] or len(repetitions[0]) != len(tcp)
                    or not all(has_usable_samples(run) for run in tcp + quic)):
                details[f"{profile}-{hz}"] = {"accepted": False, "reason": "incomplete comparison"}
                continue
            def values(runs):
                median = lambda fn: statistics.median(map(fn, runs))
                return {
                    "gap_p99_ms": median(lambda run: run["snapshot_gap_ms"]["p99"]),
                    "pauses": sum(run["snapshot_gaps_over_150ms"] for run in runs),
                    "cpu_seconds_per_second": median(lambda run: run["cpu_seconds_per_second"]),
                    "bytes_per_second": median(lambda run: run["transmit_bytes_per_second"]),
                    "ack_p95_ms": median(lambda run: run["input_to_ack_ms"]["p95"]),
                    "tick_p99_ms": median(lambda run: run["server_tick_wall_ms"]["p99"]),
                }
            base, trial = values(tcp), values(quic)
            thresholds = {"gap_p99_ms": .8, "pauses": .8, "cpu_seconds_per_second": 1.1,
                          "bytes_per_second": 1.1, "ack_p95_ms": 1.1}
            passed = {key: base[key] > 0 and trial[key] <= base[key] * limit
                      for key, limit in thresholds.items()}
            tick_budget = 500 / hz
            tick_passed = max(base["tick_p99_ms"], trial["tick_p99_ms"]) <= tick_budget
            details[f"{profile}-{hz}"] = {"accepted": all(passed.values()) and tick_passed,
                                       "tcp": base, "quic": trial, "thresholds_passed": passed,
                                       "tick_budget_ms": tick_budget, "tick_budget_passed": tick_passed}
    # A shorter pilot provides data but is ineligible for promotion.
    standard = all(
        len([run for run in results if run["profile"] == profile
             and run["simulation_hz"] == hz and run["transport"] == transport
             and run["requested_seconds"] >= 60]) >= 3
        for profile in REQUIRED_LOSS_PROFILES for hz in (20, 60) for transport in ("tcp", "quic")
    )
    accepted = bool(details) and standard and all(item["accepted"] for item in details.values())
    return {"selected": "quic" if accepted else "tcp", "full_matrix": standard, "profiles": details}


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "one":
        directory, client, profile, hz, seconds, parent_fd, options = sys.argv[2:]
        directory = Path(directory)
        options = json.loads(options)
        if not options:
            raise ValueError("experiment options are required")
        data = measure(directory, client, profile, int(hz), int(seconds), int(parent_fd), options)
        (directory / "metrics.json").write_text(json.dumps(data, indent=2) + "\n")
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("server", type=Path)
    parser.add_argument("client", type=Path)
    parser.add_argument("identity", type=Path)
    parser.add_argument("--profiles", nargs="+", choices=PROFILES, default=list(PROFILES))
    parser.add_argument("--hz", nargs="+", type=int, choices=(20, 60), default=[20, 60])
    parser.add_argument("--seconds", type=int, default=60)
    parser.add_argument("--repeats", type=int, default=3)
    args = parser.parse_args()
    if not 5 <= args.seconds <= 120 or not 1 <= args.repeats <= 20:
        parser.error("seconds must be 5–120 and repeats must be 1–20")
    output = args.output.resolve()
    output.mkdir()
    with open("/proc/self/ns/net", "rb") as parent:
        results = []
        for profile in args.profiles:
            for repeat in range(1, args.repeats + 1):
                order = ("tcp", "quic") if repeat % 2 else ("quic", "tcp")
                for hz in args.hz:
                    for transport in order:
                        directory = output / f"{transport}-{profile}-{hz}-{repeat}"
                        directory.mkdir()
                        options = dict(transport=transport, seed=22100 + repeat,
                                       server=str(args.server.resolve()), identity=str(args.identity.resolve()))
                        print(f"{transport}: {profile}, {hz}Hz, pair {repeat}", flush=True)
                        subprocess.run(
                            ["unshare", "-Urn", sys.executable, __file__, "one", str(directory),
                             str(args.client.resolve()), profile, str(hz), str(args.seconds),
                             str(parent.fileno()), json.dumps(options)],
                            pass_fds=(parent.fileno(),), check=True,
                        )
                        results.append({"profile": profile, "repeat": repeat,
                                        **json.loads((directory / "metrics.json").read_text())})
                        (output / "metrics.json").write_text(json.dumps(results, indent=2) + "\n")
                        (output / "decision.json").write_text(json.dumps(summarize(results), indent=2) + "\n")


if __name__ == "__main__":
    main()
