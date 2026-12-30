#!/usr/bin/env bash
set -euo pipefail

for example in timeline transforms ecs assets scenes-prefabs camera platform-physics platform-controller topdown-movement chunks navigation inventory connect snapshots lobby reconnect save-restore; do
    cargo +stable run --locked --example "$example"
done

# Run a file-loading example with only the executable in a different directory.
binary=assets
if [[ "${RUNNER_OS:-}" == Windows ]]; then
    binary=assets.exe
fi
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
destination="$scratch/relocated examples"
mkdir "$destination"
cp "target/debug/examples/$binary" "$destination/"
(cd "$destination" && "./$binary")
