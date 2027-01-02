"""Check the documented profiles against the versions used by each peer."""
from pathlib import Path
import re
import sys


PROFILES = {
    "materials": (
        ("integration/materials/src/network.rs", r"^const VERSION: u32 = ([0-9_]+);$"),
        ("examples/server/cmd/materials/main.go", r"^const version = ([0-9_]+)$"),
    ),
    "platformer": (
        ("integration/game/src/multiplayer/network.rs", r"^const VERSION: u32 = ([0-9_]+);$"),
        ("examples/two-player-room/main.rs", r"^const VERSION: u32 = ([0-9_]+);$"),
        ("examples/server/server.go", r"^\s*protocolVersion[ \t]+=[ \t]+([0-9_]+)$"),
    ),
    "topdown": (
        ("integration/topdown/src/network.rs", r"^const VERSION: u32 = ([0-9_]+);$"),
        ("examples/server/cmd/topdown/main.go", r"^\s*version[ \t]+=[ \t]+([0-9_]+)$"),
    ),
    "external-2d": (
        ("templates/external-2d/src/network.rs", r"^const VERSION: u32 = ([0-9_]+);$"),
        ("templates/external-2d/server.py", r"^VERSION = ([0-9_]+)$"),
    ),
    "platformer-timing-60hz": (
        ("integration/game/src/multiplayer/network_scenario.rs",
         r"^[ \t]*let protocol_version = if hz == 20 \{ VERSION \} else \{ ([0-9_]+) \};$"),
        ("examples/server/server.go", r"^[ \t]*version = ([0-9_]+)$"),
    ),
}


def version(root, path, pattern):
    matches = re.findall(pattern, (root / path).read_text(encoding="utf-8"), re.MULTILINE)
    if len(matches) != 1:
        raise ValueError(f"{path}: expected one version matching {pattern!r}, found {len(matches)}")
    digits = matches[0].replace("_", "")
    if path.endswith(".go") and len(digits) > 1 and digits.startswith("0"):
        raise ValueError(f"{path}: use a decimal protocol version without a leading zero")
    return int(digits)


def documented_versions(path):
    versions = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        cells = line.strip().strip("|").split("|")
        profile = cells[0].strip().strip("`")
        if profile not in PROFILES:
            continue
        if profile in versions:
            raise ValueError(f"{path}: duplicate profile {profile}")
        if len(cells) != 2 or not re.fullmatch(r"[0-9]+", cells[1].strip()):
            raise ValueError(f"{path}: invalid version row for {profile}")
        versions[profile] = int(cells[1])
    missing = PROFILES.keys() - versions.keys()
    if missing:
        raise ValueError(f"{path}: missing profiles: {', '.join(sorted(missing))}")
    return versions


def check(root):
    versions = documented_versions(root / "docs/network-contract.md")
    for profile, peers in PROFILES.items():
        documented = versions[profile]
        for path, pattern in peers:
            actual = version(root, path, pattern)
            if actual != documented:
                raise ValueError(f"{profile}: documentation={documented}, {path}={actual}")
        print(f"{profile}: {documented}")


if __name__ == "__main__":
    try:
        check(Path(__file__).resolve().parents[2])
    except (OSError, ValueError) as error:
        sys.exit(str(error))
