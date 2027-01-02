#!/usr/bin/env bash
set -euo pipefail

if [[ -n ${WSL_DISTRO_NAME:-} ]]; then
    exec bash "$(dirname "$0")/run-capped-client.sh" "$@"
fi
exec "$@"
