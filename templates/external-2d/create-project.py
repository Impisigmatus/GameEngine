"""Copy an independent Cargo project that depends on a GameEngine checkout."""

import argparse
import json
from pathlib import Path
import shutil

SOURCE = Path(__file__).resolve().parent
ENGINE = SOURCE.parents[1]
FILES = ("Cargo.lock", "README.md", "build.rs", "requirements.txt", "server.py")
SOURCE_DIRS = ("src", "marker-module/src", "proto", "resources")


def create_project(destination, engine):
    engine = engine.resolve(strict=True)
    resolved_destination = destination.resolve()
    if any(
        resolved_destination.is_relative_to((SOURCE / directory).resolve())
        for directory in SOURCE_DIRS
    ):
        raise ValueError(f"Destination is inside a template source directory: {destination}")
    if not (engine / "Cargo.toml").is_file() or not (engine / "src/lib.rs").is_file():
        raise ValueError(f"Expected a GameEngine checkout: {engine}")
    manifest = (SOURCE / "Cargo.toml").read_text(encoding="utf-8")
    dependency = 'game-engine = { path = "../.." }'
    if manifest.count(dependency) != 1:
        raise ValueError("Expected one GameEngine workspace dependency in template")
    path_literal = json.dumps(engine.as_posix(), ensure_ascii=False)
    manifest = manifest.replace(dependency, f"game-engine = {{ path = {path_literal} }}")

    destination.mkdir(parents=True, exist_ok=False)
    try:
        for directory in SOURCE_DIRS:
            shutil.copytree(SOURCE / directory, destination / directory)
        for file in (*FILES, "marker-module/Cargo.toml"):
            shutil.copyfile(SOURCE / file, destination / file)
        (destination / "Cargo.toml").write_text(manifest, encoding="utf-8")
    except OSError:
        shutil.rmtree(destination)
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path)
    parser.add_argument("--engine", type=Path, default=ENGINE)
    args = parser.parse_args()
    try:
        create_project(args.destination, args.engine)
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
