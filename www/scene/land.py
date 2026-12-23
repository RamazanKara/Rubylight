"""Everything outside the house: its hill, the hills behind it, the valley, a friend's cabin and the train.

Hills are upright sheets of card, one behind the other like the scenery of a paper theatre. They make one PERIOD
that the page draws several times side by side.
"""

import math
import random

import bpy  # first: it brings bmesh
import bmesh

from paper import RNG, box, edge, from_bmesh, group, joined, limb, poly, sheet, slab, wall, white
from people import cat, person
from place import CABIN, PERIOD, TRAIN, at
from things import boards, books, laptop, mug, phone, plant

CAR = 7.2  # length of the car
WIDE = 1.45  # from its open side to its windows


def pine(x, y, z, tall, tiers=5):
    """A tree of folded skirts; each one is a cone with every other corner pulled in."""
    limb("trunk", (x, y, z - 0.1), (x, y, z + tall * 0.24), 0.045 * tall, 0.035 * tall, white(), 5)
    for i in range(tiers):
        k = i / tiers
        base = z + tall * (0.13 + k * 0.68)
        wide = tall * 0.27 * (1 - k * 0.78)
        high = tall * (0.34 - 0.13 * k)
        bm = bmesh.new()
        tip = bm.verts.new((x, y, base + high))
        n, turn = 9, RNG.uniform(0, 1)
        ring = []
        for j in range(n * 2):
            a = math.tau * j / (n * 2) + turn
            r = wide * (1.0 if j % 2 else 0.72) * RNG.uniform(0.94, 1.06)
            ring.append(bm.verts.new((x + math.cos(a) * r, y + math.sin(a) * r, base + (0.0 if j % 2 else high * 0.10))))
        for j in range(n * 2):
            bm.faces.new((ring[j], ring[(j + 1) % (n * 2)], tip))
        from_bmesh("pine", bm, white())


def outline(level, rough, seed):
    """The height of a row of hills, the same again after one PERIOD."""
    r = random.Random(seed)
    waves = [(k, r.uniform(0, math.tau), share) for k, share in ((1, 0.2), (2, 0.34), (3, 0.24), (5, 0.14), (8, 0.08))]
    return lambda x: level + rough * sum(share * math.sin(math.tau * k * x / PERIOD + phase) for k, phase, share in waves)


def ridge(name, y, thick, height, steps=48, deep=6.0):
    """A row of hills as a band of card that follows its own outline; below it nobody can see."""
    bm = bmesh.new()
    xs = [-PERIOD / 2 + PERIOD * i / steps for i in range(steps + 1)]
    rows = [[bm.verts.new((x, y + dy, height(x) - dz)) for x in xs] for dy, dz in ((0, deep), (0, 0), (thick, 0), (thick, deep))]
    for i in range(steps):
        for low, high in zip(rows, rows[1:]):
            bm.faces.new((low[i], low[i + 1], high[i + 1], high[i]))
    from_bmesh(name, bm, white())


def mound(name, x0, y0, rx, ry, tops, seed=0):
    """Stacked card with a wavy edge; every sheet reaches a little further than the one above it, and that one's edge down into it."""
    with group() as made:
        for i, (z1, z0) in enumerate(zip(tops, (*tops[1:], tops[-1] - 0.3))):
            pts = []
            for k in range(120):  # so fine that no edge stands out as a strip of light of its own
                a = math.tau * k / 120
                wob = 1 + 0.045 * math.sin(3 * a + seed) + 0.03 * math.sin(7 * a + seed)
                pts.append((x0 + math.cos(a) * (rx + i * 0.55) * wob, y0 + math.sin(a) * (ry + i * 0.4) * wob))
            slab(name, pts, z0 - 0.06, z1, white())
    joined(made.objects)


def grass(x, y, z, r):
    for j in range(3):
        w, h, t = 0.035, r.uniform(0.09, 0.2), r.uniform(-0.08, 0.08)
        bx = x + j * 0.05 - 0.05
        poly("grass", [(bx - w, y, z - 0.02), (bx + w, y, z - 0.02), (bx + t, y + 0.02, z + h)], [(0, 1, 2)], white())


