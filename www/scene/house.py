"""The paper house, floor by floor. It is cut open at y = 0; the rooms reach back to y = DEEP."""

import math

from paper import RNG, ball, box, cone, dark, edge, group, joined, limb, pleated, poly, sheet, slab, wall, white
from people import cat, person, sleeping_cat
from place import DEEP, EAVE, FLOOR, HALF, RIDGE, SKIN, SLAB, TOP, at
from things import blanket, boards, books, curtain, frame, gamepad, handheld, joint, laptop, mug, pc, plant, screen, stool, window

FOLD = 0.07  # how deep the back walls are folded


def folded(x0, x1, z0, top, hole, folds=8):
    """A back wall of folded paper around a window: its panels lean to one side and the other in turn. `top` is a height or a function of x."""
    high = top if callable(top) else lambda _: top
    step = (x1 - x0) / folds

    def back(x):
        k = (x - x0) / step
        return DEEP - FOLD * (1 - abs(k % 2 - 1))

    hx0, hz0, hx1, hz1 = hole
    cuts = sorted({round(c, 5) for c in (*(x0 + step * i for i in range(folds + 1)), hx0, hx1)})
    for a, b in zip(cuts, cuts[1:]):
        inside = hx0 < (a + b) / 2 < hx1
        for low, up in ((lambda _: z0, lambda _: hz0), (lambda _: hz1, high)) if inside else ((lambda _: z0, high),):
            poly("wall panel", [(a, back(a), low(a)), (b, back(b), low(b)), (b, back(b), up(b)), (a, back(a), up(a))], [(0, 1, 2, 3)], white())
    for p, q in (((hx0, hz0), (hx1, hz0)), ((hx0, hz1), (hx1, hz1)), ((hx0, hz0), (hx0, hz1)), ((hx1, hz0), (hx1, hz1))):
        poly("reveal", [(p[0], DEEP - FOLD, p[1]), (q[0], DEEP - FOLD, q[1]), (q[0], DEEP + SKIN, q[1]), (p[0], DEEP + SKIN, p[1])], [(0, 1, 2, 3)], white())
    window((hx0 + hx1) / 2, (hz0 + hz1) / 2, hx1 - hx0, hz1 - hz0, DEEP - FOLD - 0.02)


def room(name, hole):
    """Floor, walls and ceiling of one floor."""
    at(name, "home")
    z, top = FLOOR[name], TOP[name]
    cut = edge()
    box("floor", (-HALF - SKIN, 0, z - SLAB), (HALF + SKIN, DEEP + SKIN, z), white(), core=cut)
    for side in (-1, 1):
        a, b = sorted((side * HALF, side * (HALF + SKIN)))
        box("side wall", (a, 0, z), (b, DEEP + SKIN, top), white(), core=cut)
    wall("outer wall", (DEEP + SKIN - 0.02, DEEP + SKIN), (-HALF, HALF), (z, top), [hole], white())
    folded(-HALF, HALF, z, top, hole)
    box("ceiling", (-HALF, 0.0, top - 0.004), (HALF, DEEP, top - 0.001), white())


def low_lamp(x, y, z, shade, tall):
    """A lamp that is off: tonight only the game makes light."""
    cone("lamp foot", (x, y, z), 0.15, 0.13, 0.025, white(), 10)
    limb("lamp pole", (x, y, z + 0.02), (x, y, z + tall), 0.013, 0.012, white(), 5)
    pleated("lamp shade", (x, y, z + tall - 0.06), shade, shade * 0.62, shade * 1.3, white())


def legs(x0, x1, y0, y1, z, high, slant=0.05, thick=0.026):
    for sx, x in ((1, x0), (-1, x1)):
        for sy, y in ((1, y0), (-1, y1)):
            limb("leg", (x + sx * 0.02, y + sy * 0.02, z), (x + sx * slant, y + sy * slant, z + high), thick * 0.72, thick, white(), 5)


