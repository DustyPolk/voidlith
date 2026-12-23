"""Writes the PNG palette fixtures for tests/palette_files.rs.

palette_strip.png: the eight colours of palette.hex in one row, one pixel each.
palette_ramps.png: the same colours as rows of 8x8 cells, one ramp per row, the rows ended
early by transparent cells, as palette.hex declares them.

Run from the repository root: python3 tests/assets/palette_strips.py
"""
import struct, zlib

RAMPS = [[0x1a0f14, 0x5c2a2a, 0xa8503a, 0xe89a5c], [0x10182c, 0x2c4470, 0x5a8cc0], [0xf0f0e0]]


def write_png(path, rows):
    h, w = len(rows), len(rows[0])
    raw = b"".join(b"\0" + bytes(c for px in row for c in px) for row in rows)
    chunk = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")
    open(path, "wb").write(png)


rgba = lambda v: (v >> 16, (v >> 8) & 255, v & 255, 255)
CLEAR = (0, 0, 0, 0)
write_png("tests/assets/palette_strip.png", [[rgba(v) for ramp in RAMPS for v in ramp]])
cell, width = 8, max(map(len, RAMPS))
grid = []
for ramp in RAMPS:
    row = [rgba(v) for v in ramp] + [CLEAR] * (width - len(ramp))
    grid += [[px for px in row for _ in range(cell)]] * cell
write_png("tests/assets/palette_ramps.png", grid)
