#!/usr/bin/env bash
set -euo pipefail

if [[ -n ${WSL_DISTRO_NAME:-} ]]; then
    root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
    exec bash "$root/tools/vscode/run-capped-client.sh" "$@"
fi
exec "$@"