def living():
    z = FLOOR["living"]
    room("living", (-2.12, z + 0.86, -1.42, z + 2.02))
    boards(-HALF, HALF, 0, DEEP - 0.01, z, 13)
    tx, wide = 0.12, 2.3  # everything is lined up with the TV
    tall = wide * 9 / 16
    box("tv", (tx - wide / 2 - 0.03, 3.2, z + 0.76), (tx + wide / 2 + 0.03, 3.27, z + 0.82 + tall), dark(), 0.012)
    screen("tv", (tx, 3.192, z + 0.79 + tall / 2), wide, tall)
    for sx in (-0.72, 0.72):
        box("tv foot", (tx + sx - 0.05, 3.08, z + 0.42), (tx + sx + 0.05, 3.25, z + 0.78), dark(), 0.01)
    with group() as made:
        box("tv board", (tx - 1.3, 2.78, z + 0.08), (tx + 1.3, 3.26, z + 0.42), white(), 0.012)
        for i in range(4):
            box("door", (tx - 1.26 + i * 0.633, 2.76, z + 0.11), (tx - 1.26 + i * 0.633 + 0.612, 2.79, z + 0.39), white(), 0.01)
            limb("knob", (tx - 0.95 + i * 0.633, 2.735, z + 0.31), (tx - 0.95 + i * 0.633, 2.76, z + 0.31), 0.014, 0.01, white(), 6)
    joined(made.objects)
    legs(tx - 1.24, tx + 1.24, 2.84, 3.2, z + 0.012, 0.07, 0.03)
    # rug: three rings of paper
    for i, r in enumerate((1.0, 0.84, 0.7)):
        slab("rug", [(tx + math.cos(a) * 1.75 * r, 1.75 + math.sin(a) * 0.98 * r) for a in [math.tau * k / 22 for k in range(22)]], z + 0.012 + i * 0.007, z + 0.019 + i * 0.007, white())
    # sofa, seen from behind
    box("sofa base", (tx - 1.12, 0.62, z + 0.12), (tx + 1.12, 1.42, z + 0.36), white(), 0.03)
    for a, b in ((-0.97, -0.01), (0.01, 0.97)):
        box("sofa seat", (tx + a, 0.78, z + 0.34), (tx + b, 1.46, z + 0.5), white(), 0.05)
        box("sofa back", (tx + a - (0.1 if a < 0 else 0), 0.5, z + 0.3), (tx + b + (0.1 if a > 0 else 0), 0.76, z + 0.84), white(), 0.06, tilt=0.12)
    for side in (-1, 1):
        box("sofa arm", (tx + side * 1.13 - 0.13, 0.55, z + 0.12), (tx + side * 1.13 + 0.13, 1.44, z + 0.62), white(), 0.05)
        for sy in (0.66, 1.34):
            limb("sofa foot", (tx + side * 1.05, sy, z + 0.012), (tx + side * 1.05, sy, z + 0.13), 0.022, 0.03, white(), 5)
    # low table
    slab("table top", [(tx + math.cos(a) * 0.5, 2.05 + math.sin(a) * 0.3) for a in [math.tau * i / 10 for i in range(10)]], z + 0.34, z + 0.37, white())
    for a in (0.7, 2.4, 3.9, 5.5):
        limb("table leg", (tx + math.cos(a) * 0.38, 2.05 + math.sin(a) * 0.2, z + 0.034), (tx + math.cos(a) * 0.32, 2.05 + math.sin(a) * 0.17, z + 0.35), 0.016, 0.022, white(), 5)
    cone("bowl", (tx + 0.12, 2.03, z + 0.37), 0.06, 0.13, 0.08, white(), 9)
    for _ in range(10):
        ball("popcorn", (tx + 0.12 + RNG.uniform(-0.08, 0.08), 2.03 + RNG.uniform(-0.08, 0.08), z + 0.46 + RNG.uniform(0, 0.03)), 0.026, white(), 1, jitter=0.2)
    mug(tx - 0.24, 2.1, z + 0.37)
    # window side: curtains, a lamp that is off, a plant
    for x, w in ((-2.33, 0.36), (-1.46, 0.3)):
        curtain(x, z + 0.1, z + 2.36, DEEP - FOLD - 0.06, w, 4)
    limb("curtain rail", (-2.34, DEEP - FOLD - 0.09, z + 2.37), (-1.12, DEEP - FOLD - 0.09, z + 2.37), 0.014, 0.014, white(), 5)
    low_lamp(-1.82, 2.0, z + 0.012, 0.25, 1.42)
    plant(-2.05, 2.9, z + 0.012, 0.95, 9)
    # shelf on the right of the TV
    x0, x1 = 1.62, 2.33
    for x in (x0, x1 - 0.035):
        box("shelf side", (x, 2.98, z + 0.012), (x + 0.035, 3.3, z + 2.28), white())
    for h in (0.08, 0.5, 0.94, 1.38, 1.82, 2.25):
        box("shelf", (x0, 2.98, z + h), (x1, 3.3, z + h + 0.03), white())
    books(x0 + 0.05, x0 + 0.42, 3.26, z + 0.53, 0.32)
    books(x0 + 0.24, x1 - 0.05, 3.26, z + 0.97, 0.32)
    books(x0 + 0.05, x1 - 0.3, 3.26, z + 1.41, 0.32)
    books(x0 + 0.3, x1 - 0.05, 3.26, z + 1.85, 0.3)
    plant(x0 + 0.56, 3.14, z + 0.53, 0.46, 7)
    ball("globe", (x0 + 0.17, 3.14, z + 1.97), 0.11, white(), 2)
    box("box", (x0 + 0.08, 3.04, z + 0.11), (x0 + 0.6, 3.26, z + 0.38), white(), 0.01)
    # she plays, the cat watches
    at("living", "in living")
    person(tx + 0.52, 0.98, z + 0.5, style="bun")
    gamepad((tx + 0.52, 1.36, z + 0.815))
    cat(tx - 0.4, 0.66, z + 0.83, -0.16, 1.05, look=0.25)
    at("living", "in the morning")  # she has gone, the cat stayed where it was
    sleeping_cat(tx - 0.4, 0.66, z + 0.85, 2.4)


