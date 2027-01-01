#!/usr/bin/env python3
"""Build once, then run each decoder under its own time and memory limits."""

import argparse
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
SERVER = ROOT / "examples/server"
RUST = {
    "rust-engine": (
        "game-engine", ["--no-default-features", "--lib", "--test", "decoder_cases"],
        [
            ("game_engine", "network::decoder_frame_cases"),
            ("decoder_cases", "decoder_scene_cases"),
            ("decoder_cases", "decoder_tiled_cases"),
        ],
    ),
    "rust-platformer": (
        "game", ["--bin", "game"],
        [("game", "multiplayer::network::decoder_platformer_packet_cases")],
    ),
    "rust-topdown": (
        "topdown", ["--bin", "topdown"],
        [
            ("topdown", "network::decoder_topdown_packet_cases"),
            ("topdown", "level::decoder_topdown_level_cases"),
            ("topdown", "inventory::decoder_local_save_cases"),
        ],
    ),
    "rust-save": (
        "game-engine", ["--example", "save-restore"],
        [("save-restore", "decoder_progress_cases")],
    ),
}
GO = {
    "go-platformer": (".", ["FuzzPlatformerPacket", "FuzzPlatformerLevels", "FuzzPlatformerProgress"]),
    "go-topdown": ("./cmd/topdown", ["FuzzTopdownPacket", "FuzzTopdownLevel", "FuzzTopdownChanges"]),
}


def rust_binaries(group, environment):
    package, options, targets = RUST[group]
    result = subprocess.run(
        ["cargo", "test", "--locked", "-p", package, "--no-run",
         "--message-format=json", *options],
        cwd=ROOT, env=environment, check=True, stdout=subprocess.PIPE, text=True,
    )
    binaries = {}
    for line in result.stdout.splitlines():
        artifact = json.loads(line)
        if artifact["reason"] == "compiler-artifact" and artifact.get("executable"):
            binaries[artifact["target"]["name"]] = artifact["executable"]
    for binary, test in targets:
        yield [binaries[binary], "--exact", test, "--nocapture", "--test-threads=1"], ROOT, test


def go_binaries(group, scratch, seconds, environment):
    package, targets = GO[group]
    binary = scratch / f"{group}.test"
    options = ["-fuzz=^Fuzz"] if seconds else []
    subprocess.run(
        ["go", "test", "-c", "-o", str(binary), *options, package],
        cwd=SERVER, env=environment, check=True,
    )
    directory = SERVER if package == "." else SERVER / package
    for target in targets:
        prefix = [str(binary), "-test.v", "-test.parallel=1"]
        if seconds:
            corpus = scratch / target
            corpus.mkdir()
            options = [
                "-test.run=^$", f"-test.fuzz=^{target}$", f"-test.fuzztime={seconds}s",
                f"-test.fuzzcachedir={corpus}", f"-test.timeout={seconds + 20}s",
            ]
        else:
            options = [f"-test.run=^{target}$", "-test.timeout=30s"]
        yield [*prefix, *options], directory, target


def verified_exec(command):
    """Refuse timed input before entering a verified cgroup v2 memory scope."""
    groups = Path("/proc/self/cgroup").read_text().splitlines()
    relative = next(line[3:] for line in groups if line.startswith("0::"))
    group = Path("/sys/fs/cgroup") / relative.lstrip("/")
    memory = (group / "memory.max").read_text().strip()
    swap = (group / "memory.swap.max").read_text().strip()
    if not memory.isdecimal() or int(memory) > 536870912 or swap != "0":
        raise RuntimeError("decoder scope must enforce 512 MiB or less with swap disabled")
    os.execv(command[0], command)


def run_decoder(command, directory, test, seconds, go, environment, launcher):
    timeout = seconds + 35
    if seconds:
        # A transient service applies the limit to the coordinator and all workers.
        command = [sys.executable, str(Path(__file__).resolve()), "--verified-exec", *command]
        if launcher is not None:
            command = [launcher, *command]
            environment = dict(environment, GAMEENGINE_DECODER_SECONDS=str(seconds), GOMEMLIMIT="384MiB")
        else:
            command = [
                "sudo", "-n", "systemd-run", "--quiet", "--wait", "--pipe", "--collect",
                "--service-type=exec", f"--uid={os.getuid()}", f"--gid={os.getgid()}",
                f"--working-directory={directory}", "--property=MemoryMax=536870912",
                "--property=MemorySwapMax=0", f"--property=RuntimeMaxSec={seconds + 25}s",
                "--setenv=GOMAXPROCS=2", "--setenv=GOMEMLIMIT=384MiB",
                f"--setenv=GAMEENGINE_DECODER_SECONDS={seconds}", *command,
            ]
    print(f"Running {test}", flush=True)
    with subprocess.Popen(
        command, cwd=directory, env=environment, text=True,
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, start_new_session=bool(seconds),
    ) as process:
        try:
            output, _ = process.communicate(timeout=timeout)
        except (KeyboardInterrupt, subprocess.TimeoutExpired):
            if seconds:
                try:
                    os.killpg(process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            else:
                process.kill()
            output, _ = process.communicate()
            print(output, end="", flush=True)
            raise
    print(output, end="", flush=True)
    if process.returncode:
        raise RuntimeError(f"{test} failed with status {process.returncode}")
    if go:
        if f"--- PASS: {test} " not in output or (seconds and "fuzz:" not in output):
            raise RuntimeError(f"{test} did not complete its Go checks")
    elif not re.search(r"\bDECODER_CASES [1-9][0-9]*$", output, re.MULTILINE):
        raise RuntimeError(f"{test} did not run its Rust checks")


def main():
    if len(sys.argv) > 2 and sys.argv[1] == "--verified-exec":
        verified_exec(sys.argv[2:])
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--group", action="append", choices=[*RUST, *GO])
    parser.add_argument("--seconds", type=int, default=60,
                        help="1–600 seconds with Linux systemd limits, or 0 for a smoke run")
    parser.add_argument("--launcher", type=lambda p: str(Path(p).resolve()),
                        help="local launcher which sets the same cgroup v2 limits")
    args = parser.parse_args()
    if not 0 <= args.seconds <= 600:
        parser.error("--seconds must be between 0 and 600")
    if args.seconds and args.launcher is None:
        probe = subprocess.run(
            ["sudo", "-n", "systemd-run", "--quiet", "--wait", "--pipe", "--collect",
             "--property=MemoryMax=536870912", "--property=MemorySwapMax=0", "/bin/true"],
            check=False,
        )
        if probe.returncode:
            parser.error("timed runs require a Linux systemd host with passwordless sudo and cgroup v2")

    environment = dict(os.environ, CARGO_BUILD_JOBS="1", RUST_TEST_THREADS="1", GOMAXPROCS="2")
    environment.pop("GAMEENGINE_DECODER_SECONDS", None)
    environment.pop("GAMEENGINE_DECODER_CASE", None)
    with tempfile.TemporaryDirectory(prefix="gameengine-decoders-") as work:
        scratch = Path(work)
        for group in args.group or [*RUST, *GO]:
            go = group in GO
            targets = (go_binaries(group, scratch, args.seconds, environment)
                       if go else rust_binaries(group, environment))
            for command, directory, test in targets:
                run_decoder(command, directory, test, args.seconds, go, environment, args.launcher)


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        print(f"Decoder checks failed: {error}", file=sys.stderr)
        sys.exit(1)
