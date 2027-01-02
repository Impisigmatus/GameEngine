#!/usr/bin/env bash
set -euo pipefail

checks=(timeline transforms ecs assets scenes-prefabs camera platform-physics platform-controller
        topdown-movement chunks navigation inventory connect snapshots lobby reconnect save-restore)
args=()
for check in "${checks[@]}"; do
    args+=(--test "$check")
done
cargo +stable test --locked -p game-engine "${args[@]}"

# Embedded assets must load with a different process working directory.
python_command=python3
if [[ "${RUNNER_OS:-}" == Windows ]]; then
    python_command=python
fi
binary=$(cargo +stable test --locked -p game-engine --test assets --no-run --message-format=json |
    "$python_command" -c 'import json,sys; from pathlib import Path; print(Path(next(x["executable"] for x in map(json.loads, sys.stdin) if x.get("executable"))).as_posix())')
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
destination="$scratch/relocated check"
mkdir "$destination"
cp "$binary" "$destination/"
(cd "$destination" && "./$(basename "$binary")" --exact main)