def bed():
    z = FLOOR["bed"]
    room("bed", (-1.72, z + 0.86, -0.72, z + 2.04))
    boards(-HALF, HALF, 0, DEEP - 0.01, z, 12)
    bx = 0.42
    box("bed base", (bx - 0.78, 0.5, z + 0.12), (bx + 0.78, 2.78, z + 0.34), white(), 0.02)
    legs(bx - 0.74, bx + 0.74, 0.55, 2.72, z + 0.012, 0.12, 0.02, 0.035)
    sheet("bed head", [(bx - 0.84, z + 0.05), (bx + 0.84, z + 0.05), (bx + 0.84, z + 0.74), (bx + 0.5, z + 0.92), (bx - 0.5, z + 0.92), (bx - 0.84, z + 0.74)], 0.42, 0.5, white(), core=edge())
    box("mattress", (bx - 0.74, 0.52, z + 0.34), (bx + 0.74, 2.74, z + 0.52), white(), 0.04)
    for side in (-1, 1):
        box("pillow", (bx + side * 0.36 - 0.33, 0.55, z + 0.52), (bx + side * 0.36 + 0.33, 0.86, z + 0.88), white(), 0.08, tilt=-0.25)
    blanket(bx, z + 0.52)
    slab("bed rug", [(bx + math.cos(a) * 1.7, 1.75 + math.sin(a) * 1.2) for a in [math.tau * i / 20 for i in range(20)]], z + 0.012, z + 0.02, white())
    # bedside table with books, a lamp that is off
    box("bedside", (-1.06, 0.62, z + 0.3), (-0.62, 1.02, z + 0.44), white(), 0.01)
    legs(-1.05, -0.63, 0.63, 1.01, z + 0.012, 0.3, 0.03)
    for i, w in enumerate((0.3, 0.26, 0.28)):
        box("book", (-0.98, 0.76 + i * 0.01, z + 0.44 + i * 0.035), (-0.98 + w, 0.96 + i * 0.01, z + 0.472 + i * 0.035), white(), 0, turn=0.1 - 0.12 * i)
    mug(-0.7, 0.7, z + 0.44)
    # curtains, a picture, a chest of drawers
    for x, w in ((-2.02, 0.36), (-0.76, 0.34)):
        curtain(x, z + 0.1, z + 2.34, DEEP - FOLD - 0.06, w, 4)
    limb("curtain rail", (-2.06, DEEP - FOLD - 0.09, z + 2.35), (-0.4, DEEP - FOLD - 0.09, z + 2.35), 0.014, 0.014, white(), 5)
    frame(1.72, z + 1.62, 0.5, 0.62, DEEP - FOLD)
    frame(1.08, z + 1.78, 0.34, 0.3, DEEP - FOLD)
    with group() as made:
        box("chest", (1.42, 2.72, z + 0.1), (2.3, 3.28, z + 0.94), white(), 0.012)
        for i in range(3):
            box("drawer", (1.46, 2.7, z + 0.14 + i * 0.265), (2.26, 2.74, z + 0.38 + i * 0.265), white(), 0.01)
            limb("knob", (1.86, 2.675, z + 0.26 + i * 0.265), (1.86, 2.7, z + 0.26 + i * 0.265), 0.016, 0.012, white(), 6)
    joined(made.objects)
    plant(1.95, 3.0, z + 0.94, 0.62, 8)
    at("bed", "in bed")
    person(bx, 0.98, z + 0.5, lean=0.14, reach=0.468, hands=0.54, apart=0.168, thumbs=(0.121, 0.488, 0.587), fingers=((0.168, 0.54, 0.578), (0.1, 0.562, 0.574)),
           style="bun", feet=0.0, knees=0.4, aim=(bx, 4.2, z + 2.6))
    handheld(bx, 1.472, z + 1.06, tilt=0.36)
    cat(bx + 0.18, 2.36, z + 0.66, 2.86, 1.0)  # on the feet, looking over the handheld


