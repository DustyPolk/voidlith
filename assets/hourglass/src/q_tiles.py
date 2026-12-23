"""Quantizes the raw PixelLab Wang tilesets (raw/ts_<piece>.png) to the palette, each
material to its own ramps, keeping their transparency: raw/q_<piece>.png. From the style sheet."""
from kit import *
def without(lst, *drop): return [c for c in lst if c not in drop]
SUB = {"clifftop": (without(subset("night sky", "rock", "foliage"), "665248", "8a7a72"), 1.0),
       "shaft": (subset("rock", "sand"), 0.45),
       "caverns": (subset("night sky", "rock", "fungus"), 1.0),
       "forge": (subset("rock", "night sky"), 1.0)}
for n, (allowed, lw) in SUB.items():
    src = Image.open(f"raw/ts_{n}.png")
    if n == "clifftop":
        q = quantize_zones(src, [(yellowish, subset("foliage"))], without(subset("night sky", "rock"), "665248", "8a7a72"))
    else:
        q = quantize(src, allowed, lweight=lw)
    q.save(f"raw/q_{n}.png"); assert not off_palette(q)
