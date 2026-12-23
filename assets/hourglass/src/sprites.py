"""Shared kit for Hourglass's hand-drawn sprites: canvases drawn from text rows, lines and
auto outlines, and the manifests that build_aseprite.lua turns into .aseprite files.

Paths: the repo root is three levels up; intermediate PNGs and manifests go to
target/hourglass/build/, the finished files to assets/hourglass/.
"""
import os
from PIL import Image
from pal import COLOURS, rgb

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "..", ".."))
OUT = os.path.join(ROOT, "assets", "hourglass")
BUILD = os.path.join(ROOT, "target", "hourglass", "build")
os.makedirs(BUILD, exist_ok=True)

# One legend for every hand-drawn sprite. Each letter is a palette colour.
LEG = {
    "K": "0a0a12", "k": "151627", "P": "2b2733", "p": "151627", "D": "443c45", "H": "443c45",
    "h": "665248", "B": "665248", "b": "a3804f", "g": "a3804f", "G": "d4b27a", "t": "a3804f", "T": "665248",
    "S": "ecb48c", "s": "c07858", "L": "c07858", "R": "a8443a", "r": "6a2a30",
    "W": "8a94ad", "w": "eef0e8", "I": "8a7a72", "i": "443c45", "O": "232540", "o": "50597a",
    "n": "34385a", "N": "50597a", "x": "eef0e8",
    # fungus glow, foliage, rock, lava
    "f": "1a3d3a", "F": "2e8c74", "y": "6fe0b0", "1": "2a3324", "2": "4a5530", "3": "7a7a3c",
    "4": "2b2733", "5": "443c45", "6": "665248", "7": "8a7a72",
    "a": "7a1c12", "c": "c8401a", "e": "f08a24", "u": "ffd166", "m": "6e4a6a",
}
for v in LEG.values():
    assert v in COLOURS, v


class Canvas:
    def __init__(self, w, h):
        self.w, self.h = w, h
        self.px = {}  # (x, y) -> hex colour

    def copy(self):
        c = Canvas(self.w, self.h)
        c.px = dict(self.px)
        return c

    def put(self, x, y, colour):
        if 0 <= x < self.w and 0 <= y < self.h:
            self.px[(x, y)] = LEG.get(colour, colour)

    def rows(self, rows, x0=0, y0=0, legend=None):
        legend = legend or LEG
        for dy, row in enumerate(rows):
            for dx, ch in enumerate(row):
                if ch != ".":
                    self.put(x0 + dx, y0 + dy, legend[ch])
        return self

    def erase(self, pts):
        for p in pts:
            self.px.pop(p, None)

    def line(self, a, b, colour):
        """Pixel line from a to b (inclusive), Bresenham."""
        (x0, y0), (x1, y1) = a, b
        dx, dy = abs(x1 - x0), -abs(y1 - y0)
        sx, sy = (1 if x0 < x1 else -1), (1 if y0 < y1 else -1)
        err = dx + dy
        pts = []
        while True:
            pts.append((x0, y0))
            if (x0, y0) == (x1, y1):
                break
            e2 = 2 * err
            if e2 >= dy:
                err += dy; x0 += sx
            if e2 <= dx:
                err += dx; y0 += sy
        for x, y in pts:
            self.put(x, y, colour)
        return pts

    def overlay(self, part, outline="K"):
        """Draws `part` on top, with a 1 px outline (4-neighbours) onto pixels that are empty here."""
        for (x, y), c in part.px.items():
            self.px[(x, y)] = c
        if outline:
            for (x, y) in list(part.px):
                for nx, ny in ((x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)):
                    if (nx, ny) not in part.px and (nx, ny) not in self.px and 0 <= nx < self.w and 0 <= ny < self.h:
                        self.px[(nx, ny)] = LEG[outline]
        return self

    def shifted(self, dx, dy):
        c = Canvas(self.w, self.h)
        for (x, y), col in self.px.items():
            c.put(x + dx, y + dy, col)
        return c

    def image(self):
        im = Image.new("RGBA", (self.w, self.h), (0, 0, 0, 0))
        for (x, y), c in self.px.items():
            im.putpixel((x, y), rgb(c) + (255,))
        return im

    def mask(self, pts, value=(255, 255, 255, 255)):
        """A data-layer image: `value` on the given pixels, transparent elsewhere."""
        im = Image.new("RGBA", (self.w, self.h), (0, 0, 0, 0))
        for p in pts:
            if p in self.px:
                im.putpixel(p, value)
        return im


class Manifest:
    """Frames and tags of one .aseprite file, written as a Lua table for build_aseprite.lua."""

    def __init__(self, name, w, h, layers=(("colour", True),), data=None):
        self.name, self.w, self.h = name, w, h
        self.layers = list(layers)
        self.frames, self.tags = [], []
        self.data = data
        self.dir = os.path.join(BUILD, name)
        os.makedirs(self.dir, exist_ok=True)

    def frame(self, ms, images, event=None):
        """images: {layer name: PIL image}. Returns the 1-based frame number."""
        n = len(self.frames) + 1
        cels = {}
        for layer, im in images.items():
            if im is None or im.getbbox() is None:
                continue
            path = os.path.join(self.dir, f"{n:03d}_{layer}.png")
            im.save(path)
            cels[layer] = path
        self.frames.append((ms, cels, event))
        return n

    def tag(self, name, frm, to, direction="forward", rep=0, event=None):
        self.tags.append((name, frm, to, direction, rep, event))

    def write(self):
        q = lambda s: '"' + s.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n") + '"'
        out = ["return {", f"  out = {q(os.path.join(OUT, self.name + '.aseprite'))},", f"  w = {self.w}, h = {self.h},"]
        out.append("  palette = {" + ", ".join(q(c) for c in COLOURS) + "},")
        if self.data:
            out.append(f"  data = {q(self.data)},")
        out.append("  layers = {" + ", ".join(f"{{ name = {q(n)}, visible = {str(v).lower()} }}" for n, v in self.layers) + "},")
        out.append("  frames = {")
        for ms, cels, event in self.frames:
            c = ", ".join(f"[{q(k)}] = {q(v)}" for k, v in cels.items())
            e = f", event = {q(event)}" if event else ""
            out.append(f"    {{ ms = {ms}, cels = {{ {c} }}{e} }},")
        out.append("  },")
        out.append("  tags = {")
        for name, frm, to, d, rep, event in self.tags:
            e = f", event = {q(event)}" if event else ""
            out.append(f"    {{ name = {q(name)}, from = {frm}, to = {to}, dir = {q(d)}, rep = {rep}{e} }},")
        out.append("  },")
        out.append("}")
        path = os.path.join(BUILD, self.name + ".lua")
        with open(path, "w") as f:
            f.write("\n".join(out) + "\n")
        return path


def sheet_preview(name, images, scale=6, bg="34385a"):
    """All frames side by side, scaled, on a background: for looking at, not for the game."""
    w, h = images[0].size
    out = Image.new("RGBA", ((w + 2) * len(images), h + 2), rgb(bg) + (255,))
    for i, im in enumerate(images):
        out.alpha_composite(im, (i * (w + 2) + 1, 1))
    out = out.resize((out.width * scale, out.height * scale), Image.NEAREST)
    path = os.path.join(BUILD, name + "_preview.png")
    out.save(path)
    return path