def kitchen():
    z = FLOOR["kitchen"]
    room("kitchen", (-1.0, z + 1.1, 0.3, z + 2.1))
    n = 9
    for i in range(n):  # laid with tiles
        for j in range(6):
            a0, a1 = -HALF + 2 * HALF * i / n, -HALF + 2 * HALF * (i + 1) / n
            b0, b1 = DEEP * j / 6, DEEP * (j + 1) / 6
            box("tile", (a0 + 0.005, b0 + 0.005, z), (a1 - 0.005, b1 - 0.005, z + 0.012), white())
            joint(a0 - 0.007, b0, a0 + 0.007, b1, z + 0.006)
    for j in range(1, 6):
        joint(-HALF, DEEP * j / 6 - 0.007, HALF, DEEP * j / 6 + 0.007, z + 0.005)
    # counter along the back wall
    with group() as made:
        box("counter", (-2.3, 2.84, z + 0.08), (1.6, 3.32, z + 0.86), white(), 0.01)
        box("worktop", (-2.32, 2.79, z + 0.86), (1.64, 3.34, z + 0.92), white(), 0.01)
        for i in range(6):
            box("cupboard", (-2.26 + i * 0.64, 2.81, z + 0.14), (-2.26 + i * 0.64 + 0.61, 2.85, z + 0.8), white(), 0.012)
            box("handle", (-2.08 + i * 0.64, 2.785, z + 0.7), (-1.83 + i * 0.64, 2.81, z + 0.72), white())
    joined(made.objects)
    box("tap", (-0.37, 3.14, z + 0.92), (-0.33, 3.18, z + 1.2), white())
    limb("tap spout", (-0.35, 3.16, z + 1.19), (-0.35, 2.96, z + 1.14), 0.018, 0.014, white(), 6)
    for i in range(3):
        cone("jar", (-1.84 + i * 0.17, 3.16, z + 0.92), 0.055, 0.055, 0.15 + 0.03 * (i % 2), white(), 8)
    cone("pot", (0.92, 3.05, z + 0.92), 0.13, 0.14, 0.16, white(), 10)
    limb("pot handle", (0.8, 3.05, z + 1.04), (0.62, 3.01, z + 1.05), 0.014, 0.016, white(), 5)
    plant(-2.05, 3.1, z + 0.92, 0.62, 9)
    # shelf with plates
    box("plate shelf", (-2.28, 3.12, z + 1.6), (-1.24, 3.32, z + 1.64), white())
    for i in range(5):
        limb("plate", (-2.16 + i * 0.19, 3.22, z + 1.745), (-2.16 + i * 0.19, 3.25, z + 1.745), 0.1, 0.1, white(), 10)
    # fridge
    with group() as made:
        box("fridge", (1.68, 2.74, z + 0.02), (2.3, 3.32, z + 1.62), white(), 0.03)
        box("fridge door", (1.7, 2.715, z + 0.62), (2.28, 2.75, z + 1.6), white(), 0.015)
        box("fridge door", (1.7, 2.715, z + 0.05), (2.28, 2.75, z + 0.58), white(), 0.015)
        for x, h in ((1.86, 1.32), (2.0, 1.2), (1.92, 1.05)):
            box("note", (x, 2.705, z + h), (x + 0.1, 2.717, z + h + 0.12), white())
    joined(made.objects)
    frame(1.1, z + 1.72, 0.42, 0.52, DEEP - FOLD)
    # table in front, with the laptop
    tx, ty = 0.22, 1.55
    slab("table", [(tx + math.cos(a) * 0.95, ty + math.sin(a) * 0.55) for a in [math.tau * i / 14 for i in range(14)]], z + 0.7, z + 0.742, white())
    for a in (0.62, 2.52, 3.76, 5.66):
        limb("table leg", (tx + math.cos(a) * 0.8, ty + math.sin(a) * 0.46, z + 0.012), (tx + math.cos(a) * 0.66, ty + math.sin(a) * 0.38, z + 0.7), 0.024, 0.034, white(), 5)
    laptop(tx, ty + 0.05, z + 0.742, "laptop")
    stool(tx, 0.7, z)
    mug(tx - 0.36, ty - 0.2, z + 0.742)
    box("notebook", (tx + 0.38, ty - 0.16, z + 0.743), (tx + 0.62, ty + 0.12, z + 0.757), white(), 0, turn=-0.2)
    limb("pencil", (tx + 0.54, ty - 0.08, z + 0.765), (tx + 0.44, ty + 0.06, z + 0.765), 0.006, 0.006, dark(), 5)
    # a pendant that is off
    limb("cord", (tx, ty + 0.1, z + 2.06), (tx, ty + 0.1, TOP["kitchen"]), 0.006, 0.006, white(), 4)
    pleated("pendant", (tx, ty + 0.1, z + 1.8), 0.33, 0.1, 0.27, white(), 16)
    at("kitchen", "in kitchen")
    person(tx, 0.72, z + 0.46, lean=0.02, reach=0.67, hands=0.322, apart=0.085, style="tail", wear="shirt", types=True)
    cat(tx - 0.36, ty + 0.21, z + 0.742, -1.0, 1.0, look=-0.2)


