"""The title font: assets/hourglass/font_title.png, from PixelLab's glyph atlas (raw/font_atlas.png).

PixelLab draws 80 glyphs in black, 16 px cells, 8 to a row, in the order of `ATLAS` below.
This script colours them on the palette (a pale bone fill with a dark outline, which
widens each cell to 18 x 18) and lays them out in printable-ASCII order, 16 to a row, so
the game loads the font with `FontGrid::ascii(18, 18)`. ASCII characters the atlas lacks
(space, # & < > @ [ \\ ] ^ ` { | } ~) are empty cells: space takes the grid's space advance.
"""
from PIL import Image
from pal import rgb
from sprites import OUT, LEG, Canvas

ATLAS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz.,!?:;'\"-+()0123456789/%*=_$"
ASCII = " !\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~"
SRC, CELL, COLS = 16, 18, 16


def build():
    atlas = Image.open("raw/font_atlas.png").convert("RGBA")
    rows = (len(ASCII) + COLS - 1) // COLS
    out = Image.new("RGBA", (COLS * CELL, rows * CELL))
    for ch in ATLAS:
        i = ATLAS.index(ch)
        sx, sy = (i % 8) * SRC, (i // 8) * SRC
        glyph = Canvas(CELL, CELL)
        for y in range(SRC):
            for x in range(SRC):
                if atlas.getpixel((sx + x, sy + y))[3] > 0:
                    glyph.put(x + 1, y + 1, "w")
        cell = Canvas(CELL, CELL).overlay(glyph, outline="K")
        j = ASCII.index(ch)
        out.alpha_composite(cell.image(), ((j % COLS) * CELL, (j // COLS) * CELL))
    out.save(f"{OUT}/font_title.png")
    preview = Image.new("RGBA", out.size, rgb("34385a") + (255,))
    preview.alpha_composite(out)
    preview.resize((out.width * 3, out.height * 3), Image.NEAREST).save("../../../target/hourglass/font_preview.png")


if __name__ == "__main__":
    build()
