import json
import numpy as np
from PIL import Image
from pal import RAMPS, COLOURS, rgb

RAMP = dict(RAMPS)

def oklab(a):
    a = np.asarray(a, dtype=np.float64) / 255.0
    a = np.where(a <= 0.04045, a / 12.92, ((a + 0.055) / 1.055) ** 2.4)
    M1 = np.array([[0.4122214708, 0.5363325363, 0.0514459929],
                   [0.2119034982, 0.6806995451, 0.1073969566],
                   [0.0883024619, 0.2817188376, 0.6299787005]])
    lms = np.cbrt(a @ M1.T)
    M2 = np.array([[0.2104542553, 0.7936177850, -0.0040720468],
                   [1.9779984951, -2.4285922050, 0.4505937099],
                   [0.0259066177, 0.7827717662, -0.8086757660]])
    return lms @ M2.T

def subset(*ramps):
    out = []
    for r in ramps:
        for c in RAMP[r]:
            if c not in out: out.append(c)
    return out

def quantize(img, allowed, alpha_cut=128, lweight=1.0):
    """Snap every opaque pixel to the nearest allowed colour (OKLab). Alpha becomes 0/255."""
    a = np.array(img.convert("RGBA"))
    pal = np.array([rgb(c) for c in allowed])
    P = oklab(pal); P[:, 0] *= lweight
    px = a[..., :3].reshape(-1, 3)
    L = oklab(px); L[:, 0] *= lweight
    d = ((L[:, None, :] - P[None, :, :]) ** 2).sum(-1)
    idx = d.argmin(1)
    a[..., :3] = pal[idx].reshape(a.shape[:2] + (3,))
    a[..., 3] = np.where(a[..., 3] >= alpha_cut, 255, 0)
    a[a[..., 3] == 0] = 0
    return Image.fromarray(a.astype(np.uint8), "RGBA")

def shift(img, steps, ramps=None):
    """Move every pixel `steps` along its first ramp (negative = darker)."""
    order = [r for r, _ in RAMPS] if ramps is None else ramps
    first = {}
    for r in order:
        for c in RAMP[r]: first.setdefault(c, RAMP[r])
    a = np.array(img.convert("RGBA")); out = a.copy()
    for c, ramp in first.items():
        R, G, B = rgb(c)
        m = (a[..., 0] == R) & (a[..., 1] == G) & (a[..., 2] == B) & (a[..., 3] > 0)
        i = max(0, min(len(ramp) - 1, ramp.index(c) + steps))
        out[m, :3] = rgb(ramp[i])
    return Image.fromarray(out, "RGBA")

def off_palette(img):
    a = np.array(img.convert("RGBA"))
    ok = {rgb(c) for c in COLOURS}
    bad = set()
    for p in a.reshape(-1, 4):
        if p[3] and tuple(p[:3]) not in ok: bad.add(tuple(p[:3]))
    return bad

class Tiles:
    def __init__(self, sheet_png, meta_json):
        self.sheet = Image.open(sheet_png).convert("RGBA")
        meta = json.load(open(meta_json))
        self.by = {}
        for t in meta["tileset_data"]["tiles"]:
            c = t["corners"]; b = t["bounding_box"]
            key = tuple(int(c[k] == "lower") for k in ("NW", "NE", "SW", "SE"))
            self.by[key] = self.sheet.crop((b["x"], b["y"], b["x"] + 16, b["y"] + 16))
    def build(self, corners):
        """corners: list of strings, '#' = solid corner. (W+1)x(H+1) corners -> WxH tiles."""
        H = len(corners) - 1; W = len(corners[0]) - 1
        out = Image.new("RGBA", (W * 16, H * 16), (0, 0, 0, 0))
        s = lambda x, y: int(corners[y][x] == "#")
        for y in range(H):
            for x in range(W):
                k = (s(x, y), s(x + 1, y), s(x, y + 1), s(x + 1, y + 1))
                if any(k): out.alpha_composite(self.by[k], (x * 16, y * 16))
        return out

def x4(path):
    im = Image.open(path)
    im.resize((im.width * 4, im.height * 4), Image.NEAREST).save(path.replace(".png", "_x4.png"))

def quantize_zones(img, zones, default, lweight=1.0):
    """zones: list of (predicate(L, a, b) -> bool mask, allowed). First match wins."""
    src = img.convert("RGBA"); a = np.array(src)
    lab = oklab(a[..., :3].reshape(-1, 3)).reshape(a.shape[:2] + (3,))
    out = np.array(quantize(src, default, lweight=lweight))
    taken = np.zeros(a.shape[:2], bool)
    for pred, allowed in zones:
        m = pred(lab[..., 0], lab[..., 1], lab[..., 2]) & ~taken
        q = np.array(quantize(src, allowed, lweight=lweight))
        out[m] = q[m]; taken |= m
    return Image.fromarray(out, "RGBA")

def yellowish(L, a, b): return (np.hypot(a, b) > 0.05) & (b > 0.03)
