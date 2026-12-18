#!/usr/bin/env python3
"""Draws the two parts of the Anton mark on a full-bleed midnight background.

Pure standard library, so it runs anywhere. Writes a 1024x1024 RGB PNG (no alpha, as the
App Store icon rules require) into the asset catalog.

    python3 scripts/make-icon.py [out.png]
"""
import os
import struct
import sys
import zlib

SIZE = 1024
BACKGROUND = (9, 10, 15)
MARK = (247, 246, 245)
GLOW = (255, 173, 132)

DEFAULT_OUT = os.path.join(os.path.dirname(__file__), "..", "App", "Resources",
                           "Assets.xcassets", "AppIcon.appiconset", "AppIcon.png")


def sample(x, y):
    # Same 256-unit coordinates as the desktop vector. iOS rounds the corners.
    x, y = x / 4, y / 4
    if y < 62 or y > 194:
        return 0
    right = 137 + (y - 62) / 2 if y < 98 else 155 - (y - 98) * 54 / 96
    if 113 - (y - 62) / 2 <= x <= right:
        return 1
    if y >= 116 and 167 - (y - 116) * 48 / 78 <= x <= 167 + (y - 116) * 42 / 78:
        return 0 if y >= 170 and abs(x - 155) < (y - 170) / 2 else 2
    return 0


COLORS = (BACKGROUND, MARK, GLOW)
SUB = 4


def pixel(px, py):
    corners = [sample(px + 0.02, py + 0.02), sample(px + 0.98, py + 0.02),
               sample(px + 0.02, py + 0.98), sample(px + 0.98, py + 0.98)]
    if corners.count(corners[0]) == 4:
        return COLORS[corners[0]]
    acc = [0, 0, 0]
    for sy in range(SUB):
        for sx in range(SUB):
            c = COLORS[sample(px + (sx + 0.5) / SUB, py + (sy + 0.5) / SUB)]
            acc[0] += c[0]
            acc[1] += c[1]
            acc[2] += c[2]
    n = SUB * SUB
    return (round(acc[0] / n), round(acc[1] / n), round(acc[2] / n))


def png(width, height, rows):
    def chunk(tag, data):
        body = tag + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)
    raw = b"".join(b"\x00" + bytes(r) for r in rows)
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else DEFAULT_OUT
    rows = []
    for y in range(SIZE):
        row = []
        for x in range(SIZE):
            row.extend(pixel(x, y))
        rows.append(row)
    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    with open(out, "wb") as f:
        f.write(png(SIZE, SIZE, rows))
    print(f"wrote {out}")


if __name__ == "__main__":
    main()