def lawn():
    """The hill the house stands on."""
    at("outside", "home")
    mound("lawn", 0.0, 2.2, 7.6, 5.4, (-0.14, -0.36, -0.58, -0.82))
    r = random.Random(4)
    for _ in range(44):
        a, k = r.uniform(0, math.tau), r.uniform(0.4, 0.95)
        x, y = math.cos(a) * 7.6 * k, 2.2 + math.sin(a) * 5.4 * k
        if not (-2.9 < x < 2.9 and -0.5 < y < 4.2) and not (0 < x < 1.2 and y < 0):  # neither in the house nor on the stones
            grass(x, y, -0.14, r)
    for x, y, tall in ((-5.6, 3.4, 3.6), (-4.3, 5.2, 4.6), (-6.7, 1.6, 2.6), (4.2, 4.9, 4.2), (5.4, 3.0, 5.0), (6.7, 1.9, 3.3), (4.6, 1.4, 2.1), (-3.6, 1.2, 1.5)):
        pine(x, y, -0.16, tall)
    for i in range(5):
        slab("stone", [(0.6 + 0.2 * math.sin(i * 1.7) + math.cos(a) * 0.3, -0.62 - i * 0.62 + math.sin(a) * 0.22) for a in [math.tau * k / 8 for k in range(8)]], -0.15, -0.11, white())
    limb("post", (3.05, -0.55, -0.15), (3.05, -0.55, 0.78), 0.028, 0.024, white(), 5)
    box("letter box", (2.88, -0.75, 0.76), (3.22, -0.4, 1.0), white(), 0.02)
    poly("flag", [(3.23, -0.6, 0.94), (3.23, -0.6, 1.16), (3.23, -0.46, 1.1)], [(0, 1, 2)], white())


# y, height, how uneven, seed, trees and how tall they are; the first row of the valley stays above the meadow behind it
BEHIND = ((11.0, 0.7, 0.9, 5, 16, (1.4, 2.8)), (18.5, 1.9, 1.3, 12, 16, (1.5, 2.6)), (29.0, 3.2, 1.7, 18, 12, (1.6, 2.6)), (43.0, 4.6, 2.2, 23, 0, None), (63.0, 6.6, 3.2, 34, 0, None))
VALLEY = ((-10.0, -0.58, 0.32, 41, 6, (1.0, 2.0)), (-22.0, -0.35, 0.5, 47, 9, (1.3, 2.4)), (-36.0, 0.1, 0.7, 53, 10, (1.4, 2.6)), (-50.0, 0.5, 0.7, 59, 8, (1.2, 2.2)),
          (-74.0, 1.0, 0.6, 61, 10, (1.4, 2.8)), (-88.0, 1.0, 0.7, 67, 9, (1.5, 2.8)), (-101.0, 1.6, 0.8, 71, 7, (1.4, 2.6)), (-111.0, 2.1, 0.7, 73, 4, (1.2, 2.2)))


def free(x, y):
    """Whether a tree may stand here: not between the house and somebody who looks home."""
    for ex, ey in ((CABIN[0] - 0.95, CABIN[1] - 1), (TRAIN[0] - 0.6, TRAIN[1] - 1)):
        if ey < y:
            line = ex * y / ey  # the way from the eye to the house
            if abs(x - line) < 4.5 + 2.0 * abs(y / ey):
                return False
    return abs(x - CABIN[0]) > 9 or abs(y - CABIN[1]) > 12


def meadow():
    """The flat ground around the house's hill, up to the first hills on both sides."""
    n, y0, y1 = 16, -9.9, 11.0
    xs = [-PERIOD / 2 + PERIOD * i / n for i in range(n + 1)]
    ys = [y0 + (y1 - y0) * j / 5 for j in range(6)]
    verts = [(x, y, -0.98 + 0.05 * math.sin(i % n * 2.4 + j * 1.9)) for j, y in enumerate(ys) for i, x in enumerate(xs)]
    poly("meadow", verts, [(j * (n + 1) + i, j * (n + 1) + i + 1, (j + 1) * (n + 1) + i + 1, (j + 1) * (n + 1) + i) for j in range(5) for i in range(n)], white())


def hills():
    at("outside", "land")
    meadow()
    r = random.Random(8)
    for i, (y, level, rough, seed, trees, tall) in enumerate(BEHIND + VALLEY):
        top = outline(level, rough, seed)
        ridge(f"hills {i}", y, 0.35 + 0.012 * abs(y), top)
        for _ in range(trees):
            x = r.uniform(-PERIOD / 2, PERIOD / 2)
            if y > 0 or free(x, y):
                pine(x, y - 0.35, top(x) - 0.3, r.uniform(*tall), tiers=4 if y < 15 else 3)


