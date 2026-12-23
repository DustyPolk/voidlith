"""Props and creatures, named for their set piece: assets/hourglass/<piece>_<name>.aseprite.

The tree and the dam start from PixelLab images (raw/tree.png, raw/dam.png), quantized to
their materials' ramps; the furnace is cut from the style sheet's Forge concept
(raw/forge.png), as on the approved mock; the rest is drawn here. Glowing things carry an
`emissive` layer. Run from this folder: python props.py
"""
import random
import numpy as np
from PIL import Image
from kit import quantize, subset, shift
from pal import rgb
from sprites import Canvas, Manifest, LEG, sheet_preview

RAW = "raw"


def from_image(im):
    c = Canvas(*im.size)
    a = np.array(im.convert("RGBA"))
    for y in range(a.shape[0]):
        for x in range(a.shape[1]):
            if a[y, x, 3]:
                c.px[(x, y)] = "%02x%02x%02x" % tuple(a[y, x, :3])
    return c


def trimmed(im, pad=1):
    box = im.getbbox()
    im = im.crop(box)
    out = Image.new("RGBA", (im.width + 2 * pad, im.height + pad))
    out.alpha_composite(im, (pad, pad))
    return out


def outlined(c):
    """Adds the 1 px dark outline around a canvas's shape."""
    return Canvas(c.w, c.h).overlay(c, outline="K")


def build(m, frames, previews):
    """frames: list of (canvas, ms, glow points or None, glow value, event)."""
    for c, ms, glow, value, event in frames:
        im = c.image()
        previews.append(im)
        m.frame(ms, {"colour": im, "emissive": c.mask(glow, (value,) * 3 + (255,)) if glow else None}, event)


# ---- Clifftop: the dead tree ------------------------------------------------------------

