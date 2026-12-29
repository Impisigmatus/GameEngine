#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
if [[ $# != 1 || -e "$1" ]]; then
    echo "usage: $0 <new output directory>" >&2
    exit 2
fi
mkdir -- "$1"
output=$(realpath -- "$1")
cd "$root"
(cd examples/server && go build -o "$output/server" .)
client=$(cargo test --locked -p game --bin game --no-run --message-format=json |
    python3 -c 'import json,sys; print(next(m["executable"] for m in map(json.loads,sys.stdin) if m.get("reason")=="compiler-artifact" and m["target"]["name"]=="game" and m.get("executable")))')
python3 "$root/tools/network-timing/measure.py" "$output" "$client"
