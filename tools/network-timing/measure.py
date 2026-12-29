"""Measure platformer TCP in a new Linux network namespace per run."""
import json
import math
import os
from pathlib import Path
import selectors
import signal
import subprocess
import sys

PROFILES = {
    "baseline": [],
    "jitter": ["delay", "40ms", "8ms"],
    "loss": ["delay", "40ms", "8ms", "loss", "1%"],
    "stress": ["delay", "80ms", "20ms", "loss", "3%"],
}


def retransmissions():
    lines = Path("/proc/net/snmp").read_text().splitlines()
    for header, values in zip(lines, lines[1:]):
        if header.startswith("Tcp:") and values.startswith("Tcp:"):
            counters = dict(zip(header.split()[1:], values.split()[1:]))
            return int(counters["RetransSegs"])
    raise RuntimeError("missing TCP retransmission counter")


def percentile(samples, rank):
    if not samples:
        return None
    samples = sorted(samples)
    return samples[math.ceil(rank * len(samples)) - 1]


def summary(samples):
    return {"count": len(samples), **{
        f"p{int(rank * 100)}": percentile(samples, rank)
        for rank in (0.50, 0.95, 0.99)
    }}


def measure(directory, client, profile, hz, seconds):
    subprocess.run(["ip", "link", "set", "lo", "up"], check=True)
    if PROFILES[profile]:
        subprocess.run(["tc", "qdisc", "add", "dev", "lo", "root", "netem",
                        *PROFILES[profile]], check=True)
    (directory / "qdisc.txt").write_text(subprocess.check_output(
        ["tc", "-s", "qdisc", "show", "dev", "lo"], text=True
    ))
    trace = directory / "trace.ndjson"
    logs = directory / "client.tsv"
    before = retransmissions()
    with (directory / "server.stderr").open("w") as stderr:
        with subprocess.Popen(
            [str(directory.parent / "server"), "-listen", "127.0.0.1:0",
             "-save-dir", str(directory / "saves"), "-simulation-hz", str(hz), "-trace", str(trace)],
            stdout=subprocess.PIPE, stderr=stderr, text=True,
        ) as server:
            try:
                with selectors.DefaultSelector() as selector:
                    selector.register(server.stdout, selectors.EVENT_READ)
                    if not selector.select(timeout=10):
                        raise RuntimeError("server did not announce port")
                endpoint = server.stdout.readline().removeprefix("Listening on ").strip()
                if not endpoint:
                    raise RuntimeError("server did not start")
                env = dict(os.environ, ENGINE_TIMING_ENDPOINT=endpoint, ENGINE_TIMING_HZ=str(hz),
                           ENGINE_TIMING_SECONDS=str(seconds), ENGINE_TIMING_CLIENT_LOG=str(logs))
                subprocess.run([client, "multiplayer::network::network_scenario::platformer_timing_scenario",
                                "--ignored", "--exact"], env=env, check=True, timeout=seconds + 20)
            finally:
                if server.poll() is None:
                    server.send_signal(signal.SIGTERM)
                    try:
                        server.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        server.kill()
                        server.wait()
            if server.returncode:
                raise RuntimeError(f"server exited with {server.returncode}")
    after = retransmissions()
    (directory / "qdisc-final.txt").write_text(subprocess.check_output(
        ["tc", "-s", "qdisc", "show", "dev", "lo"], text=True
    ))
    subprocess.run([str(directory.parent / "server"), "-replay", str(trace)], check=True)
    return analyze(trace, logs, hz, seconds, after - before)