def tree():
    raw = Image.open(f"{RAW}/tree_raw.png").convert("RGBA")
    a = np.array(raw)
    ledge = next(y for y in range(a.shape[0]) if (a[y, :, 3] > 0).sum() > 20)
    a[ledge:, :, 3] = 0  # PixelLab drew the tree on a ledge; the map has its own ground
    src = trimmed(Image.fromarray(a))
    base = from_image(quantize(src, subset("rock", "sand")))
    w, h = base.w, base.h
    # The split: a bright crack runs down the trunk, then the halves lean apart.
    xs = [x for (x, y) in base.px if y == h - 2]
    mid = (min(xs) + max(xs)) // 2 if xs else w // 2
    crack = base.copy()
    for y in range(h // 3, h - 1):
        if (mid, y) in crack.px:
            crack.put(mid, y, "x")
    split = Canvas(w, h)
    for (x, y), col in base.px.items():
        dx = (-1 if x < mid else 1) if y < h - 4 else 0
        split.put(x + dx, y, col)
    for y in range(h // 3, h - 4):
        split.erase([(mid, y)])
    # Burnt: charred a step darker, embers glowing in the cracks.
    charred = from_image(shift(split.image(), -1))
    r = random.Random(7)
    embers = [p for p in sorted(charred.px) if r.random() < 0.05 and p[1] > h // 4]
    burnt = []
    for k in range(3):
        c = charred.copy()
        lit = [p for i, p in enumerate(embers) if (i + k) % 3]
        for p in lit:
            c.put(*p, "S" if (p[0] + k) % 2 else "s")
        burnt.append((c, 220, lit, 255, None))
    m = Manifest("clifftop_tree", w, h, layers=[("colour", True), ("emissive", False)])
    prev = []
    build(m, [(base, 500, None, 0, None), (crack, 80, None, 0, None), (split, 200, None, 0, None)] + burnt, prev)
    m.tag("stand", 1, 1)
    m.tag("split", 2, 3, rep=1)
    m.tag("burnt", 4, 6)
    return m, prev


# ---- Caverns: fungus and the rock dam ---------------------------------------------------

FUNGUS = [
    "................",
    "....yyy.........",
    "...yFFFy.....y..",
    "..yFFyFFy...yFy.",
    "..KKKKKKK..yFFFy",
    ".....f.....KKKKK",
    ".....f..yy...f..",
    ".....f.yFFy..f..",
    ".....f.KKKK..f..",
    "....ff...f...f..",
    "....f....f..ff..",
    "...ff....ff.f...",
]


def fungus():
    base = Canvas(16, 12).rows(FUNGUS)
    base = outlined(base)
    glow_pts = [p for p, col in base.px.items() if col in (LEG["y"], LEG["F"])]
    drowned = Canvas(16, 12)
    dark = {LEG["y"]: LEG["f"], LEG["F"]: LEG["f"], LEG["f"]: LEG["p"]}
    drowned.px = {p: dark.get(col, col) for p, col in base.px.items()}
    m = Manifest("caverns_fungus", 16, 12, layers=[("colour", True), ("emissive", False)])
    prev = []
    # The glow breathes: full, softer, full, brighter caps only.
    build(m, [(base, 400, glow_pts, 255, None), (base, 400, glow_pts, 190, None), (base, 400, glow_pts, 150, None), (base, 400, glow_pts, 190, None),
              (drowned, 500, None, 0, None)], prev)
    m.tag("glow", 1, 4)
    m.tag("drowned", 5, 5)
    return m, prev


def boulders(w, h, seed):
    """A heap of shaded boulders, lit from the top left, in the rock ramp."""
    r = random.Random(seed)
    ramp = ["2b2733", "443c45", "665248", "8a7a72"]
    c = Canvas(w, h)
    stones = []
    for row, (y, n, rad) in enumerate(((h - 6, 4, 6), (h - 15, 3, 6), (h - 23, 2, 5), (h - 29, 1, 4))):
        for k in range(n):
            x = int((k + 0.5) * w / n) + r.randint(-2, 2)
            stones.append((x, y + r.randint(-1, 1), rad + r.randint(-1, 1)))
    for cx, cy, rad in stones:
        for y in range(cy - rad, cy + rad + 1):
            for x in range(cx - rad - 1, cx + rad + 2):
                dx, dy = (x - cx) / (rad + 1.2), (y - cy) / rad
                if dx * dx + dy * dy <= 1:
                    light = -0.6 * dx - 0.8 * dy  # top-left light
                    i = 0 if light < -0.45 else 1 if light < 0.1 else 2 if light < 0.55 else 3
                    c.put(x, y, ramp[i])
        # the stone's own dark edge, so neighbours read as separate stones
        for y in range(cy - rad, cy + rad + 1):
            for x in range(cx - rad - 1, cx + rad + 2):
                dx, dy = (x - cx) / (rad + 1.2), (y - cy) / rad
                if 0.82 <= dx * dx + dy * dy <= 1 and dy > -0.2:
                    c.put(x, y, "151627")
    return outlined(c)


def dam():
    base = boulders(40, 36, 5)
    cracked = base.copy()
    r = random.Random(3)
    # Cracks: dark lines wandering down from three points along the top.
    xs = sorted(x for (x, y) in base.px)
    for start in (xs[len(xs) // 4], xs[len(xs) // 2], xs[3 * len(xs) // 4]):
        x = start
        top = min(y for (xx, y) in base.px if xx == x)
        for y in range(top + 1, base.h - 2):
            if (x, y) in cracked.px:
                cracked.put(x, y, "K")
            x += r.choice((-1, 0, 0, 1))
    # Water seeping through the lowest crack.
    for y in range(base.h - 6, base.h - 1):
        x = xs[len(xs) // 2] + (y % 2)
        if (x, y) in cracked.px:
            cracked.put(x, y, "4a96b0")
    m = Manifest("caverns_dam", base.w, base.h)
    prev = []
    build(m, [(base, 500, None, 0, None), (cracked, 500, None, 0, None)], prev)
    m.tag("whole", 1, 1)
    m.tag("cracked", 2, 2)
    return m, prev


# ---- Forge: lever, furnace, anvil -------------------------------------------------------

LEVER_BASE = [
    "..KKKKKKKK..",
    ".KDIIIIIIDK.",
    ".KDDDDDDDDK.",
    ".KPPPPPPPPK.",
    ".KKKKKKKKKK.",
]


def lever(knob):
    c = Canvas(12, 14).rows(LEVER_BASE, 0, 9)
    h = Canvas(12, 14)
    h.line((6, 8), knob, "I")
    kx, ky = knob
    h.rows(["LR", "RR"], kx - 1 if kx > 6 else kx, ky - 1)
    return c.overlay(h)


def forge_lever():
    m = Manifest("forge_lever", 12, 14)
    prev = []
    build(m, [(lever((2, 2)), 400, None, 0, None), (lever((6, 1)), 80, None, 0, None), (lever((10, 2)), 400, None, 0, "pulled")], prev)
    m.tag("up", 1, 1)
    m.tag("pull", 1, 3, rep=1)
    m.tag("down", 3, 3)
    return m, prev


def forge_furnace():
    src = Image.open(f"{RAW}/forge.png").convert("RGBA").crop((200, 88, 236, 135))
    a = np.array(src)
    for y in range(a.shape[0]):
        for x in range(a.shape[1]):
            inside = 3 <= x <= 32 and (y >= 15 or ((x - 17.5) / 15.5) ** 2 + ((y - 15) / 12.5) ** 2 <= 1)
            if not inside:
                a[y, x, 3] = 0
    base = from_image(quantize(Image.fromarray(a), subset("rock", "cloth")))
    # The mouth: the darkest pixels in the middle of the door hold the fire.
    mouth = [(x, y) for (x, y), col in base.px.items() if 12 <= x <= 22 and 18 <= y <= 30 and col in (LEG["K"], LEG["P"], LEG["r"])]
    frames = []
    for k in range(3):
        c = base.copy()
        r = random.Random(k)
        for p in mouth:
            c.put(*p, r.choice(("S", "L", "R", "L")))
        frames.append((c, 120, mouth, 255, None))
    m = Manifest("forge_furnace", base.w, base.h, layers=[("colour", True), ("emissive", False)])
    prev = []
    build(m, frames, prev)
    m.tag("burn", 1, 3)
    return m, prev


ANVIL = [
    "KKKKKKKKKKKKKKKKKKK.....",
    "KIIIIIIIIIIIIIIIIIIKKKK.",
    "KDDDDDDDDDDDDDDDDDDIIIIK",
    "KPDDDDDDDDDDDDDDDDDDDDK.",
    ".KPPPPPPDDDDDDDDDPPKKK..",
    "..KKKKKPPDDDDDDPKK......",
    "......KPPDDDDDPK........",
    "......KPPDDDDDPK........",
    ".....KPPPPDDDPPPK.......",
    "....KPPPPPPPPPPPPK......",
    "...KKKKKKKKKKKKKKKK.....",
]


def forge_anvil():
    m = Manifest("forge_anvil", 24, 11)
    prev = []
    build(m, [(Canvas(24, 11).rows(ANVIL), 500, None, 0, None)], prev)
    m.tag("idle", 1, 1)
    return m, prev


# ---- Creatures --------------------------------------------------------------------------

BEETLE = [  # 10x7, facing right
    [
        "..........",
        "...KKKK...",
        "..KnNNnKK.",
        ".KnNNNnnKK",
        ".KKKKKKKKK",
        "..K.K.K...",
        ".K..K..K..",
    ],
    [
        "..........",
        "...KKKK...",
        "..KnNNnKK.",
        ".KnNNNnnKK",
        ".KKKKKKKKK",
        "...K.K.K..",
        "..K..K..K.",
    ],
]


def shaft_beetle():
    m = Manifest("shaft_beetle", 10, 7)
    prev = []
    walk = [Canvas(10, 7).rows(f) for f in BEETLE]
    flee = [walk[0].shifted(0, -1), walk[1]]
    build(m, [(walk[0], 160, None, 0, None), (walk[1], 160, None, 0, None), (flee[0], 70, None, 0, None), (flee[1], 70, None, 0, None)], prev)
    m.tag("walk", 1, 2)
    m.tag("flee", 3, 4)
    return m, prev


BAT = [  # 13x8, wings up, level, down
    [
        "KK.........KK",
        "KnK.......KnK",
        ".KnK.KKK.KnK.",
        "..KnKnnnKnK..",
        "...KKnwnKK...",
        ".....KKK.....",
        ".............",
        ".............",
    ],
    [
        ".............",
        ".............",
        ".....KKK.....",
        "KKKKKnnnKKKKK",
        "KnnnnnwnnnnnK",
        ".KKK.KKK.KKK.",
        ".............",
        ".............",
    ],
    [
        ".............",
        ".............",
        ".....KKK.....",
        "...KKnnnKK...",
        "..KnKnwnKnK..",
        ".KnK.KKK.KnK.",
        "KnK.......KnK",
        "KK.........KK",
    ],
]


def caverns_bat():
    m = Manifest("caverns_bat", 13, 8)
    prev = []
    f = [Canvas(13, 8).rows(r) for r in BAT]
    build(m, [(f[0], 110, None, 0, None), (f[1], 110, None, 0, None), (f[2], 110, None, 0, None), (f[1], 110, None, 0, None),
              (f[0], 60, None, 0, None), (f[2], 60, None, 0, None)], prev)
    m.tag("fly", 1, 4)
    m.tag("flee", 5, 6)
    return m, prev


RAT = [  # 12x6, facing right
    [
        "............",
        "........KK..",
        "...KKKKKhKK.",
        "KKKhhhhhhhSK",
        "..KhhhhhhKK.",
        "...K.K..K.K.",
    ],
    [
        "............",
        "........KK..",
        "...KKKKKhKK.",
        "KKKhhhhhhhSK",
        "..KhhhhhhKK.",
        "..K..K.K..K.",
    ],
]


def forge_rat():
    m = Manifest("forge_rat", 12, 7, layers=[("colour", True), ("emissive", False)])
    prev = []
    run = [Canvas(12, 7).rows(r, 0, 1) for r in RAT]
    frames = [(run[0], 90, None, 0, None), (run[1], 90, None, 0, None)]
    # Burning: flames (skin and cloth colours, never lava's) lick up from its back.
    for k, flames in enumerate((["....S.L.....", "...LRSLR....", "..RL.RL....."], ["......S.....", "...S.LRS....", "..LRRL.R...."])):
        c = run[k].copy()
        fl = Canvas(12, 7).rows(flames, 0, 0)
        for p, col in fl.px.items():
            c.px[p] = col
        frames.append((c, 80, list(fl.px), 255, None))
    build(m, frames, prev)
    m.tag("run", 1, 2)
    m.tag("burn", 3, 4)
    return m, prev


ALL = [tree, fungus, dam, forge_lever, forge_furnace, forge_anvil, shaft_beetle, caverns_bat, forge_rat]

if __name__ == "__main__":
    paths = []
    for make in ALL:
        m, prev = make()
        paths.append(m.write())
        sheet_preview(m.name, prev, scale=6)
    print("MANIFESTS = { " + ", ".join(f'"{p}"' for p in paths) + " }")
