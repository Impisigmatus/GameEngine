#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
if [[ $# != 1 || -e "$1" ]]; then
    echo "usage: $0 <new build directory>" >&2
    exit 2
fi
mkdir -- "$1"
output=$(realpath -- "$1")
cd "$root"
(cd examples/server && go build -tags quic -o "$output/server" .)
client=$(cargo test --locked -p game --features quinn --bin game --no-run --message-format=json |
    python3 -c 'import json,sys; print(next(m["executable"] for m in map(json.loads,sys.stdin) if m.get("reason")=="compiler-artifact" and m["target"]["name"]=="game" and m.get("executable")))')
cp -- "$client" "$output/client"
chmod 700 "$output"
umask 077
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj '/CN=GameEngine timing CA' \
    -addext 'basicConstraints=critical,CA:TRUE' -addext 'keyUsage=critical,keyCertSign,cRLSign' \
    -keyout "$output/ca-key.pem" -out "$output/ca.pem"
openssl req -new -newkey rsa:2048 -nodes -subj '/CN=GameEngine timing server' \
    -keyout "$output/server-key.pem" -out "$output/server.csr"
printf '%s\n' 'subjectAltName=IP:127.0.0.1' 'extendedKeyUsage=serverAuth' \
    'basicConstraints=critical,CA:FALSE' > "$output/server.ext"
openssl x509 -req -days 2 -in "$output/server.csr" -CA "$output/ca.pem" \
    -CAkey "$output/ca-key.pem" -CAcreateserial -extfile "$output/server.ext" -out "$output/server.pem"
