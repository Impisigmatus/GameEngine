"""Summarize frame-benchmark JSON, import PresentMon v2, and compare runs."""

import argparse
import csv
from decimal import Decimal, InvalidOperation
import json
from pathlib import Path
import statistics

MIN_SAMPLES = 1000
FRAME_KEYS = ("app_interval_ns", "scene_cpu_ns", "renderer_cpu_ns", "surface_ns",
              "gpu_wait_ns", "full_frame_ns")
WORK_REGRESSION = ("scene_cpu_ns", "renderer_cpu_ns", "gpu_wait_ns",
                   "full_frame_ns", "main_pass_ns", "shadow_mask_ns")
SCENES = {
    "sprites": {"sprites": 10000, "lights": 0, "occluders": 0, "particles": 0},
    "lights": {"sprites": 1, "lights": 4, "occluders": 96, "particles": 0},
    "particles": {"sprites": 1, "lights": 0, "occluders": 0, "particles": 10000},
    "mixed": {"sprites": 10000, "lights": 4, "occluders": 96, "particles": 10000},
}


def read_json(path):
    with path.open(encoding="utf-8-sig") as file:
        document = json.load(file)
    if document.get("schema") != 1:
        raise ValueError(f"{path}: unsupported schema")
    return document


def metrics(values):
    if not values:
        return None
    if any(type(value) is not int or value < 0 for value in values):
        raise ValueError("timings must be nonnegative integer nanoseconds")
    ordered = sorted(values)

    def percentile(percent):
        return ordered[(len(ordered) * percent + 99) // 100 - 1]

    return {"count": len(ordered), "p50": percentile(50),
            "p95": percentile(95), "p99": percentile(99)}


def display_intervals(path, pid, swapchain, warmup, count, tail=0):
    with path.open(encoding="utf-8-sig", newline="") as file:
        reader = csv.DictReader(file)
        required = {"ProcessID", "SwapChainAddress", "DisplayedTime"}
        if not required.issubset(reader.fieldnames or []):
            raise ValueError("expected PresentMon v2 CSV with display tracking enabled")
        rows = [row for row in reader if row["ProcessID"] == str(pid)]
    if not swapchain:
        chains = {row["SwapChainAddress"] for row in rows}
        if len(chains) != 1:
            raise ValueError("expected one swapchain for this PID; select one with --swapchain")
        swapchain, = chains
    rows = [row for row in rows if row["SwapChainAddress"] == swapchain]
    stop = warmup + count
    minimum = stop + int(tail > 0)
    if len(rows) < minimum:
        raise ValueError(f"incomplete PresentMon capture: expected at least {minimum} rows, got {len(rows)}")
    if len(rows) > stop + tail:
        raise ValueError("PresentMon captured extra rows; expected one swapchain with all warmup and measured frames")
    times = []
    dropped = 0
    # The last display duration has no guaranteed closing event.
    for row in rows[warmup:stop if tail else stop - 1]:
        raw = row["DisplayedTime"]
        if raw == "NA":
            dropped += 1
            continue
        try:
            duration = Decimal(raw)
            if not duration.is_finite() or duration <= 0:
                raise ValueError(f"invalid DisplayedTime: {raw!r}")
            times.append(round(duration * 1_000_000))
        except (InvalidOperation, TypeError) as error:
            raise ValueError(f"invalid DisplayedTime: {raw!r}") from error
    return times, dropped


def summarize(run, capture=None, hz=None, swapchain=None):
    if run["mode"] == "headless":
        if run["scenes"] != SCENES:
            raise ValueError("headless workload does not match the benchmark contract")
        return {"schema": 1, "mode": "headless", "scenes": run["scenes"]}
    expected = ({"sprites": 10003, "lights": 4, "occluders": 96, "particles": 10000}
                if run["scene"] == "mixed-effects" else SCENES.get(run["scene"]))
    if run["mode"] not in ("work", "display") or run["counts"] != expected:
        raise ValueError("invalid mode or scene counts")

    samples = run["samples"]
    if not samples:
        raise ValueError("run has no samples")
    config_keys = ("mode", "scene", "target_os", "release", "size", "present_mode",
                   "device", "counts", "warmup")
    config = {key: run[key] for key in config_keys}
    config["samples"] = len(samples)
    data = {}
    for key in FRAME_KEYS:
        values = [sample[key] for sample in samples]
        present = [value for value in values if value is not None]
        required = run["mode"] == "work" or key in FRAME_KEYS[:2]
        if len(present) != (len(samples) if required else 0):
            raise ValueError(f"incomplete frame metric: {key}")
        data[key] = metrics(present)
    for key in ("main_pass_ns", "shadow_mask_ns"):
        data[key] = metrics(run[key])

    qualified = (run["release"] and run["size"] == [1920, 1080]
                 and run["device"]["device_type"] in ("DiscreteGpu", "IntegratedGpu")
                 and all(run["device"].get(key) for key in ("name", "backend", "driver_info"))
                 and len(samples) >= MIN_SAMPLES and run["skipped"] == 0)
    limits = {}
    report = {"schema": 1, "mode": "summary", "config": config, "metrics": data,
              "limits": limits, "engine_version": run["engine_version"], "run_id": run["run_id"]}
    tracked = []
    if run["mode"] == "work":
        if capture or hz:
            raise ValueError("PresentMon and refresh rate apply only to display runs")
        limits.update({"full_frame_ns.p95": 4_500_000, "full_frame_ns.p99": 5_000_000})
        qualified = (qualified and run["present_mode"] == "Immediate"
                     and all(run["main_pass_ns"])
                     and data["main_pass_ns"] is not None
                     and data["main_pass_ns"]["count"] == len(samples)
                     and (not run["counts"]["lights"] or (
                         all(run["shadow_mask_ns"]) and
                         data["shadow_mask_ns"] is not None
                         and data["shadow_mask_ns"]["count"] == len(samples))))
        tracked = [f"{key}.{stat}" for key in WORK_REGRESSION if data[key] is not None
                   for stat in ("p95", "p99")]
    else:
        config["display_hz"] = hz
        if capture is not None and hz is not None:
            intervals, dropped = display_intervals(
                capture, run["pid"], swapchain, run["warmup"], len(samples),
                run.get("capture_tail_frames", 0))
            data["display_ns"] = metrics(intervals)
            report["dropped"] = dropped
            limits["display_ns.p99"] = 1_100_000_000 / hz
            limits["long_intervals.fraction"] = 0.001
            if intervals:
                long = sum(interval * hz > 1_500_000_000 for interval in intervals)
                data["long_intervals"] = {"fraction": long / len(intervals), "count": long}
            refresh = run["device"]["refresh_millihertz"]
            qualified = (qualified and run["target_os"] == "windows"
                         and run["present_mode"] == "Fifo" and len(intervals) >= MIN_SAMPLES
                         and refresh is not None and abs(refresh - hz * 1000) <= 500
                         and data["display_ns"]["p50"] * hz >= 900_000_000)
            tracked = list(limits)
        elif capture is not None or hz is not None:
            raise ValueError("provide both --presentmon and --hz")
        else:
            qualified = False
    report["qualified"] = qualified
    report["tracked"] = tracked
    return report


def value(run, metric):
    key, stat = metric.split(".")
    return (run["metrics"].get(key) or {}).get(stat)


def validate_series(runs):
    if any(run["mode"] != "summary" for run in runs):
        raise ValueError("comparison requires summarized runs")
    if len({run["run_id"] for run in runs}) != len(runs):
        raise ValueError("comparison requires independent runs")
    first = runs[0]
    if any(any(run[key] != first[key] for key in ("config", "limits", "tracked")) for run in runs):
        raise ValueError("run configurations differ")
    if not all(run["qualified"] for run in runs):
        raise ValueError("hardware comparison requires complete, qualified runs")
    return first


def assess(runs):
    if len(runs) != 3:
        raise ValueError("assessment requires three summaries")
    first = validate_series(runs)
    results = {}
    for metric, limit in first["limits"].items():
        median = statistics.median(value(run, metric) for run in runs)
        results[metric] = {"median": median, "limit": limit, "over_budget": median > limit}
    return {"schema": 1, "mode": "assessment", "metrics": results,
            "passed": all(not entry["over_budget"] for entry in results.values())}


def compare(baseline, candidate):
    if len(baseline) != 3 or len(candidate) != 3:
        raise ValueError("comparison requires three baseline and three candidate summaries")
    first = validate_series(baseline + candidate)
    results = {}
    for metric in first["tracked"]:
        limit = first["limits"].get(metric)
        before = statistics.median(value(run, metric) for run in baseline)
        after = statistics.median(value(run, metric) for run in candidate)
        # Compare decimal values so exactly 5% is accepted.
        regression = Decimal(str(after)) * 100 > Decimal(str(before)) * 105
        results[metric] = {"baseline_median": before, "candidate_median": after,
                           "limit": limit, "regression": regression,
                           "over_budget": limit is not None and after > limit}
    return {"schema": 1, "mode": "comparison", "metrics": results,
            "passed": all(not (entry["regression"] or entry["over_budget"])
                          for entry in results.values())}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    summary = commands.add_parser("summarize")
    summary.add_argument("input", type=Path)
    summary.add_argument("--presentmon", type=Path)
    summary.add_argument("--hz", type=int, choices=(60, 144, 200))
    summary.add_argument("--swapchain")
    assessment = commands.add_parser("assess")
    assessment.add_argument("runs", type=Path, nargs=3)
    comparison = commands.add_parser("compare")
    comparison.add_argument("--baseline", type=Path, nargs=3, required=True)
    comparison.add_argument("--candidate", type=Path, nargs=3, required=True)
    args = parser.parse_args()
    if args.command == "summarize":
        output = summarize(read_json(args.input), args.presentmon, args.hz, args.swapchain)
    elif args.command == "assess":
        output = assess([read_json(path) for path in args.runs])
    else:
        output = compare([read_json(path) for path in args.baseline],
                         [read_json(path) for path in args.candidate])
    print(json.dumps(output, indent=2, allow_nan=False))
    return 0 if output.get("passed", True) else 1


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, ValueError, KeyError, TypeError) as error:
        raise SystemExit(str(error)) from error
