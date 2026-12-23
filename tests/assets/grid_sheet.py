"""Writes the grid sheet fixtures for tests/grid_sheets.rs.

grid.png: 24x15, cut as a grid of 6x5 cells with a margin of 2 and a spacing of 1: three
columns, two rows. Cell k (row by row) holds a (k+1)x2 block at (1, 1) in the cell, each in
its own colour; the last cell is empty. One opaque pixel sits in the margin at (0, 0) and one
in the spacing at (8, 3): neither belongs to a cell.
grid_e.png: its emissive side file, one white pixel inside cell 1's block only.
grid_full.png: grid.png with a 3x3 block in the last cell too.

Run from the repository root: python3 tests/assets/grid_sheet.py
"""
import struct, zlib


def write_png(path, rows):
    h, w = len(rows), len(rows[0])
    raw = b"".join(b"\0" + bytes(c for px in row for c in px) for row in rows)
    chunk = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")
    open(path, "wb").write(png)


W, H, CELL, MARGIN, SPACING = 24, 15, (6, 5), 2, 1
CLEAR = (0, 0, 0, 0)
COLOURS = [(200, 40, 40, 255), (40, 200, 40, 255), (40, 40, 200, 255), (200, 200, 40, 255), (200, 40, 200, 255), (40, 200, 200, 255)]


def blank():
    return [[CLEAR] * W for _ in range(H)]


def cell_at(k):
    c, r = k % 3, k // 3
    return MARGIN + c * (CELL[0] + SPACING), MARGIN + r * (CELL[1] + SPACING)


def block(img, k, w, h):
    x0, y0 = cell_at(k)
    for y in range(h):
        for x in range(w):
            img[y0 + 1 + y][x0 + 1 + x] = COLOURS[k]


def sheet(full):
    img = blank()
    img[0][0] = (255, 255, 255, 255)
    img[3][8] = (255, 255, 255, 255)
    for k in range(5):
        block(img, k, k + 1, 2)
    if full:
        block(img, 5, 3, 3)
    return img


write_png("tests/assets/grid.png", sheet(False))
write_png("tests/assets/grid_full.png", sheet(True))
glow = blank()
x, y = cell_at(1)
glow[y + 1][x + 1] = (255, 255, 255, 255)
write_png("tests/assets/grid_e.png", glow)
