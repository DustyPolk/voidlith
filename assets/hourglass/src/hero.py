"""The hero, 16x24, facing right, feet on row 23: assets/hourglass/hero.aseprite.

The head, coat, legs and the hourglass at the hip are the approved style-sheet pixels
(rows below). Arms, the pick and the bomb are rigged: a line from the shoulder to the hand,
with an automatic outline where they stand out against empty space.
"""
from sprites import Canvas, Manifest, LEG, sheet_preview

W, H = 16, 24

HEAD = [  # rows 2-10
    "......KKKKK.....",
    ".....KhhhbbK....",
    "....KHhhhhhbK...",
    "....KHHHHHHHHKK.",
    "....KPPsssssK...",
    "....KPsSSSKSK...",
    "....KPPSSSSSSK..",
    ".....KsSSSSKK...",
    "......KssK......",
]
HEAD_HURT = HEAD[:5] + [
    "....KPsSSKKSK...",
    "....KPPSSSSSSK..",
    ".....KsSSSKKK...",
    "......KssK......",
]
TORSO_IDLE = [  # rows 11-15, the approved arm hanging in front
    ".....KrRRRLK....",
    "....KrrRRRLLK...",
    "....KrRRRRRLK...",
    ".....KrRRRsSK...",
    ".....KKKKKKKK...",
]
TORSO = [  # rows 11-15, no arm: the rig draws it
    ".....KrRRRRK....",
    "....KrrRRRRRK...",
    "....KrRRRRRRK...",
    ".....KrRRRRRK...",
    ".....KKKKKKKK...",
]
GLASS_HIP = [  # at (1, 14): the hourglass hanging at the back hip
    "KgggK",
    "KGWWK",
    ".KGK.",
    "KWGWK",
    "KgggK",
    "KKKKK",
]
LEGS = {  # rows 16-23
    "stand": [
        ".....KPPPPPPK...",
        ".....KPPpPPPK...",
        ".....KPPKKKDDK..",
        ".....KPPK.KDDK..",
        ".....KPPK.KDDK..",
        ".....KPPK.KDDK..",
        "....KBBBK.KBBBK.",
        "....KKKKK.KKKKK.",
    ],
    "stride_a": [
        ".....KPPPPPPK...",
        "....KPPPpPPDDK..",
        "...KPPPKKKDDDK..",
        "..KPPPK...KDDDK.",
        "..KPPK.....KDDK.",
        ".KBBK......KDDK.",
        ".KBBK.....KBBBK.",
        ".KKK......KKKKK.",
    ],
    "pass_a": [
        ".....KPPPPPPK...",
        ".....KPPpPDDDK..",
        ".....KPPKKDDDDK.",
        ".....KPPK.KKDDK.",
        ".....KPPK..KBBK.",
        ".....KPPK..KKK..",
        "....KBBBK.......",
        "....KKKKK.......",
    ],
    "stride_b": [
        ".....KPPPPPPK...",
        "....KDDPPpPPPK..",
        "...KDDDKKKPPPK..",
        "..KDDDK...KPPPK.",
        "..KDDK.....KPPK.",
        ".KBBK......KPPK.",
        ".KBBK.....KBBBK.",
        ".KKK......KKKKK.",
    ],
    "pass_b": [
        ".....KPPPPPPK...",
        ".....KDDpPPPPK..",
        ".....KDDKKPPPPK.",
        ".....KDDK.KKPPK.",
        ".....KDDK..KBBK.",
        ".....KDDK..KKK..",
        "....KBBBK.......",
        "....KKKKK.......",
    ],
    "tuck": [
        ".....KPPPPPPK...",
        "....KPPPpPDDDK..",
        "...KPPPKKKDDDK..",
        "...KBBK..KDDK...",
        "...KKK...KBBBK..",
        "..........KKKK..",
        "................",
        "................",
    ],
    "dangle": [
        ".....KPPPPPPK...",
        ".....KPPpPPPK...",
        "....KPPKKKDDK...",
        "....KPPK.KDDK...",
        "...KPPK...KDDK..",
        "...KBBK...KBBK..",
        "...KKKK...KKKK..",
        "................",
    ],
    "crouch": [
        ".....KPPPPPPK...",
        "....KPPPpPPDDK..",
        "...KPPKKKKDDDK..",
        "...KPPK..KDDK...",
        "...KPPK..KDDK...",
        "...KPPK..KDDK...",
        "..KBBBK.KBBBK...",
        "..KKKKK.KKKKK...",
    ],
}
HOLD_UPPER = [  # rows 10-16 of the approved hold_glass frame: both hands hold the glass up
    "......KssKKgggK.",
    ".....KrRRRKGWWK.",
    "....KrrRRLssGK..",
    "....KrRRRLsWGWK.",
    "....KrRRRRKGGGK.",
    "....KKKKKKKgggK.",
    "....KPPPPPKKKKK.",
]
HOLD_LEGS = [  # rows 17-23
    "....KPPpPPPK....",
    ".....KPPKKKDDK..",
    ".....KPPK.KDDK..",
    ".....KPPK.KDDK..",
    ".....KPPK.KDDK..",
    "....KBBBK.KBBBK.",
    "....KKKKK.KKKKK.",
]
SHOULDER = (10, 12)