def study():
    """Under the roof: the PC with the ruby."""
    z = FLOOR["study"]
    at("study", "home")
    cut = edge()
    slope = (RIDGE - EAVE) / HALF
    top = lambda x: RIDGE + 0.03 - slope * abs(x)
    box("floor", (-HALF - SKIN, 0, z - SLAB), (HALF + SKIN, DEEP + SKIN, z), white(), core=cut)
    for side in (-1, 1):
        a, b = sorted((side * HALF, side * (HALF + SKIN)))
        box("side wall", (a, 0, z), (b, DEEP + SKIN, EAVE), white(), core=cut)
    hole = (-0.36, z + 1.95, 0.36, z + 2.55)
    folded(-HALF, HALF, z, top, hole)
    sheet("gable", [(-HALF, z), (HALF, z), (HALF, EAVE), (0.36, top(0.36)), (0.36, hole[1]), (-0.36, hole[1]), (-0.36, top(0.36)), (-HALF, EAVE)], DEEP + SKIN - 0.02, DEEP + SKIN, white())
    boards(-HALF, HALF, 0, DEEP - 0.01, z, 12)
    # roof: two boards of pleated card, their cut edge towards the viewer
    out, high = HALF + 0.42, 0.13
    foot = RIDGE - slope * out
    along = math.hypot(out, RIDGE - foot)
    nx, nz = (RIDGE - foot) / along, out / along
    for side in (-1, 1):
        at("study")
        poly("roof inside", [(side * HALF, 0.0, EAVE - 0.02), (0, 0.0, RIDGE - 0.02), (0, DEEP, RIDGE - 0.02), (side * HALF, DEEP, EAVE - 0.02)], [(0, 1, 2, 3)], white())
        for y in (0.42, 1.44, 2.46):  # rafters
            sheet("rafter", [(side * HALF, EAVE - 0.02), (0, RIDGE - 0.02), (0, RIDGE - 0.16), (side * (HALF - 0.08), EAVE - 0.09)], y, y + 0.07, white())
        at("outside")
        sheet("roof board", [(side * out, foot), (0, RIDGE), (0, RIDGE + high / nz), (side * (out + high * nx), foot + high * nz)], -0.2, DEEP + SKIN + 0.2, white(), core=edge())
        n = 12
        verts, faces = [], []
        for i in range(n * 2 + 1):  # shingles: one long pleat after the other
            k = i / (n * 2)
            lift = high + (0.055 if i % 2 else 0.0)
            x, h = side * (out * (1 - k) + nx * lift), foot + (RIDGE - foot) * k + nz * lift
            if i == n * 2:
                x, h = 0.0, RIDGE + high / nz + 0.01
            verts += [(x, -0.26, h), (x, DEEP + SKIN + 0.26, h)]
        for i in range(n * 2):
            faces.append((2 * i, 2 * i + 1, 2 * i + 3, 2 * i + 2))
        poly("shingles", verts, faces, white())
        front = [verts[2 * i] for i in range(n * 2 + 1)]
        base = [(side * out * (1 - i / (n * 2)) + side * nx * high * 0.9 * (i < n * 2), -0.26, foot + (RIDGE - foot) * i / (n * 2) + nz * high * 0.9) for i in range(n * 2 + 1)]
        poly("shingle edge", front + base, [(i, i + 1, n * 2 + 1 + i + 1, n * 2 + 1 + i) for i in range(n * 2)], edge())
    # chimney
    under = lambda x: RIDGE - slope * x + 0.09
    sheet("chimney", [(1.18, under(1.18)), (1.66, under(1.66)), (1.66, 11.35), (1.18, 11.35)], 1.9, 2.36, white(), core=edge())
    box("chimney top", (1.12, 1.84, 11.35), (1.72, 2.42, 11.47), white(), 0.02)
    at("study")
    # desk
    x0, x1 = -1.28, 1.36
    box("desk top", (x0, 2.42, z + 0.72), (x1, 3.18, z + 0.762), white(), 0.01)
    legs(x0 + 0.02, x1 - 0.02, 2.46, 3.14, z + 0.012, 0.71, 0.05, 0.03)
    with group() as made:
        box("drawers", (x0 + 0.06, 2.5, z + 0.2), (x0 + 0.5, 3.1, z + 0.72), white(), 0.01)
        for i in range(3):
            box("drawer", (x0 + 0.08, 2.48, z + 0.23 + i * 0.165), (x0 + 0.48, 2.51, z + 0.375 + i * 0.165), white(), 0.008)
    joined(made.objects)
    # monitor
    mx = -0.2
    box("monitor", (mx - 0.5, 2.92, z + 0.95), (mx + 0.5, 2.97, z + 1.545), dark(), 0.01)
    limb("monitor neck", (mx, 3.0, z + 0.77), (mx, 2.98, z + 1.15), 0.035, 0.03, dark(), 6)
    slab("monitor foot", [(mx + math.cos(a) * 0.18, 2.98 + math.sin(a) * 0.11) for a in [math.tau * i / 8 for i in range(8)]], z + 0.762, z + 0.779, dark())
    screen("monitor", (mx, 2.912, z + 1.248), 0.97, 0.5456)
    box("keyboard", (mx - 0.24, 2.54, z + 0.763), (mx + 0.2, 2.68, z + 0.783), dark(), 0.006)
    ball("mouse", (mx + 0.36, 2.6, z + 0.779), 0.032, dark(), 1, (0.8, 1.3, 0.6))
    pc(1.0, 2.8, z + 0.763)
    # chair
    cx, cy = mx - 0.02, 1.8
    cone("chair seat", (cx, cy, z + 0.42), 0.24, 0.26, 0.07, white(), 8)
    limb("chair post", (cx, cy, z + 0.1), (cx, cy, z + 0.43), 0.03, 0.03, dark(), 6)
    for i in range(5):
        a = math.tau * i / 5 + 0.3
        limb("chair foot", (cx, cy, z + 0.11), (cx + math.cos(a) * 0.28, cy + math.sin(a) * 0.28, z + 0.04), 0.022, 0.016, dark(), 4)
    sheet("chair back", [(cx - 0.21, z + 0.56), (cx + 0.21, z + 0.56), (cx + 0.24, z + 0.95), (cx + 0.14, z + 1.06), (cx - 0.14, z + 1.06), (cx - 0.24, z + 0.95)], cy - 0.27, cy - 0.22, white(), core=edge())
    # desk lamp, off
    lx = x0 + 0.24
    cone("desk lamp foot", (lx, 2.95, z + 0.762), 0.075, 0.065, 0.02, white(), 8)
    limb("desk lamp arm", (lx, 2.95, z + 0.78), (lx - 0.1, 2.99, z + 1.08), 0.01, 0.01, white(), 5)
    limb("desk lamp arm", (lx - 0.1, 2.99, z + 1.08), (lx + 0.09, 2.85, z + 1.26), 0.01, 0.01, white(), 5)
    limb("desk lamp head", (lx + 0.09, 2.85, z + 1.27), (lx + 0.15, 2.8, z + 1.17), 0.03, 0.085, white(), 8, caps=False)
    # shelves along the wall under the slopes, pictures, boxes
    box("wall shelf", (0.62, 3.1, z + 1.42), (1.5, 3.32, z + 1.45), white())
    books(0.7, 1.12, 3.28, z + 1.45, 0.24)
    plant(1.3, 3.2, z + 1.45, 0.4, 7)
    frame(-1.18, z + 1.34, 0.36, 0.26, DEEP - FOLD)
    box("moving box", (-2.24, 2.4, z + 0.012), (-1.62, 2.98, z + 0.46), white(), 0.012, turn=0.1)
    box("moving box", (-2.12, 2.46, z + 0.46), (-1.72, 2.86, z + 0.76), white(), 0.012, turn=-0.15)
    slab("study rug", [(cx + math.cos(a) * 1.35, 1.6 + math.sin(a) * 0.85) for a in [math.tau * i / 18 for i in range(18)]], z + 0.012, z + 0.02, white())
    plant(1.95, 2.7, z + 0.012, 0.9, 9)
    at("study", "in study")
    person(cx, cy, z + 0.5, lean=0.04, reach=0.7, hands=0.315, apart=0.17, style="bun")
    at("study", "home")


def build():
    kitchen()
    bed()
    living()
    study()
