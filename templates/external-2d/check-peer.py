"""Run cross-language tests from a standalone copy of the Rust example."""
import argparse
import os
from pathlib import Path
import selectors
import subprocess
import sys
import tempfile


def run(args, cwd, **kwargs):
    subprocess.run(args, cwd=cwd, check=True, **kwargs)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build-only", action="store_true")
    args = parser.parse_args()
    source = Path(__file__).resolve().parent
    engine = source.parents[1]
    environment = os.environ.copy()
    environment["CARGO_TARGET_DIR"] = str(engine / "target")
    with tempfile.TemporaryDirectory(prefix="engine-external-2d-") as directory:
        project = Path(directory) / "client"
        run([sys.executable, str(source / "create-project.py"), str(project),
             "--engine", str(engine)], source)
        run(["cargo", "fmt", "--all", "--", "--check"], project, env=environment)
        run(["cargo", "clippy", "--workspace", "--all-targets", "--locked", "--",
             "-D", "warnings"], project, env=environment)
        run(["cargo", "test", "--workspace", "--locked"], project, env=environment)
        run(["cargo", "clippy", "-p", "external-2d", "--all-targets",
             "--no-default-features", "--locked", "--", "-D", "warnings"],
            project, env=environment)
        run(["cargo", "build", "--no-default-features", "--locked"], project, env=environment)
        run(["cargo", "build", "--locked"], project, env=environment)
        if args.build_only:
            return

        run(["protoc", "--proto_path=proto", "--python_out=.", "proto/game.proto"], project)
        run([sys.executable, "server.py", "--check-fixtures"], project)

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
