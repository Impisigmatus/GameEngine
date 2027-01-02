#!/usr/bin/env bash
# Launch only after the current process has entered a verified cgroup.
set -euo pipefail

: "${WSL_DISTRO_NAME:?This profile requires WSL}"
[[ $# -ge 1 && -x "$1" ]] || { echo "Missing client executable" >&2; exit 1; }

# VS Code can inherit a socket path from a WSL process that has exited.
if [[ -n ${WSL_INTEROP:-} && ! -S $WSL_INTEROP ]]; then
    unset WSL_INTEROP
fi

client_pid=$$
client_uid=$(id -u)
read -r -d '' setup <<'ROOT' || true
set -euo pipefail
pid=$1
uid=$2
[[ $pid =~ ^[0-9]+$ && $uid =~ ^[0-9]+$ ]]
[[ $(awk '$1 == "Uid:" { print $2 }' "/proc/$pid/status") == "$uid" ]]

root=/sys/fs/cgroup
group="$root/gameengine-f5-$uid-$pid"
marker=/run/gameengine-f5-memory.enabled
exec 9>/run/gameengine-f5-memory.lock
flock 9

restore_controller() {
    if [[ -f $marker ]] && ! compgen -G "$root/gameengine-f5-*" >/dev/null; then
        if echo -memory > "$root/cgroup.subtree_control"; then
            rm -f "$marker"
        fi
    fi
}

rollback() {
    rmdir "$group" 2>/dev/null || true
    restore_controller
}
trap rollback EXIT

if ! grep -qw memory "$root/cgroup.subtree_control"; then
    echo +memory > "$root/cgroup.subtree_control"
    touch "$marker"
fi
mkdir "$group"
echo 536870912 > "$group/memory.max"
echo 0 > "$group/memory.swap.max"
echo 1 > "$group/memory.oom.group"
echo "$pid" > "$group/cgroup.procs"
flock -u 9
while grep -qx "populated 1" "$group/cgroup.events"; do sleep 1; done
flock 9
ROOT

wsl.exe -d "$WSL_DISTRO_NAME" -u root -- bash -s -- "$client_pid" "$client_uid" <<< "$setup" &
helper=$!
for ((attempt=0; attempt<120; attempt++)); do
    if grep -Fqx "0::/gameengine-f5-$client_uid-$client_pid" /proc/self/cgroup; then
        break
    fi
    if ! kill -0 "$helper" 2>/dev/null; then break; fi
    sleep .1
done
cgroup=$(cut -d: -f3 /proc/self/cgroup)
expected="/gameengine-f5-$client_uid-$client_pid"
[[ $cgroup == "$expected" &&
   $(<"/sys/fs/cgroup$cgroup/memory.max") == 536870912 &&
   $(<"/sys/fs/cgroup$cgroup/memory.swap.max") == 0 ]] || {
    kill "$helper" 2>/dev/null || true
    echo "Could not apply the 512 MiB limit with swap disabled through WSL interop." >&2
    echo "Check that wsl.exe can launch this distro, then reconnect VS Code to WSL." >&2
    exit 1
}
echo "Client $client_pid: memory.max=536870912 memory.swap.max=0"

unset WAYLAND_DISPLAY WAYLAND_SOCKET
export WGPU_BACKEND=gl
exec "$@"
