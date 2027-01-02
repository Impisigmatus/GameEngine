"""A localhost peer implementing the standalone example's Protobuf protocol."""
import argparse
import io
import socket
import struct
from pathlib import Path

from google.protobuf.message import DecodeError

import game_pb2 as proto

MAX_PAYLOAD = 64 * 1024
VERSION = 1


def read_exact(reader, length):
    data = reader.read(length)
    if len(data) != length:
        raise EOFError("truncated frame")
    return data


def read_frame(reader):
    first = reader.read(1)
    if not first:
        return None
    length = struct.unpack(">I", first + read_exact(reader, 3))[0]
    if not 1 <= length <= MAX_PAYLOAD:
        raise ValueError("invalid frame length")
    return read_exact(reader, length)


def read_packet(reader):
    payload = read_frame(reader)
    return None if payload is None else proto.Packet.FromString(payload)


def send(connection, packet):
    payload = packet.SerializeToString()
    connection.sendall(struct.pack(">I", len(payload)) + payload)


def session(connection):
    with connection.makefile("rb") as reader:
        packet = read_packet(reader)
        if packet is None or not packet.HasField("hello") or packet.hello.version != VERSION:
            return
        send(connection, proto.Packet(welcome=proto.Welcome(version=VERSION)))
        packet = read_packet(reader)
        if packet is None or not packet.HasField("ping"):
            return
        send(connection, proto.Packet(pong=proto.Pong(nonce=packet.ping.nonce)))
        send(connection, proto.Packet(marker=proto.Marker(x=0.25, y=-0.1)))


def check_fixtures():
    expected = {"eof": [], "one": [b"a"], "two": [b"a", b"bc"]}
    fixtures = Path(__file__).with_name("proto") / "frames.tsv"
    for line in fixtures.read_text(encoding="utf-8").splitlines():
        name, frame = line.split("\t")
        reader = io.BytesIO(bytes.fromhex(frame))
        if name in expected:
            assert list(iter(lambda: read_frame(reader), None)) == expected[name], name
        else:
            try:
                read_frame(reader)
            except (EOFError, ValueError):
                continue
            raise AssertionError(f"accepted malformed frame: {name}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=7778)
    parser.add_argument("--check-fixtures", action="store_true")
    parser.add_argument("--connections", type=int)
    args = parser.parse_args()
    if args.check_fixtures:
        check_fixtures()
        return
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", args.port))
        listener.listen()
        if args.connections is not None:
            listener.settimeout(10)
        print(listener.getsockname()[1], flush=True)
        remaining = args.connections
        while remaining is None or remaining > 0:
            connection, _ = listener.accept()
            with connection:
                connection.settimeout(3)
                try:
                    session(connection)
                except (DecodeError, EOFError, OSError, ValueError):
                    pass
            if remaining is not None:
                remaining -= 1


if __name__ == "__main__":
    main()
