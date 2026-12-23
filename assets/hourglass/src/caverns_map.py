"""The Drowned Caverns' map: assets/hourglass/caverns.tmj, laid out for the set piece.

It replaces the blank layout `tiles.py` writes for the caverns with one built for the
flood, small enough that the camera's 320 by 180 view holds the pool, its fungus and the
dam at once. The roof is low, so that the view always shows it; the caverns hang
stalactites from it and paint the back wall in code. Left to right: a garden of glowing
fungus under a wide crack in the roof, a basin with a still pool between two fungus ledges
and a waterfall falling into it through a crack, a bank under two more cracks up to a
shelf where a tall rock dam holds back a deep, narrow reservoir, steep steps out of the
reservoir, and a corridor to the exit.

The ground is a corner heightfield: every corner of the tile grid is ground below the
floor's corner row, above the ceiling's, or in a wall. Each tile's id is its corners'
Wang code (NW*8 + NE*4 + SW*2 + SE), as the tileset's `ground` Wang set paints them, so
the ground's surface lies 8 px above a floor corner row. Run from this folder:
python caverns_map.py
"""
import json, os, random

HERE = os.path.dirname(os.path.abspath(__file__))
MAP = os.path.join(HERE, "..", "caverns.tmj")
T = 16
W, H = 66, 13  # tiles: 1056 by 208 px

# Floor and ceiling corner rows by corner column: ground where row >= floor or row <= ceil.
# A ceiling of -1 is open to the top: a crack. Spans are (first column, last column, row).
FLOOR = [(0, 12, 10), (13, 15, 11), (16, 22, 12), (23, 25, 11), (26, 30, 10),
         (31, 42, 9), (43, 44, 8), (45, 46, 7), (47, 66, 6)]
# The roof; the caverns hang stalactites from it in code.
CEIL = [(0, 30, 3), (31, 44, 2), (45, 66, 1),
        # Cracks open to the top: a wide one over the garden, the waterfall's, two over the bank, one by the exit.
        (6, 7, -1), (19, 19, -1), (25, 25, -1), (28, 28, -1), (56, 56, -1)]
WALLS = (1, 65)  # corner columns at or outside these are ground

FUNGUS_TILES = {}  # the set piece places glowing fungus as props, which drown
OBJECTS = {
    "markers": [
        ("start", (40, 152)),
        ("pool", (232, 172, 144, 12)),  # the still water already in the basin (rect)
        ("flood", (556, 86, 132, 50)),  # the water behind the dam (rect): a deep tank
        ("waterfall", (304, 8)),  # where the waterfall leaves the roof's crack
        ("exit", (984, 56, 48, 32)),
    ],
    "props": [
        ("dam", (536, 136)),
        ("fungus", (62, 152)), ("fungus", (88, 152)), ("fungus", (120, 152)), ("fungus", (150, 152)), ("fungus", (172, 152)),
        ("fungus", (214, 168)), ("fungus", (230, 168)),
        ("fungus", (374, 168)), ("fungus", (390, 168)),
        ("fungus", (440, 152)), ("fungus", (470, 152)), ("fungus", (506, 136)),
        ("fungus", (700, 120)), ("fungus", (734, 104)),
        ("fungus", (842, 88)), ("fungus", (868, 88)), ("fungus", (930, 88)), ("fungus", (1000, 88)),
    ],
    "creatures": [("bat", (300, 84)), ("bat", (548, 72))],
}


def corner_rows(spans):
    rows = [None] * (W + 1)
    for a, b, r in spans:
        for i in range(a, b + 1):
            rows[i] = r
    return rows


def ground_corners():
    floor, ceil = corner_rows(FLOOR), corner_rows(CEIL)
    return lambda i, j: i <= WALLS[0] or i >= WALLS[1] or j >= floor[i] or j <= ceil[i]


def main():
    m = json.load(open(MAP))
    ground = ground_corners()
    rng = random.Random(95)
    back, wang, decor = [], [], []
    for r in range(H):
        for c in range(W):
            code = ground(c, r) * 8 + ground(c + 1, r) * 4 + ground(c, r + 1) * 2 + ground(c + 1, r + 1)
            wang.append(code + 1 if code else 0)
            back.append(17 + rng.choice([0, 0, 0, 0, 0, 1, 2, 3]))
            decor.append(0)
    floor = corner_rows(FLOOR)
    for c, tile in FUNGUS_TILES.items():
        r = floor[c] - 1  # the tile the surface runs through
        decor[r * W + c] = tile + 1
    m["width"], m["height"] = W, H
    next_id = 1
    for layer in m["layers"]:
        layer.pop("properties", None)
        if layer["type"] == "tilelayer":
            layer["width"], layer["height"] = W, H
            layer["data"] = {"back": back, "ground": wang, "decor": decor}[layer["name"]]
            # Depths: the terrain (water, the dam) goes between the back wall and the ground.
            layer["properties"] = [{"name": "layer", "type": "int", "value": {"back": 20, "ground": 24, "decor": 26}[layer["name"]]}]
        else:
            objects = []
            for name, place in OBJECTS.get(layer["name"], []):
                o = {"id": next_id, "name": name, "rotation": 0, "type": "", "visible": True, "x": place[0], "y": place[1]}
                if len(place) == 4:
                    o["width"], o["height"] = place[2], place[3]
                else:
                    o["width"], o["height"], o["point"] = 0, 0, True
                objects.append(o)
                next_id += 1
            layer["objects"] = objects
    m["nextobjectid"] = next_id
    with open(MAP, "w") as f:
        json.dump(m, f, indent=1)
        f.write("\n")


if __name__ == "__main__":
    main()
