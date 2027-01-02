#!/usr/bin/env python3
"""Check all runtime cat frames, registration and the decoded texture budget."""

from pathlib import Path
import re
import struct
import subprocess

GAME = Path(__file__).resolve().parents[1]
LAYOUT = (GAME / "src/quadruped_rig.rs").read_text(encoding="utf-8")


def constant(name):
    match = re.search(rf"const {name}: u32 = (\d+);", LAYOUT)
    if not match:
        raise ValueError(f"{name} missing from quadruped_rig.rs")
    return int(match[1])


def audit(name, frames, tile):
    path = GAME / "resources" / name
    with path.open("rb") as file:
        width, height = struct.unpack(">II", file.read(24)[16:24])
    if max(width, height) > 4096:
        raise ValueError(f"{name}: extent exceeds 4096")
    alpha = subprocess.check_output(
        ["ffmpeg", "-v", "error", "-threads", "1", "-i", str(path),
         "-frames:v", "1", "-vf", "alphaextract", "-f", "rawvideo", "-"]
    )
    if len(alpha) != width * height:
        raise ValueError(f"{name}: unexpected alpha size")
    for index, (x, y, w, h, sx, sy) in enumerate(frames):
        if not (w > 4 and h > 4 and x + w <= width and y + h <= height
                and sx + w <= tile and sy + h <= tile):
            raise ValueError(f"{name}: invalid registration of frame {index}")
        visible = False
        for row in range(h):
            start = (y + row) * width + x
            pixels = alpha[start:start+w]
            if ((row in (0, h - 1) and any(pixels))
                    or pixels[0] or pixels[-1]):
                raise ValueError(f"{name}: frame {index} touches its border")
            visible |= max(pixels) > 128
        if not visible:
            raise ValueError(f"{name}: empty frame {index}")
    return width * height * 4


if __name__ == "__main__":
    tile = constant("TILE")
    count = constant("DIRECTIONS") * constant("POSTURES")
    meta = (GAME / "resources/cat-rig-body.bin").read_bytes()
    if len(meta) != count * 12:
        raise ValueError("Body registration count does not match the rig")
    body = audit("cat-rig-body.png", struct.iter_unpack("<6H", meta), tile)
    legs = audit("cat-rig-legs.png", [(i * tile, 0, tile, tile, 0, 0) for i in range(5)], tile)
    if body + legs > 64 * 2**20:
        raise ValueError("Cat sprites exceed 64 MiB in RGBA")
    print(f"{count} registered body poses, 5 limb textures, {(body + legs) / 2**20:.1f} MiB in RGBA")