def arm(hand, shoulder=SHOULDER):
    """A sleeve from the shoulder to the hand, with the hand at its end."""
    a = Canvas(W, H)
    pts = a.line(shoulder, hand, "L")
    a.put(*pts[-1], "S")
    return a


def pick(hand, head_at):
    """A pick held at `hand`: the handle runs to `head_at`, where the iron head crosses it."""
    p = Canvas(W, H)
    p.line(hand, head_at, "b")
    hx, hy = head_at
    dx, dy = hx - hand[0], hy - hand[1]
    # The head is perpendicular to the handle: two pixels each way, the far tip darker.
    px, py = (-dy, dx)
    n = max(abs(px), abs(py)) or 1
    px, py = round(px / n), round(py / n)
    p.put(hx, hy, "W")
    p.put(hx + px, hy + py, "W")
    p.put(hx + 2 * px, hy + 2 * py, "x")
    p.put(hx - px, hy - py, "W")
    p.put(hx - 2 * px, hy - 2 * py, "I")
    return p


def bomb(cx, cy, spark=True):
    b = Canvas(W, H)
    b.rows(["OO.", "OOO", ".O."], cx - 1, cy - 1)
    b.put(cx - 1, cy - 1, "o")
    b.put(cx + 1, cy - 2, "G")
    if spark:
        b.put(cx + 2, cy - 3, "x")
    return b


def hero(legs="stand", hand=None, back_hand=None, torso=None, head=HEAD, glass=True, dy=0, dx=0, tool=None, back_tool=None):
    c = Canvas(W, H)
    up = Canvas(W, H)  # everything above the legs moves with dy/dx
    if back_hand:
        up.overlay(arm(back_hand))
    if back_tool:
        up.overlay(back_tool)
    if glass:
        up.rows(GLASS_HIP, 1, 14)
    c.rows(LEGS[legs], 0, 16)
    body = Canvas(W, H).rows(torso or (TORSO_IDLE if hand is None else TORSO), 0, 11).rows(head, 0, 2)
    for k, v in body.px.items():
        up.px[k] = v
    if hand:
        up.overlay(arm(hand))
    if tool:
        up.overlay(tool)
    moved = up.shifted(dx, dy)
    for k, v in moved.px.items():
        c.px[k] = v
    return c


def held_glass(grains):
    """The hold_glass pose with sand grains at the given interior cells of the glass."""
    c = Canvas(W, H).rows(HEAD, 0, 2).rows(HOLD_UPPER, 0, 10).rows(HOLD_LEGS, 0, 17)
    for cell, on in grains.items():
        c.put(*cell, "G" if on else "W")
    return c


def sand_pixels(c):
    """The glass's sand, for the emissive layer while the glass is held: it glows when used."""
    return [p for p, col in c.px.items() if col == LEG["G"] and 10 <= p[0] <= 14 and 10 <= p[1] <= 15]