def cabin():
    """A friend's hut across the valley: an A-frame, open towards the viewer, with a window that looks at the house."""
    x, y, z = CABIN
    at("outside", "cabin")
    mound("cabin hill", x, y + 1.2, 5.0, 3.0, (z - 0.16, z - 0.38, z - 0.62, z - 0.9, z - 1.3), 2)
    r = random.Random(3)
    for _ in range(16):
        a, k = r.uniform(0, math.tau), r.uniform(0.62, 0.95)
        grass(x + math.cos(a) * 4.6 * k, y + 1.2 + math.sin(a) * 3.0 * k, z - 0.16, r)
    for dx, dy, tall in ((-3.9, 1.6, 2.9), (4.0, 2.2, 3.5), (4.7, 0.4, 2.2)):
        pine(x + dx, y + dy, z - 0.18, tall)
    at("cabin")
    wide, high, deep = 2.4, 3.75, 2.7
    back = y + deep
    top = lambda dx: z + high * (1 - abs(dx) / wide) - 0.05
    for side in (-1, 1):
        nx = high / math.hypot(wide, high)
        out = [(x + side * (wide + 0.18), z - 0.12), (x, z + high), (x, z + high + 0.2), (x + side * (wide + 0.18 + 0.17 * nx), z - 0.12)]
        sheet("cabin roof", out, y - 0.12, back + 0.2, white(), core=edge())
        poly("cabin lining", [(x + side * wide, y, z), (x, y, z + high - 0.06), (x, back, z + high - 0.06), (x + side * wide, back, z)], [(0, 1, 2, 3)], white())
        for by in (0.5, 1.5):
            sheet("cabin rafter", [(x + side * wide, z), (x, z + high - 0.04), (x, z + high - 0.18), (x + side * (wide - 0.1), z)], y + by, y + by + 0.07, white())
    box("cabin floor", (x - wide - 0.1, y - 0.1, z - 0.14), (x + wide + 0.1, back + 0.1, z), white(), core=edge())
    boards(x - wide, x + wide, y, back, z, 12)
    # the gable is all window above the desk
    sill = 0.66
    low = wide * (1 - sill / high)
    sheet("cabin gable", [(x - wide, z), (x + wide, z), (x + low, z + sill), (x - low, z + sill)], back, back + 0.08, white())
    bar = 0.032
    for side in (-1, 1):
        sheet("gable frame", [(x + side * low, z + sill), (x, top(0)), (x, top(0) - 0.13), (x + side * (low - 0.085), z + sill)], back - 0.02, back + 0.08, white())
    box("gable frame", (x - low, back - 0.03, z + sill), (x + low, back + 0.08, z + sill + 0.06), white())
    box("gable bar", (x - bar, back - 0.004, z + sill + 0.06), (x + bar, back + 0.054, top(0) - 0.1), white())
    middle = 2.08
    span = wide * (1 - middle / high) - 0.03
    box("gable bar", (x - span, back, z + middle - bar), (x + span, back + 0.05, z + middle + bar), white())
    # desk, laptop, friend
    box("cabin desk", (x - 0.95, y + 1.78, z + 0.7), (x + 0.95, y + 2.48, z + 0.74), white(), 0.008)
    for sx in (-0.88, 0.88):
        for sy in (1.84, 2.42):
            limb("desk leg", (x + sx, y + sy, z + 0.01), (x + sx * 0.96, y + sy, z + 0.7), 0.022, 0.03, white(), 5)
    laptop(x, y + 2.08, z + 0.74, "cabin")
    mug(x - 0.42, y + 1.96, z + 0.74)
    box("letter", (x + 0.4, y + 1.92, z + 0.741), (x + 0.62, y + 2.2, z + 0.747), white(), 0, turn=0.24)
    limb("stool seat", (x, y + 1.08, z + 0.42), (x, y + 1.08, z + 0.465), 0.2, 0.21, white(), 10)
    for a in (0.8, 2.35, 3.93, 5.5):
        limb("stool leg", (x + math.cos(a) * 0.2, y + 1.08 + math.sin(a) * 0.2, z + 0.01), (x + math.cos(a) * 0.12, y + 1.08 + math.sin(a) * 0.12, z + 0.42), 0.014, 0.02, white(), 5)
    person(x, y + 1.1, z + 0.46, lean=0.02, reach=0.62, hands=0.33, apart=0.09, style="curls", wear="shirt", types=True)
    plant(x - 1.6, y + 2.2, z + 0.01, 0.8, 8)
    box("cabin chest", (x + 1.3, y + 1.5, z + 0.01), (x + 1.8, y + 2.3, z + 0.42), white(), 0.02)
    books(x + 1.35, x + 1.72, y + 2.2, z + 0.42, 0.2, 0.13)


