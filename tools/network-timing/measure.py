"""Measure platformer TCP in a new Linux network namespace per run."""
import json
import math
import os
from pathlib import Path
import selectors
import resource
import signal
import subprocess
import sys
import time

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


def child_cpu_seconds():
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    return usage.ru_utime + usage.ru_stime


def loopback_transmit_bytes():
    for line in Path("/proc/net/dev").read_text().splitlines():
        device, separator, counters = line.partition(":")
        if separator and device.strip() == "lo":
            return int(counters.split()[8])
    raise RuntimeError("missing loopback transmit counter")


def require_isolated_network(parent_fd):
    source = os.readlink(f"/proc/self/fd/{parent_fd}")
    if not source.startswith("net:["):
        raise RuntimeError("expected an inherited network namespace descriptor")
    current = os.stat("/proc/self/ns/net")
    parent = os.fstat(parent_fd)
    if (current.st_dev, current.st_ino) == (parent.st_dev, parent.st_ino):
        raise RuntimeError("comparison requires an isolated network namespace")


def measure(directory, client, profile, hz, seconds, parent_fd, experiment=None):
    require_isolated_network(parent_fd)
    options = PROFILES[profile]
    if experiment is not None:
        if not isinstance(experiment, dict) or set(experiment) != {"transport", "server", "identity", "seed"}:
            raise ValueError("invalid experiment options")
        if experiment["transport"] not in ("tcp", "quic"):
            raise ValueError("invalid experiment transport")
        limits = Path("/sys/fs/cgroup") / Path("/proc/self/cgroup").read_text().strip()[3:].lstrip("/")
        memory = (limits / "memory.max").read_text().strip()
        swap = (limits / "memory.swap.max").read_text().strip()
        if not memory.isdecimal() or int(memory) > 536870912 or swap != "0":
            raise RuntimeError("comparison requires a 512 MiB memory limit and disabled swap")
        subprocess.run(["ip", "link", "set", "lo", "mtu", "1280"], check=True)
    subprocess.run(["ip", "link", "set", "lo", "up"], check=True)
    seed = None
    if options:
        command = ["tc", "qdisc", "add", "dev", "lo", "root", "netem", *options]
        if experiment:
            wanted_seed = experiment["seed"]
            seeded = subprocess.run(
                [*command, "seed", str(wanted_seed)], capture_output=True, text=True
            )
            if seeded.returncode == 0:
                seed = wanted_seed
            elif "seed" not in seeded.stderr:
                raise RuntimeError(seeded.stderr.strip())
        if seed is None:
            subprocess.run(command, check=True)
    (directory / "qdisc.txt").write_text(subprocess.check_output(
        ["tc", "-s", "qdisc", "show", "dev", "lo"], text=True
    ))
    trace = directory / "trace.ndjson"
    logs = directory / "client.tsv"
    before = retransmissions()
    traffic_start = loopback_transmit_bytes()
    cpu_start = child_cpu_seconds()
    run_start = time.monotonic()
    binary = Path(experiment["server"]) if experiment else directory.parent / "server"
    extra = []
    if experiment:
        transport = experiment["transport"]
        cert = Path(experiment["identity"])
        extra = ["-transport", transport, "-tls-cert", str(cert / "server.pem"),
                 "-tls-key", str(cert / "server-key.pem")]
    environment = dict(os.environ, QUIC_GO_DISABLE_GSO="true")
    with (directory / "server.stderr").open("w") as stderr:
        with subprocess.Popen(
            [str(binary), "-listen", "127.0.0.1:0", "-save-dir", str(directory / "saves"),
             "-simulation-hz", str(hz), "-trace", str(trace), *extra],
            stdout=subprocess.PIPE, stderr=stderr, text=True, env=environment,
        ) as server:
            try:
                with selectors.DefaultSelector() as selector:
                    selector.register(server.stdout, selectors.EVENT_READ)
                    if not selector.select(timeout=10):
                        raise RuntimeError("server did not announce port")
                announcement = server.stdout.readline().strip()
                if not announcement.startswith("Listening on "):
                    raise RuntimeError("server did not start")
                endpoint = announcement.removeprefix("Listening on ")
                env = dict(os.environ, ENGINE_TIMING_ENDPOINT=endpoint, ENGINE_TIMING_HZ=str(hz),
                           ENGINE_TIMING_SECONDS=str(seconds), ENGINE_TIMING_CLIENT_LOG=str(logs))
                if experiment:
                    env.update(ENGINE_TIMING_TRANSPORT=transport, ENGINE_TIMING_CA=str(cert / "ca.pem"))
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
    elapsed = time.monotonic() - run_start
    cpu_used = child_cpu_seconds() - cpu_start
    traffic = loopback_transmit_bytes() - traffic_start
    after = retransmissions()
    queue = json.loads(subprocess.check_output(
        ["tc", "-j", "-s", "qdisc", "show", "dev", "lo"], text=True
    ))
    (directory / "qdisc-final.txt").write_text(json.dumps(queue, indent=2) + "\n")
    replay = subprocess.check_output([str(binary), "-replay", str(trace)], text=True)
    print(replay, end="", flush=True)
    words = replay.split()
    if words[:1] != ["Replayed"] or int(words[1]) <= 0:
        raise RuntimeError("simulation replay did not verify any steps")
    data = analyze(trace, logs, hz, seconds, after - before)
    if experiment:
        qdisc = next((item for item in queue if item["kind"] == "netem"), {})
        data.update(
            transport=transport,
            cpu_seconds_per_second=cpu_used / elapsed,
            transmit_bytes_per_second=traffic / elapsed,
            netem_packets=qdisc.get("packets", 0),
            netem_drops=qdisc.get("drops", 0),
            netem_seed=seed,
            replay_steps=int(words[1]),
        )
    return data


def analyze(trace, logs, hz, seconds, retransmit_count):
    inputs, acks, snapshots = {}, [], []
    client_end = None
    wire, resyncs = [], []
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
        elif kind == "wire":
            wire.append((at, values[0]))
        elif kind == "resync":
            resyncs.append(at)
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
        "full_snapshots_received": sum(kind == "full" and inside(at) for at, kind in wire),
        "delta_snapshots_received": sum(kind == "delta" and inside(at) for at, kind in wire),
        "resync_requests": sum(inside(at) for at in resyncs),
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
        directory, client, profile, hz, seconds, parent_fd = sys.argv[2:]
        directory = Path(directory)
        data = measure(directory, client, profile, int(hz), int(seconds), int(parent_fd))
        (directory / "metrics.json").write_text(json.dumps(data, indent=2) + "\n")
        return
    output = Path(sys.argv[1])
    client = sys.argv[2]
    repeats = int(os.environ.get("ENGINE_TIMING_REPEATS", "3"))
    seconds = int(os.environ.get("ENGINE_TIMING_SECONDS", "20"))
    if not 1 <= repeats <= 20 or not 5 <= seconds <= 120:
        raise ValueError("supported ranges are 1..20 repeats and 5..120 seconds")
    profiles = os.environ.get("ENGINE_TIMING_PROFILES", ",".join(PROFILES)).split(",")
    with open("/proc/self/ns/net", "rb") as parent:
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
                         client, profile, str(hz), str(seconds), str(parent.fileno())],
                        pass_fds=(parent.fileno(),), check=True
                    )
                    results.append({"profile": profile, "repeat": repeat + 1,
                                    **json.loads((directory / "metrics.json").read_text())})
                    (output / "metrics.json").write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    main()
