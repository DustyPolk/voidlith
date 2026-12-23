"""The held prop, 11x17: assets/hourglass/hourglass.aseprite.

Eight frames of sand draining from the top bulb into the bottom one, a grain falling
through the neck. `fall` plays them forward; `rise` plays the same frames in reverse, so
the sand pours upward. The sand is on the emissive layer at half strength: the glass
glows faintly in the dark.
"""
from sprites import Canvas, Manifest, sheet_preview

W, H = 11, 17
GLASS = [
    "KKKKKKKKKKK",
    "KhhhhhhhhhK",
    "KHHHHHHHHHK",
    "KKKKKKKKKKK",
    ".Kx.....WK.",
    ".KW.....WK.",
    "..KW...WK..",
    "...KW.WK...",
    "...KW.WK...",
    "...KW.WK...",
    "..KW...WK..",
    ".KW.....WK.",
    ".KW.....WK.",
    "KKKKKKKKKKK",
    "KhhhhhhhhhK",
    "KHHHHHHHHHK",
    "KKKKKKKKKKK",
]
# Interior cells, filled in the order sand settles: top bulb from the neck up, bottom bulb
# from the floor up, each row from the middle out.
def middle_out(y, xs):
    xs = sorted(xs, key=lambda x: (abs(x - 5), x))
    return [(x, y) for x in xs]

TOP = middle_out(7, [5]) + middle_out(6, [4, 5, 6]) + middle_out(5, range(3, 8)) + middle_out(4, range(3, 8))
BOTTOM = middle_out(12, range(3, 8)) + middle_out(11, range(3, 8)) + middle_out(10, [4, 5, 6])
NECK = (5, 8)
FALLING = [(5, 9), (5, 10)]
GRAINS = 10
FRAMES = 8


def frame(k):
    c = Canvas(W, H).rows(GLASS)
    for i, cell in enumerate(TOP):
        c.put(*cell, "G" if i < GRAINS - k else "O")
    for i, cell in enumerate(BOTTOM):
        c.put(*cell, "G" if i < k else "O")
    for (x, y) in FALLING:
        if (x, y) not in c.px:
            c.put(x, y, "O")
    c.put(*NECK, "G")
    c.put(*FALLING[k % 2], "G")
    # The sand's shaded side: the right-hand grain of each full row.
    for y, x in ((5, 7), (11, 7), (12, 7)):
        if c.px.get((x, y)) == "d4b27a":
            c.put(x, y, "g")
    return c


def build():
    m = Manifest("hourglass", W, H, layers=[("colour", True), ("emissive", False)])
    images = []
    for k in range(FRAMES):
        c = frame(k)
        sand = [p for p, col in c.px.items() if col in ("d4b27a", "a3804f") and 4 <= p[1] <= 12]
        images.append(c.image())
        m.frame(120, {"colour": images[-1], "emissive": c.mask(sand, (128, 128, 128, 255))})
    m.tag("fall", 1, FRAMES)
    m.tag("rise", 1, FRAMES, direction="reverse")
    path = m.write()
    print(path, sheet_preview("hourglass", images, scale=8))
    return path


if __name__ == "__main__":
    build()