def train():
    """One car, cut open on the viewer's side. She sits at the window and plays on her phone; the cat looks out."""
    at("train", "train")
    x, y, z = TRAIN
    half, high, back = CAR / 2, 2.2, y + WIDE
    cut = edge()
    sill, head = 0.8, 1.84
    pane = 1.62
    windows = [(x - 1.1 + k * (pane + 0.18), z + sill, x - 1.1 + k * (pane + 0.18) + pane, z + head) for k in (-1, 0, 1, 2)]
    windows = [(max(a, x - half + 0.12), b, min(c, x + half - 0.12), d) for a, b, c, d in windows]
    box("car floor", (x - half, y - 0.02, z - 0.16), (x + half, back, z), white(), core=cut)
    with group() as made:
        wall("car side", (back + 0.05, back + 0.07), (x - half, x + half), (z - 0.16, z + high), windows, white())
        wall("car lining", (back, back + 0.012), (x - half + 0.06, x + half - 0.06), (z, z + high), windows, white())
        for a, b, c, d in windows:  # the frames reach over the edge of their openings, and their posts into the rails
            a, b, c, d = a - 0.01, b - 0.01, c + 0.01, d + 0.01
            for low in (b, d - 0.045):
                box("car window", (a, back - 0.03, low), (c, back + 0.09, low + 0.045), white(), 0.006)
            for left in (a + 0.001, c - 0.046):
                box("car window", (left, back - 0.029, b + 0.02), (left + 0.045, back + 0.089, d - 0.02), white(), 0.006)
    joined(made.objects)
    for side in (-1, 1):
        box("car end", (x + side * half - 0.05, y - 0.02, z - 0.16), (x + side * half + 0.05, back + 0.07, z + high), white(), core=cut)
    n = 8
    for k in range(n):  # the ceiling, folded round
        a0, a1 = math.pi * k / n, math.pi * (k + 1) / n
        mid, r = y + WIDE / 2 + 0.03, WIDE / 2 + 0.06
        poly("car roof", [(x - half, mid + math.cos(a0) * r, z + high + math.sin(a0) * 0.26), (x + half, mid + math.cos(a0) * r, z + high + math.sin(a0) * 0.26),
                          (x + half, mid + math.cos(a1) * r, z + high + math.sin(a1) * 0.26), (x - half, mid + math.cos(a1) * r, z + high + math.sin(a1) * 0.26)], [(0, 1, 2, 3)], white())
    box("car front edge", (x - half, y - 0.06, z + high - 0.02), (x + half, y - 0.02, z + high + 0.06), white(), core=cut)
    # a counter along the windows
    box("counter", (x - half + 0.06, back - 0.4, z + 0.72), (x + half - 0.06, back - 0.002, z + 0.755), white(), 0.008)
    for k in range(-2, 3):
        limb("counter leg", (x + 0.9 + k * 1.8, back - 0.34, z), (x + 0.9 + k * 1.8, back - 0.1, z + 0.72), 0.022, 0.026, white(), 5)
    for k in (-2, -1, 0, 1, 2):
        cx = x + k * 1.16
        cone_seat(cx, y + 0.42, z)
    person(x, y + 0.42, z + 0.5, lean=0.03, reach=0.5, hands=0.59, apart=0.092, thumbs=(0.046, 0.504, 0.612), style="bun", knees=0.4, feet=-0.3, aim=(x, y + 1.7, z + 1.5))
    phone(x, y + 0.925, z + 1.11, "train", tilt=0.24)
    # the cat travels along
    cat(x - 0.36, back - 0.22, z + 0.757, 0.1, 0.95, look=-0.3)
    mug(x - 0.02, back - 0.24, z + 0.755)
    # racks with luggage
    for by in (back - 0.3, back - 0.05):
        limb("rack", (x - half + 0.06, by, z + 1.98), (x + half - 0.06, by, z + 1.98), 0.012, 0.012, white(), 5)
    for cx, w, tall in ((-2.5, 0.62, 0.24), (-1.35, 0.44, 0.2), (-0.62, 0.36, 0.16), (1.5, 0.66, 0.24), (2.6, 0.42, 0.2)):
        box("suitcase", (x + cx - w / 2, back - 0.32, z + 1.995), (x + cx + w / 2, back - 0.03, z + 1.995 + tall), white(), 0.025)
    for k in range(-3, 4):  # straps to hold on to
        sx = x + 0.4 + k * 0.95
        limb("strap", (sx, y + 0.12, z + 1.8), (sx, y + 0.12, z + high + 0.1), 0.012, 0.012, white(), 4)
        ring = [(sx + math.cos(a) * 0.062, y + 0.12, z + 1.74 + math.sin(a) * 0.062) for a in [math.tau * i / 8 for i in range(8)]]
        for p, q in zip(ring, ring[1:] + ring[:1]):
            limb("strap ring", p, q, 0.011, 0.011, white(), 4)


def cone_seat(x, y, z):
    """A round seat on one leg."""
    limb("seat leg", (x, y, z), (x, y, z + 0.42), 0.05, 0.034, white(), 7)
    limb("seat foot", (x, y, z), (x, y, z + 0.02), 0.17, 0.16, white(), 10)
    limb("seat", (x, y, z + 0.42), (x, y, z + 0.5), 0.2, 0.21, white(), 10)


def build():
    lawn()
    hills()
    cabin()
    train()
