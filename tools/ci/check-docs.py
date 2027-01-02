#!/usr/bin/env python3
"""Check repository Markdown links and compile fenced Rust programs."""

import argparse
from collections import defaultdict
from functools import cache
import os
from pathlib import Path
import re
import subprocess
import tempfile
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[2]
FIRST_PROJECT = ROOT / "docs/first-project.md"
ROADMAP = ROOT / "ROADMAP.md"
FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})(.*)$")
HEADING = re.compile(r"^ {0,3}#{1,6}\s+(.+?)\s*#*\s*$")
LINK = re.compile(r"\]\(\s*(?:<([^>]+)>|([^\s)]+))")


@cache
def markdown(path):
    prose = []
    blocks = defaultdict(list)
    opener = None
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        fence = FENCE.match(line)
        if opener is None:
            if fence:
                opener = fence[1]
                language, *_ = fence[2].split() or [""]
                source = []
                first_line = number + 1
            else:
                prose.append((number, line))
        elif fence and fence[1].startswith(opener) and not fence[2].strip():
            blocks[language].append((first_line, "\n".join(source) + "\n"))
            opener = None
        else:
            source.append(line)
    if opener is not None:
        raise ValueError(f"{path}:{first_line - 1}: unclosed Markdown fence")
    return prose, blocks


@cache
def anchors(path):
    used = set()
    for _, line in markdown(path)[0]:
        heading = HEADING.match(line)
        if heading:
            slug = re.sub(r"[^\w -]", "", heading[1].lower()).replace(" ", "-")
            anchor = slug
            suffix = 1
            while anchor in used:
                anchor = f"{slug}-{suffix}"
                suffix += 1
            used.add(anchor)
    return used


def check_links(paths):
    errors = []
    for path in paths:
        for number, line in markdown(path)[0]:
            line = re.sub(r"(`+).*?\1", "", line)
            for match in LINK.finditer(line):
                link = match[1] or match[2]
                url = urlsplit(link)
                if url.scheme or url.netloc:
                    continue
                target = path.parent / unquote(url.path) if url.path else path
                target = target.resolve()
                if not target.is_relative_to(ROOT) or not target.exists():
                    errors.append(f"{path.relative_to(ROOT)}:{number}: broken link {link}")
                elif target.suffix == ".md" and url.fragment:
                    if unquote(url.fragment) not in anchors(target):
                        errors.append(f"{path.relative_to(ROOT)}:{number}: missing anchor {link}")
    if errors:
        raise ValueError("\n".join(errors))


def check_programs(paths, project):
    _, first_blocks = markdown(FIRST_PROJECT)
    if len(first_blocks["toml"]) != 1 or len(first_blocks["rust"]) != 1:
        raise ValueError("first-project.md must contain one Cargo manifest and one Rust program")
    if not markdown(ROADMAP)[1]["rust"]:
        raise ValueError("ROADMAP.md must contain a Rust program")

    project.mkdir()
    (project / "src/bin").mkdir(parents=True)
    (project / "Cargo.toml").write_text(first_blocks["toml"][0][1], encoding="utf-8")
    (project / "src/main.rs").write_text(first_blocks["rust"][0][1], encoding="utf-8")
    index = 0
    for path in paths:
        if path == FIRST_PROJECT:
            continue
        for line, source in markdown(path)[1]["rust"]:
            index += 1
            name = f"doc_{index}"
            print(f"{name}: {path.relative_to(ROOT)}:{line}", flush=True)
            (project / f"src/bin/{name}.rs").write_text(source, encoding="utf-8")
    env = os.environ.copy()
    env.setdefault("CARGO_TARGET_DIR", str(ROOT / "target"))
    subprocess.run(["cargo", "build", "--bins"], cwd=project, env=env, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--links-only", action="store_true")
    args = parser.parse_args()
    paths = [
        ROOT / "README.md",
        ROADMAP,
        *sorted((ROOT / "docs").rglob("*.md")),
        *sorted(
            path
            for directory in ("examples", "integration", "templates", "tools")
            for path in (ROOT / directory).rglob("README.md")
            if "target" not in path.relative_to(ROOT).parts
        ),
    ]
    check_links(paths)
    if not args.links_only:
        with tempfile.TemporaryDirectory(prefix="game-engine-docs-") as directory:
            workspace = Path(directory)
            # Preserve the relative dependency path shown in the tutorial.
            (workspace / "GameEngine").symlink_to(ROOT, target_is_directory=True)
            check_programs(paths, workspace / "first-game")
    print(f"Checked {len(paths)} Markdown files")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(str(error)) from error
