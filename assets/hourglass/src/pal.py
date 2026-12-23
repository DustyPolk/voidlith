# Hourglass palette: 32 colours, ramps dark -> light. Order of ramps matters:
# a shared colour moves along the FIRST ramp that lists it.
RAMPS = [
    ("rock",      ["0a0a12", "151627", "2b2733", "443c45", "665248", "8a7a72"]),
    ("sand",      ["2b2733", "443c45", "665248", "a3804f", "d4b27a"]),
    ("water",     ["1c3a5a", "2a6080", "4a96b0", "8cd0dc"]),          # unique: colour-cycled
    ("lava",      ["7a1c12", "c8401a", "f08a24", "ffd166"]),          # unique: colour-cycled
    ("fungus",    ["151627", "1a3d3a", "2e8c74", "6fe0b0"]),
    ("foliage",   ["151627", "2a3324", "4a5530", "7a7a3c", "d4b27a"]),
    ("cloth",     ["0a0a12", "2b2733", "6a2a30", "a8443a", "c07858"]),
    ("skin",      ["6a2a30", "a8443a", "c07858", "ecb48c"]),
    ("night sky", ["0a0a12", "151627", "232540", "34385a", "50597a", "8a94ad"]),
    ("dawn sky",  ["34385a", "6e4a6a", "c07858", "ecb48c", "eef0e8"]),
]
COLOURS = []
for _, r in RAMPS:
    for c in r:
        if c not in COLOURS:
            COLOURS.append(c)
def rgb(h): return tuple(int(h[i:i+2], 16) for i in (0, 2, 4))
if __name__ == "__main__":
    print(len(COLOURS))
    import colorsys
    for name, r in RAMPS:
        L = [round(0.2126*rgb(c)[0]+0.7152*rgb(c)[1]+0.0722*rgb(c)[2]) for c in r]
        print(f"{name:10s}", " ".join(f"{c}:{l:3d}" for c, l in zip(r, L)))
