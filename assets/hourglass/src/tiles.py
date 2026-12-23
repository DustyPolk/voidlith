"""Tilesets and blank Tiled maps for the four set pieces: assets/hourglass/<piece>.{png,tsj,tmj}
with the side files <piece>_n.png (normals), <piece>_o.png (occluders) and, where things
glow, <piece>_e.png (emissive).

Tileset layout, 8 columns of 16 px tiles, 3 rows:
  ids 0-15  the approved Wang tiles. id = NW*8 + NE*4 + SW*2 + SE, a bit set where that
            corner is ground. id 0 is empty. Solid when two or more corners are ground.
  ids 16-19 back wall: the full ground tile two steps darker (and mirrored), not solid.
  ids 20-23 the piece's own tiles (PIECE_TILES below).
The .tsj carries a Tiled corner Wang set ("ground"), so the terrain brush paints ground.

Each map is a blank layout: the ground's shape, the back wall, a little decor, and named
object layers (markers, props, creatures, lights, sounds) with anchor points for the
other set pieces. Run from this folder: python tiles.py
"""
import json, math, os, random
import numpy as np
from PIL import Image
from kit import Tiles, shift
from pal import rgb
from sprites import OUT, ROOT, LEG, Canvas

T = 16
BASE = 7  # decor stands on row 7: the ground's surface is row 8 of an edge tile
RAW = os.path.join(os.path.dirname(os.path.abspath(__file__)), "raw")
PIECES = ["clifftop", "shaft", "caverns", "forge"]


def wang_tiles(piece):
    t = Tiles(f"{RAW}/q_{piece}.png", f"{RAW}/ts_{piece}.json")
    tiles = [Image.new("RGBA", (T, T))]
    for m in range(1, 16):
        key = ((m >> 3) & 1, (m >> 2) & 1, (m >> 1) & 1, m & 1)  # NW, NE, SW, SE
        tiles.append(t.by[key])
    return tiles


def back_tiles(full, steps=-2):
    flip = full.transpose(Image.FLIP_LEFT_RIGHT)
    return [shift(full, steps), shift(flip, steps), shift(full.transpose(Image.FLIP_TOP_BOTTOM), steps), shift(full.transpose(Image.ROTATE_180), steps)]


# ---- the pieces' own tiles -------------------------------------------------------------