def analyze(trace, logs, hz, seconds, retransmit_count):
    inputs, acks, snapshots = {}, [], []
    client_end = None
    for line in logs.read_text().splitlines():
        kind, tag, sequence, at, *values = line.split("\t")
        key = (int(tag), int(sequence))
        at = int(at)
        if kind == "input":
            inputs[key] = at
        elif kind == "ack":
            acks.append((at, int(values[0])))
        elif kind == "snapshot":
            snapshots.append((key, at, float(values[0]), int(values[1])))
        elif kind == "end":
            client_end = at
        else:
            raise ValueError(f"unknown timing record: {kind}")
    window_start = min(inputs.values()) + 2_000_000_000
    ticks, tick_times, applied = {}, [], []
    with trace.open() as records:
        next(records)
        for line in records:
            record = json.loads(line)
            if "step" in record:
                step = record["step"]
                key = (step["Transition"], step["Tick"])
                ticks[key] = step["AtNS"]
                start = inputs.get((step["Transition"], step["Sequence"]))
                if step["FirstInputAtNS"] and start is not None:
                    applied.append((start, step["AtNS"]))
            else:
                tick_times.append(record["tick"])
    # Old captures have no client end marker. The final server tick is a close
    # approximation, since the harness stops the server as soon as the client exits.
    if client_end is None:
        client_end = tick_times[-1]["AtNS"]
    window_end = min(client_end, window_start + (seconds - 1) * 1_000_000_000)
    def inside(at):
        return window_start <= at < window_end
    first_apply = [(end - start) / 1e6 for start, end in applied if inside(start)]
    tick_times = [sample for sample in tick_times if inside(sample["AtNS"])]
    snapshot_ages = [(at - ticks[key]) / 1e6 for key, at, _, _ in snapshots if inside(at) and key in ticks]
    corrections = [value for _, at, value, _ in snapshots if inside(at)]
    gaps = []
    observed_until = window_start
    for _, at, _, _ in snapshots:
        if at <= window_start:
            continue
        if at >= window_end:
            break
        gaps.append((at - observed_until) / 1e6)
        observed_until = at
    tail_age = max(0, window_end - observed_until) / 1e6
    gaps_server = [(cur["AtNS"] - past["AtNS"]) / 1e6 for past, cur in zip(tick_times, tick_times[1:])]
    elapsed = (window_end - window_start) / 1e9
    if elapsed <= 0:
        raise ValueError("no observation window after warmup")
    return {
        "simulation_hz": hz,
        "input_hz": 20,
        "snapshot_hz": 20,
        "sample_seconds": elapsed,
        "requested_seconds": seconds,
        "inputs_sent": sum(inside(at) for at in inputs.values()),
        "input_to_apply_ms": summary(first_apply),
        "input_to_ack_ms": summary([(end - start) / 1e6 for end, start in acks if inside(start)]),
        "server_tick_wall_ms": summary([sample["CPUTimeNS"] / 1e6 for sample in tick_times]),
        "server_tick_gaps_ms": summary(gaps_server),
        "server_tick_gaps_over_1_5_periods": sum(gap > 1500 / hz for gap in gaps_server),
        "snapshot_age_ms": summary(snapshot_ages),
        "snapshot_gap_ms": summary(gaps),
        "snapshot_gaps_over_150ms": sum(gap > 150 for gap in gaps) + int(tail_age > 150),
        "snapshot_tail_age_ms": tail_age,
        "correction_units": summary(corrections),
        "corrections_over_0_01_per_second": sum(value > 0.01 for value in corrections) / elapsed,
        "snaps_per_second": sum(snapped for _, at, _, snapped in snapshots if inside(at)) / elapsed,
        "tcp_retransmissions_full_run": retransmit_count,
    }


def reanalyze(output):
    combined = output / "metrics.json"
    old = json.loads(combined.read_text())
    for item in old:
        directory = output / f"{item['profile']}-{item['simulation_hz']}-{item['repeat']}"
        seconds = item.get("requested_seconds", round(item["sample_seconds"]) + 1)
        data = analyze(directory / "trace.ndjson", directory / "client.tsv", item["simulation_hz"],
                       seconds, item["tcp_retransmissions_full_run"])
        item.update(data)
        (directory / "metrics.json").write_text(json.dumps(data, indent=2) + "\n")
    combined.write_text(json.dumps(old, indent=2) + "\n")


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "reanalyze":
        reanalyze(Path(sys.argv[2]))
        return
    if len(sys.argv) > 1 and sys.argv[1] == "one":
        directory, client, profile, hz, seconds = sys.argv[2:]
        directory = Path(directory)
        data = measure(directory, client, profile, int(hz), int(seconds))
        (directory / "metrics.json").write_text(json.dumps(data, indent=2) + "\n")
        return
    output = Path(sys.argv[1])
    client = sys.argv[2]
    repeats = int(os.environ.get("ENGINE_TIMING_REPEATS", "3"))
    seconds = int(os.environ.get("ENGINE_TIMING_SECONDS", "20"))
    if not 1 <= repeats <= 20 or not 5 <= seconds <= 120:
        raise ValueError("supported ranges are 1..20 repeats and 5..120 seconds")
    profiles = os.environ.get("ENGINE_TIMING_PROFILES", ",".join(PROFILES)).split(",")
    results = []
    for profile in profiles:
        if profile not in PROFILES:
            raise ValueError(f"unknown netem profile: {profile}")
        for repeat in range(repeats):
            for hz in (20, 60):
                directory = output / f"{profile}-{hz}-{repeat + 1}"
                directory.mkdir()
                subprocess.run(
                    ["unshare", "-Urn", sys.executable, __file__, "one", str(directory),
                     client, profile, str(hz), str(seconds)], check=True
                )
                results.append({"profile": profile, "repeat": repeat + 1,
                                **json.loads((directory / "metrics.json").read_text())})
                (output / "metrics.json").write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    main()