def build():
    m = Manifest("hero", W, H, layers=[("colour", True), ("emissive", False)])
    images = []

    def add(c, ms, event=None, glow=None):
        im = c.image()
        images.append(im)
        return m.frame(ms, {"colour": im, "emissive": c.mask(glow) if glow else None}, event)

    # idle: a slow breath, the head dips one pixel.
    a = add(hero(), 500)
    head_down = hero()
    head_down = Canvas(W, H)
    head_down.rows(LEGS["stand"], 0, 16).rows(GLASS_HIP, 1, 14).rows(TORSO_IDLE, 0, 11).rows(HEAD, 0, 3)
    b = add(head_down, 500)
    m.tag("idle", a, b)

    # run: stride, pass, stride, pass; the body rises on the passing frames, arms swing.
    f = [
        add(hero("stride_a", hand=(13, 13), back_hand=(3, 13)), 90, "step"),
        add(hero("pass_a", hand=(11, 14), dy=-1), 90),
        add(hero("stride_b", hand=(5, 14), back_hand=(13, 12)), 90, "step"),
        add(hero("pass_b", hand=(11, 14), dy=-1), 90),
    ]
    m.tag("run", f[0], f[-1])

    # jump: knees tucked, the front arm reaching up. One frame; the game holds it.
    j = add(hero("tuck", hand=(14, 12)), 100)
    m.tag("jump", j, j, rep=1)

    # fall: legs dangling, the arm flails between two heights.
    f1 = add(hero("dangle", hand=(14, 12), back_hand=(4, 9)), 120)
    f2 = add(hero("dangle", hand=(14, 13), back_hand=(4, 10)), 120)
    m.tag("fall", f1, f2)

    # dig: ready, wind up behind the head, swing over, the hit in front of the feet, recover.
    d = [
        add(hero(hand=(12, 13), tool=pick((12, 13), (13, 8))), 80),
        add(hero("crouch", back_hand=(6, 8), back_tool=pick((6, 8), (2, 3))), 110),
        add(hero(hand=(14, 10), tool=pick((14, 10), (14, 4))), 60),
        add(hero("crouch", hand=(14, 14), tool=pick((14, 14), (15, 19)), dy=1), 120, "hit"),
        add(hero(hand=(13, 13), tool=pick((13, 13), (15, 17))), 100),
    ]
    m.tag("dig", d[0], d[-1], rep=1)

    # throw: the bomb goes back, over the shoulder, and is let go in front.
    t = [
        add(hero(back_hand=(3, 12), back_tool=bomb(2, 11)), 110),
        add(hero(back_hand=(5, 5), back_tool=bomb(3, 2)), 70),
        add(hero("stride_a", hand=(14, 10)), 90, "release"),
        add(hero(hand=(13, 14)), 120),
    ]
    m.tag("throw", t[0], t[-1], rep=1)

    # hold_glass: both hands hold the hourglass up; a grain climbs the neck (time runs back).
    TOP, NECK, LOW = (12, 11), (12, 12), (12, 13)
    hg = []
    for grains in ({LOW: 1, NECK: 0, TOP: 0}, {LOW: 0, NECK: 1, TOP: 0}, {LOW: 0, NECK: 0, TOP: 1}, {LOW: 1, NECK: 1, TOP: 0}):
        c = held_glass(grains)
        hg.append(add(c, 110, glow=sand_pixels(c)))
    m.tag("hold_glass", hg[0], hg[-1])

    # hurt: knocked back, eyes squeezed shut, arm thrown up; then halfway back.
    h1 = add(hero("stride_b", hand=(14, 12), back_hand=(4, 8), head=HEAD_HURT, dx=-1), 140)
    h2 = add(hero(hand=(12, 10), head=HEAD_HURT), 140)
    m.tag("hurt", h1, h2, rep=1)

    path = m.write()
    print(path, sheet_preview("hero", images))
    return path


if __name__ == "__main__":
    build()