def blades(seed, colours, heights):
    r = random.Random(seed)
    c = Canvas(T, T)
    for x in range(T):
        if r.random() < 0.55:
            h = r.randint(*heights)
            lean = r.choice((-1, 0, 0, 1))
            for k in range(h):
                c.put(x + (lean if k > h // 2 else 0), BASE - k, colours[min(len(colours) - 1, k * len(colours) // max(1, h))])
    return c


def speckle(seed, base, dots):
    r = random.Random(seed)
    c = Canvas(T, T)
    for y in range(T):
        for x in range(T):
            col = base
            for colour, p in dots:
                if r.random() < p:
                    col = colour
            c.put(x, y, col)
    return c


def mushroom(c, x, base, stem, cap):
    """A glowing mushroom: a stem `stem` px tall standing on row `base`, a cap `cap` px wide."""
    top = base - stem
    for y in range(top, base + 1):
        c.put(x, y, "f")
    half = cap // 2
    c.put(x, top - 2, "y")
    for dx in range(-half + 1, half):
        c.put(x + dx, top - 1, "y" if abs(dx) < half - 1 else "F")
    for dx in range(-half, half + 1):
        c.put(x + dx, top, "F")


def fungus(variant):
    c = Canvas(T, T)
    if variant == 0:
        mushroom(c, 4, BASE, 2, 6); mushroom(c, 10, BASE, 1, 4); mushroom(c, 13, BASE, 0, 2)
    else:
        mushroom(c, 3, BASE, 1, 4); mushroom(c, 9, BASE, 3, 6); mushroom(c, 14, BASE, 1, 2)
    out = Canvas(T, T).overlay(c, outline="K")
    return out


DROWN = {LEG["y"]: LEG["f"], LEG["F"]: LEG["f"], LEG["f"]: LEG["p"]}


def drowned(c):
    d = Canvas(T, T)
    d.px = {p: DROWN.get(col, col) for p, col in c.px.items()}
    return d


def lava(surface):
    c = Canvas(T, T)
    for x in range(T):
        crest = 2 + round(math.sin(x / 2.5) * 1.2) if surface else -1
        for y in range(max(0, crest), T):
            d = y - crest if surface else y + 6
            if d == 0: col = "u" if (x // 3) % 3 else "e"
            elif d < 3: col = "e"
            elif d < 8: col = "c" if (x + d * 3) % 11 else "e"
            else: col = "a" if (x * 7 + d * 5) % 13 else "c"
            c.put(x, y, col)
    return c


def grate():
    c = Canvas(T, T)
    c.rows(["KKKKKKKKKKKKKKKK", "IIIIIIIIIIIIIIII", "DDDDDDDDDDDDDDDD", "KKKKKKKKKKKKKKKK",
            "KD.KD.KD.KD.KD.K", "KD.KD.KD.KD.KD.K", "KKKKKKKKKKKKKKKK"])
    return c


def chain():
    c = Canvas(T, T)
    for y in range(T):
        c.put(7, y, "K"); c.put(8, y, "D" if (y // 4) % 2 else "I"); c.put(9, y, "K")
    return c


def beam():
    c = Canvas(T, T)
    c.rows(["KKKKKKKKKKKKKKKK", "bbbbbbbbbbbbbbbb", "hhhhbhhhhhhhbhhh", "hhhhhhhhhhhhhhhh", "BhhhhhhhBhhhhhhh", "BBBBBBBBBBBBBBBB", "KKKKKKKKKKKKKKKK"], 0, 3)
    return c


def post():
    c = Canvas(T, T)
    for y in range(T):
        c.rows(["KbhhhBK"], 5, y)
    return c


def piece_tiles(piece):
    """Four tiles (as Canvas), whether each is solid, and the glow of each colour (0-255)."""
    if piece == "clifftop":
        dry = ("2", "3", "G")
        burnt = ("p", "P", "D")
        return [blades(1, dry, (3, 6)), blades(2, dry, (2, 5)), blades(3, burnt, (1, 3)), blades(4, burnt, (1, 3))], [False] * 4, {}
    if piece == "shaft":
        sand = [speckle(5, "b", [("G", 0.18), ("h", 0.1)]), speckle(6, "b", [("G", 0.12), ("h", 0.16)])]
        return sand + [beam(), post()], [True, True, False, False], {}
    if piece == "caverns":
        a, b = fungus(0), fungus(1)
        return [a, b, drowned(a), drowned(b)], [False] * 4, {LEG["y"]: 255, LEG["F"]: 150}
    if piece == "forge":
        return [lava(True), lava(False), grate(), chain()], [False, False, True, False], {LEG["u"]: 255, LEG["e"]: 220, LEG["c"]: 160, LEG["a"]: 90}
    raise ValueError(piece)


# ---- side files ------------------------------------------------------------------------

def normals(img):
    """Normal map: a bevel from each tile's edge of transparency, plus the art's own light and
    dark (light pixels stand out, dark mortar sinks). Red = right, green = up, 128 flat."""
    a = np.array(img.convert("RGBA")).astype(np.float64)
    alpha = a[..., 3] > 0
    lum = (0.2126 * a[..., 0] + 0.7152 * a[..., 1] + 0.0722 * a[..., 2]) / 255.0
    h, w = alpha.shape
    # Distance to the nearest transparent pixel within the same tile, capped at 3.
    dist = np.zeros((h, w))
    for ty in range(0, h, T):
        for tx in range(0, w, T):
            m = alpha[ty:ty + T, tx:tx + T]
            d = np.where(m, 3.0, 0.0)
            for k in range(3):
                shrunk = m.copy()
                shrunk[1:, :] &= m[:-1, :]; shrunk[:-1, :] &= m[1:, :]
                shrunk[:, 1:] &= m[:, :-1]; shrunk[:, :-1] &= m[:, 1:]
                d = np.where(m & ~shrunk & (d == 3.0), float(k), d)
                m = shrunk
            dist[ty:ty + T, tx:tx + T] = d
    height = dist / 3.0 * 0.6 + lum * 1.4
    gx = np.zeros_like(height); gy = np.zeros_like(height)
    gx[:, 1:-1] = (height[:, 2:] - height[:, :-2]) / 2
    gy[1:-1, :] = (height[2:, :] - height[:-2, :]) / 2
    nx, ny, nz = -gx * 2.0, gy * 2.0, np.ones_like(height)  # ny is up: +dh/dy(down)
    n = np.sqrt(nx ** 2 + ny ** 2 + nz ** 2)
    out = np.zeros((h, w, 4), np.uint8)
    out[..., 0] = np.clip(128 + nx / n * 127, 0, 255)
    out[..., 1] = np.clip(128 + ny / n * 127, 0, 255)
    out[..., 2] = np.clip(nz / n * 255, 0, 255)
    out[..., 3] = np.where(alpha, 255, 0)
    out[~alpha] = 0
    return Image.fromarray(out, "RGBA")


def mask_of(img, keep):
    """White where `keep(x, y, rgb)` holds on an opaque pixel."""
    a = np.array(img.convert("RGBA"))
    out = np.zeros_like(a)
    for y in range(a.shape[0]):
        for x in range(a.shape[1]):
            if a[y, x, 3]:
                v = keep(x, y, "%02x%02x%02x" % tuple(a[y, x, :3]))
                if v:
                    out[y, x] = (v, v, v, 255)
    return Image.fromarray(out, "RGBA")


# ---- the tileset -----------------------------------------------------------------------

def build_tileset(piece):
    wang = wang_tiles(piece)
    extra, extra_solid, glow = piece_tiles(piece)
    tiles = wang + back_tiles(wang[15]) + [c.image() for c in extra]
    assert len(tiles) == 24
    img = Image.new("RGBA", (8 * T, 3 * T))
    for i, t in enumerate(tiles):
        img.alpha_composite(t, ((i % 8) * T, (i // 8) * T))
    solid = [bin(i).count("1") >= 2 for i in range(16)] + [False] * 4 + extra_solid
    img.save(f"{OUT}/{piece}.png")
    normals(img).save(f"{OUT}/{piece}_n.png")
    mask_of(img, lambda x, y, c: 255 if solid[(y // T) * 8 + x // T] else 0).save(f"{OUT}/{piece}_o.png")
    if glow:
        mask_of(img, lambda x, y, c: glow.get(c, 0)).save(f"{OUT}/{piece}_e.png")
    write_tsj(piece, solid)
    return solid


def write_tsj(piece, solid):
    tiles = [{"id": i, "properties": [{"name": "solid", "type": "bool", "value": True}], "type": "tile"} for i, s in enumerate(solid) if s]
    wangtiles = [{"tileid": m, "wangid": [0, (m >> 2) & 1, 0, m & 1, 0, (m >> 1) & 1, 0, (m >> 3) & 1]} for m in range(1, 16)]
    tsj = {
        "columns": 8, "image": f"{piece}.png", "imageheight": 3 * T, "imagewidth": 8 * T, "margin": 0,
        "name": piece, "spacing": 0, "tilecount": 24, "tiledversion": "1.12.2", "tileheight": T, "tiles": tiles,
        "tilewidth": T, "type": "tileset", "version": "1.10",
        "wangsets": [{"colors": [{"color": "#665248", "name": "ground", "probability": 1, "tile": 15}],
                      "name": "ground", "tile": 15, "type": "corner", "wangtiles": wangtiles}],
    }
    with open(f"{OUT}/{piece}.tsj", "w") as f:
        json.dump(tsj, f, indent=1)


# ---- the maps --------------------------------------------------------------------------

def ground_cells(corner, w, h):
    """Cells (gids) from a corner predicate: corner(x, y) is True where the corner is ground."""
    cells = []
    for y in range(h):
        for x in range(w):
            m = corner(x, y) * 8 + corner(x + 1, y) * 4 + corner(x, y + 1) * 2 + corner(x + 1, y + 1)
            cells.append(m + 1 if m else 0)
    return cells


def surface(corner, x, h, start=0):
    """The first ground corner row at or below `start` in corner column x (the floor)."""
    for y in range(start, h + 1):
        if corner(x, y):
            return y
    return h


class Map:
    def __init__(self, piece, w, h):
        self.piece, self.w, self.h = piece, w, h
        self.layers = {"back": [0] * (w * h), "ground": [0] * (w * h), "decor": [0] * (w * h)}
        self.objects = {k: [] for k in ("markers", "props", "creatures", "lights", "sounds")}
        self.next_id = 1

    def set(self, layer, x, y, tile_id):
        if 0 <= x < self.w and 0 <= y < self.h:
            self.layers[layer][y * self.w + x] = tile_id + 1

    def point(self, group, name, x, y):
        self.objects[group].append({"height": 0, "id": self.next_id, "name": name, "point": True, "rotation": 0, "type": "", "visible": True, "width": 0, "x": x, "y": y})
        self.next_id += 1

    def rect(self, group, name, x, y, w, h):
        self.objects[group].append({"height": h, "id": self.next_id, "name": name, "rotation": 0, "type": "", "visible": True, "width": w, "x": x, "y": y})
        self.next_id += 1

    def write(self):
        layers, lid = [], 1
        for name, data in self.layers.items():
            layers.append({"class": "tile_layer", "data": data, "height": self.h, "id": lid, "name": name, "opacity": 1, "type": "tilelayer", "visible": True, "width": self.w, "x": 0, "y": 0})
            lid += 1
        for name, objs in self.objects.items():
            layers.append({"class": "object_layer", "draworder": "topdown", "id": lid, "name": name, "objects": objs, "opacity": 1, "type": "objectgroup", "visible": True, "x": 0, "y": 0})
            lid += 1
        tmj = {"compressionlevel": -1, "height": self.h, "infinite": False, "layers": layers, "nextlayerid": lid, "nextobjectid": self.next_id,
               "orientation": "orthogonal", "renderorder": "right-down", "tiledversion": "1.12.2", "tileheight": T,
               "tilesets": [{"firstgid": 1, "source": f"{self.piece}.tsj"}], "tilewidth": T, "type": "map", "version": "1.10", "width": self.w}
        with open(f"{OUT}/{self.piece}.tmj", "w") as f:
            json.dump(tmj, f, indent=1)


def fill_ground(m, corner):
    m.layers["ground"] = ground_cells(corner, m.w, m.h)


def back_wall(m, inside, seed):
    r = random.Random(seed)
    for y in range(m.h):
        for x in range(m.w):
            if inside(x, y):
                m.set("back", x, y, 16 + (r.random() < 0.3) * r.randint(1, 3))


def clifftop():
    W, H = 64, 24
    def g(x):
        if x <= 2: return 6
        if x < 44: return 14 + round(math.sin(x / 5.0))
        if x < 48: return 14 + (x - 43) + 1
        return 20
    corner = lambda x, y: y >= g(x)
    m = Map("clifftop", W, H)
    fill_ground(m, corner)
    r = random.Random(11)
    for x in range(3, W):
        s = surface(corner, x, H)
        if surface(corner, x + 1, H) == s and s >= 1 and r.random() < 0.6:
            m.set("decor", x, s - 1, 20 + r.randint(0, 1))
    m.point("markers", "start", 6 * T, g(6) * T)
    m.rect("markers", "shaft_mouth", 28 * T, (g(28) - 1) * T, 4 * T, 2 * T)
    m.rect("markers", "exit", 28 * T, g(28) * T, 4 * T, 2 * T)
    m.point("props", "dead_tree", 36 * T, g(36) * T)
    return m


def shaft():
    """The Shaft (set piece 2), 24 by 48 tiles. The game builds one destructible terrain from it:
    every drawn pixel of the ground layer becomes bedrock in its own colour, and the marker
    rectangles say where the destructible parts go (gravel, the rock plug, the sand pocket on
    its timber deck, the post under the deck and the stone pier it stands on, and the beetles'
    burrows). From the top: the mouth; an overhang over shelf A, where gravel chokes the way
    to the drop on the left; the plug the first bomb opens; the sand pocket on its deck beside
    ledge C, over the deep chamber it pours into; at the chamber's foot, the rubble door the
    last bomb opens on the way out."""
    W, H = 24, 48

    def corner(x, y):
        if 1 <= x <= 3 and 44 <= y <= 45:  # the way out: a tunnel into the left wall
            return False
        if x <= 3 or x >= 21 or y >= 46:
            return True
        if x == 4 and 14 <= y <= 17:  # a bulge in the left wall
            return True
        if 38 <= y <= 40 and x <= 6:  # the low ledge the second beetle lives on
            return True
        if x == 20 and (6 <= y <= 9 or 38 <= y <= 41):  # and in the right
            return True
        if 4 <= y <= 9 and x <= 10:  # the overhang over the gravel
            return True
        if 11 <= y <= 12 and x >= 7:  # shelf A
            return True
        if 20 <= y <= 24 and x == 12:  # the sand pocket's left wall
            return True
        if 26 <= y <= 27 and x <= 10:  # ledge C, where the hero watches the cascade
            return True
        return False

    m = Map("shaft", W, H)
    fill_ground(m, corner)
    back_wall(m, lambda x, y: True, 21)
    m.point("markers", "start", 14.5 * T, 1.5 * T)
    m.rect("markers", "gravel", 7.5 * T, 9.5 * T, 4 * T, 1 * T)
    m.rect("markers", "plug", 3 * T, 19.5 * T, 18 * T, 10)
    m.point("markers", "rubble", 10 * T, 19.5 * T)
    m.rect("markers", "sand_pocket", 12.5 * T, 20.125 * T, 8 * T, 4.375 * T)
    m.rect("markers", "deck", 11.5 * T, 24.5 * T, 9.5 * T, 7)
    m.rect("markers", "post", 14.75 * T, 25 * T, 7, 100)
    m.rect("markers", "pier", 14 * T, 31.25 * T, 2 * T, 14.25 * T)
    m.rect("markers", "ledge", 3.5 * T, 25.5 * T, 7 * T, 1 * T)
    m.rect("markers", "door", 3 * T, 43.5 * T, 8, 2 * T)
    m.rect("markers", "exit", 0.5 * T, 43.5 * T, 2 * T, 2 * T)
    m.rect("markers", "burrow", 20.25 * T, 18.75 * T, 3 * T, 12)
    m.rect("markers", "burrow", 22.5 * T, 17 * T, 12, 2.5 * T)
    m.rect("markers", "burrow", 1 * T, 36.75 * T, 2.75 * T, 12)
    m.rect("markers", "burrow", 1 * T, 35 * T, 12, 2.5 * T)
    m.point("creatures", "beetle", 17.5 * T, 19.5 * T)
    m.point("creatures", "beetle", 5.5 * T, 37.5 * T)
    # Timber sets on the back wall: posts at a rectangle's sides, a cap along its top.
    m.rect("markers", "timber", 11.5 * T, 3.75 * T, 7 * T, 6.25 * T)
    m.rect("markers", "timber", 6 * T, 13.5 * T, 13.5 * T, 6 * T)
    m.rect("markers", "timber", 8.5 * T, 38.5 * T, 4.5 * T, 5.5 * T)
    return m


def caverns():
    W, H = 72, 28
    def ceil(x):
        if x in (20, 21, 52): return -1  # cracks to the surface: god rays come through
        return 3 + round(1.5 * math.sin(x / 6.0) + 0.5 * math.sin(x / 2.7))
    def floor(x):
        f = 22 + round(2 * math.sin(x / 9.0))
        return f + 2 if 8 <= x <= 38 else f
    corner = lambda x, y: x <= 1 or x >= W - 1 or y <= ceil(x) or y >= floor(x)
    m = Map("caverns", W, H)
    fill_ground(m, corner)
    back_wall(m, lambda x, y: True, 31)
    r = random.Random(17)
    for x in range(4, W - 3):
        s = surface(corner, x, H, 10)
        if surface(corner, x + 1, H, 10) == s and r.random() < 0.3:
            m.set("decor", x, s - 1, 20 + r.randint(0, 1))
    m.point("markers", "start", 4 * T, floor(4) * T)
    m.rect("markers", "flood", 8 * T, 14 * T, 31 * T, (floor(20) - 14) * T)
    m.rect("markers", "exit", (W - 4) * T, (floor(W - 4) - 2) * T, 2 * T, 2 * T)
    m.point("props", "dam", 40 * T, floor(40) * T)
    for x in (12, 26, 33):
        m.point("props", "fungus", x * T, floor(x) * T)
    m.point("creatures", "bat", 30 * T, 8 * T)
    m.point("creatures", "bat", 58 * T, 9 * T)
    return m


def forge():
    """The Forge, left to right: the lavafall chamber, its iron grate bridge over a lava pit
    under a crack in the roof (the time bubble); the corridor with the pressure plate and
    the gate; the hall with the furnace, the anvil and the cracked roof (the cave-in), a
    hole in its floor down to the undercroft, and the way out at the undercroft's end.
    The lava, the grate, the gate and the cracked roof are made in code (forge.rs)."""
    W, H = 64, 24
    open_ = [
        (2, 20, 4, 13),    # the lavafall chamber
        (12, 12, 0, 3),    # the crack the lava pours through
        (7, 16, 14, 19),   # the lava pit under the bridge
        (20, 37, 8, 13),   # the corridor
        (33, 35, 10, 13),  # under the gate's lintel
        (36, 62, 6, 13),   # the hall
        (43, 44, 14, 14),  # the hole in the hall's floor
        (43, 62, 15, 19),  # the undercroft
    ]
    lintel = lambda x, y: 34 <= x <= 35 and y <= 9
    # Three steps up at the undercroft's end, to the way out.
    steps = lambda x, y: (56 <= x <= 58 and y >= 19) or (59 <= x <= 60 and y >= 18) or (61 <= x and y >= 17)
    corner = lambda x, y: lintel(x, y) or steps(x, y) or not any(a <= x <= b and c <= y <= d for a, b, c, d in open_)
    m = Map("forge", W, H)
    fill_ground(m, corner)
    back_wall(m, lambda x, y: True, 41)
    # Chains, some holding a crucible of molten metal at their foot.
    for x, top, n in ((5, 4, 3), (18, 4, 5), (40, 6, 3), (52, 6, 2), (58, 6, 4)):
        for y in range(top, top + n):
            m.set("decor", x, y, 23)
    for x, top, n in ((23, 8, 2), (30, 8, 2), (46, 6, 3), (51, 15, 1)):
        for y in range(top, top + n):
            m.set("decor", x, y, 23)
        m.point("lights", "crucible", (x + 0.5) * T, (top + n) * T + 6)
    m.point("markers", "start", 3 * T, 13.5 * T)
    m.rect("markers", "time_bubble", 9 * T, 0, 6 * T, 19 * T)
    m.rect("markers", "lavafall", 11.5 * T, 0, 1 * T, 4 * T)
    m.rect("markers", "lava_pool", 6.5 * T, 16.5 * T, 10 * T, 3 * T)
    m.rect("markers", "bridge", 6.5 * T, 13.5 * T, 10 * T, 0.5 * T)
    m.rect("markers", "oil_trough", 18 * T, 13.5 * T, 5 * T, 3)
    m.point("markers", "drip", 20.5 * T, 7.5 * T)
    m.point("markers", "plate", 26 * T, 13.5 * T)
    m.rect("markers", "gate", 34 * T, 9.5 * T, 1 * T, 4 * T)
    m.rect("markers", "cave_in", 48 * T, 5.5 * T, 10 * T, 3 * T)
    m.rect("markers", "hole", 42.5 * T, 13.5 * T, 2 * T, 1 * T)
    m.rect("markers", "exit", 60.5 * T, 15 * T, 2 * T, 2 * T)
    m.point("props", "lever", 32.5 * T, 13.5 * T)
    m.point("props", "furnace", 38.5 * T, 13.5 * T)
    m.point("props", "anvil", 41 * T, 13.5 * T)
    m.point("creatures", "rat", 55 * T, 13.5 * T)
    return m


if __name__ == "__main__":
    for piece, make in (("clifftop", clifftop), ("shaft", shaft), ("caverns", caverns), ("forge", forge)):
        build_tileset(piece)
        make().write()
        print("ok", piece)
