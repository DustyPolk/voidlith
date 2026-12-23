"""The Forge's two props drawn for its puzzle: the pressure plate that anyone
standing on it holds down, and the iron gate it raises. Built like props.py's, through
build_aseprite.lua: python forge_props.py, then the MANIFESTS line it prints.
"""
from sprites import Canvas, Manifest, sheet_preview
from props import build

# The plate, set into the floor: a brass plate on an iron rim. Pressed, it sinks two
# pixels and a rune in it glows the colour of the hourglass's own light.
PLATE_UP = [
    "..................",
    "..KKKKKKKKKKKKKK..",
    ".KbGGGGGGGGGGGGbK.",
    "KDhbbbbbbbbbbbbhDK",
    "KKKKKKKKKKKKKKKKKK",
]
PLATE_DOWN = [
    "..................",
    "..................",
    "..KKKKKKKKKKKKKK..",
    "KDhbbyFyyyyFybbhDK",
    "KKKKKKKKKKKKKKKKKK",
]


def forge_plate():
    up, down = Canvas(18, 5).rows(PLATE_UP), Canvas(18, 5).rows(PLATE_DOWN)
    rune = [p for p, c in down.px.items() if c in ("6fe0b0", "2e8c74")]
    m = Manifest("forge_plate", 18, 5, layers=[("colour", True), ("emissive", False)])
    prev = []
    build(m, [(up, 500, None, 0, None), (down, 500, rune, 255, None)], prev)
    m.tag("up", 1, 1)
    m.tag("down", 2, 2)
    return m, prev


def forge_gate():
    """A portcullis 16 wide and 64 tall: four iron bars, three cross bars, spikes below."""
    w, h = 16, 64
    c = Canvas(w, h)
    bars = (1, 5, 10, 14)
    for x in bars:
        for y in range(h - 3):
            c.put(x, y, "K")
            c.put(x + 1, y, "I" if y % 9 else "W")
        c.put(x, h - 3, "K")
        c.put(x + 1, h - 3, "D")
        c.put(x + 1, h - 2, "D")
        c.put(x + 1, h - 1, "K")
        c.put(x, h - 2, "K")
    for y in (4, 26, 48):
        for x in range(w):
            c.put(x, y, "K")
            c.put(x, y + 1, "D")
            c.put(x, y + 2, "P")
            c.put(x, y + 3, "K")
        for x in bars:
            c.put(x + 1, y + 1, "W")
    m = Manifest("forge_gate", w, h)
    prev = []
    build(m, [(c, 1000, None, 0, None)], prev)
    m.tag("shut", 1, 1)
    return m, prev


def forge_back_wall():
    """Redraws the Forge tileset's back wall (tiles 16 to 19) as the approved mock has it:
    dark blue bricks in courses 8 px high, black mortar, a lit top edge; the four differ
    only in their cracks, so that the courses run on from tile to tile.
    The tileset's own back wall was two steps darker than its ground: black on screen."""
    import os
    from PIL import Image
    from pal import rgb
    from sprites import OUT
    path = os.path.join(OUT, "forge.png")
    im = Image.open(path).convert("RGBA")
    brick, mortar, lit, crack = "151627", "0a0a12", "232540", "0a0a12"
    for k in range(4):
        x0, y0 = (16 + k) % 8 * 16, (16 + k) // 8 * 16
        for y in range(16):
            for x in range(16):
                course = y // 8
                bx = (x + (8 if course % 2 else 0)) % 16
                c = brick
                if y % 8 == 7 or bx == 0:
                    c = mortar
                elif y % 8 == 0:
                    c = lit
                if k == 2 and (x - y // 2) == 5 and y % 8 not in (0, 7):
                    c = crack
                if k == 3 and x == 11 and 9 <= y <= 13:
                    c = crack
                im.putpixel((x0 + x, y0 + y), rgb(c) + (255,))
    im.save(path)
    return path


if __name__ == "__main__":
    print("redrew", forge_back_wall())
    paths = []
    for make in (forge_plate, forge_gate):
        m, prev = make()
        paths.append(m.write())
        sheet_preview(m.name, prev, scale=6)
    print("MANIFESTS = { " + ", ".join(f'"{p}"' for p in paths) + " }")
