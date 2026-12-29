"""Run cross-language tests from a standalone copy of the Rust example."""
import json
import os
from pathlib import Path
import selectors
import shutil
import subprocess
import sys
import tempfile


def run(args, cwd, **kwargs):
    subprocess.run(args, cwd=cwd, check=True, **kwargs)


def main():
    source = Path(__file__).resolve().parent
    engine = source.parents[1]
    environment = os.environ.copy()
    environment["CARGO_TARGET_DIR"] = str(engine / "target")
    with tempfile.TemporaryDirectory(prefix="engine-external-2d-") as directory:
        project = Path(directory) / "client"
        shutil.copytree(
            source,
            project,
            ignore=shutil.ignore_patterns("target", "__pycache__", "game_pb2.py"),
        )
        manifest = project / "Cargo.toml"
        manifest.write_text(
            manifest.read_text(encoding="utf-8").replace('"../.."', json.dumps(str(engine))),
            encoding="utf-8",
        )
        run(["protoc", "--proto_path=proto", "--python_out=.", "proto/game.proto"], project)
        run([sys.executable, "server.py", "--check-fixtures"], project)
        run(["cargo", "test", "--locked"], project, env=environment)
        run(["cargo", "build", "--locked"], project, env=environment)

        with subprocess.Popen(
            [sys.executable, "server.py", "--port", "0", "--connections", "4"],
            cwd=project,
            stdout=subprocess.PIPE,
            text=True,
        ) as server:
            try:
                with selectors.DefaultSelector() as selector:
                    selector.register(server.stdout, selectors.EVENT_READ)
                    if not selector.select(timeout=5):
                        raise TimeoutError("Python server did not announce its port")
                    port = int(server.stdout.readline())
                executable = Path(environment["CARGO_TARGET_DIR"]) / "debug" / "external-2d"
                run([str(executable), f"127.0.0.1:{port}", "--check"], project, timeout=15)
                server.wait(timeout=5)
                if server.returncode:
                    raise RuntimeError(f"Python server exited with status {server.returncode}")
            finally:
                if server.poll() is None:
                    server.terminate()
                    try:
                        server.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        server.kill()


if __name__ == "__main__":
    main()
