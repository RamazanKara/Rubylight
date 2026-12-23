"""What stands in the little rooms (boxes.py): one function for each thing. It gets how far the thing has moved, 0 to 1 and
for a moment a little beyond, and builds the thing as it is then, light included.

The room reaches from -0.57 to 0.57 in x and from 0.026 to 0.97 in z; the visitor looks in at y = 0, the back wall is at
0.86. A thing stands around y = 0.42, is 0.45 to 0.65 high and has one clear shape that is known at a glance, also as small
as a stamp. Everything is folded from the same white paper; only devices and their glass are dark. Colour comes from the
light alone: the game on a screen, the ruby, the moon, the morning, a white page.
"""

import inspect
import math
import sys

import bpy  # first: it brings mathutils
from mathutils import Matrix, Vector, geometry

from box_tools import (
    EVENING, FLOOR, MOON, MORNING, PAGE, RUBY, bow, circle, flat, glass, hoop, inset, lamp, lit, mix, monitor, pierced, raised, shift, skin, soft,
    spin, step, strip, thread, tower,
)
from paper import RNG, ball, box, cone, dark, edge, group, limb, paper, poly, sheet, srgb, tube, white
from things import lean, rounded


def beam(at, to, colour, power, wide, size=0.03):
    """A light that shines one way only: from `at` towards `to`, in a soft cone, `wide` degrees across."""
    data = bpy.data.lights.new("beam", "SPOT")
    data.color, data.energy, data.shadow_soft_size = srgb(colour), power, size
    data.spot_size, data.spot_blend = math.radians(wide), 0.8
    obj = bpy.data.objects.new("beam", data)
    obj.location = at
    obj.rotation_euler = (Vector(to) - Vector(at)).to_track_quat("-Z", "Y").to_euler()
    bpy.context.scene.collection.objects.link(obj)
    return obj


def wave(name, crest, y, material):
    """An upright wave cut out of card; `crest` is x, z and how wide its edge is there. The edge is folded back and undercut: light
    from behind runs along it, and there is a shadow below."""
    n = len(crest)
    rows = [[(x, y + 0.06, FLOOR + 0.001) for x, z, lip in crest], [(x, y + 0.6 * lip, z - 1.25 * lip) for x, z, lip in crest],
            [(x, y, z - 0.3 * lip) for x, z, lip in crest], [(x, y + lip, z) for x, z, lip in crest], [(x, y + 0.062, FLOOR + 0.001) for x, z, lip in crest]]
    faces = [(j * n + k, j * n + k + 1, (j + 1) * n + k + 1, (j + 1) * n + k) for j in range(4) for k in range(n - 1)]
    return poly(name, [p for row in rows for p in row], faces, material)


def hdr(t):
    """The sun rises behind waves of cut paper; its light runs along their edges."""
    x, y, z = 0.03, 0.66, mix(0.28, 0.575, t)
    n = 48
    # a round card in `n` folds; `far` is how far out the folds end, one after the other
    way = [(math.cos(math.tau * k / n), math.sin(math.tau * k / n)) for k in range(n)]
    ring = lambda far, back, deep: [(x + c * far[k % 4], back - deep * (k % 2), max(z + s * far[k % 4], FLOOR + 0.002)) for k, (c, s) in enumerate(way)]
    fan = [(0, 1 + k, 1 + (k + 1) % n) for k in range(n)]
    disc = poly("sun", [(x, y - 0.05, z), *ring((0.118,) * 4, y - 0.02, 0.014)], fan, lit("sun", MORNING, 2, 6.0))
    disc.visible_shadow = False
    poly("rays", [(x, y + 0.045, z), *ring((0.155, 0.285, 0.155, 0.225), y + 0.06, 0.035)], fan, lit("rays", MORNING, 1, 1.3))
    lamp((x, y - 0.01, z), MORNING, 1.1, 0.025)
    lamp((x, 0.79, z), MORNING, 1.1, 0.04)
    beam((x, y - 0.06, z), (x, 0.2, 0.2), EVENING, 26, 120)
    limb("dawn", (-0.5, 0.74, 0.12), (0.5, 0.74, 0.12), 0.006, 0.006, lit("dawn", EVENING, 32, 1.0), 4)
    # the waves, far to near: how high, how steep, how long, where the crest is, and which way they roll
    for i, (level, high, long, turn, roll) in enumerate((
            (0.33, 0.028, 0.5, 0.4, 0.5), (0.3, 0.032, 0.62, 2.9, -0.4), (0.262, 0.034, 0.54, 5.0, 0.5), (0.226, 0.036, 0.66, 1.2, -0.4),
            (0.19, 0.036, 0.58, 3.6, 0.5), (0.15, 0.036, 0.7, 5.6, -0.4), (0.11, 0.034, 0.62, 2.0, 0.4), (0.07, 0.03, 0.74, 4.2, -0.3))):
        crest = []
        for u in (-0.7 + 1.4 * k / 140 for k in range(141)):
            a = math.tau * u / long + turn + roll * (t - 1)
            rise = level + 0.13 * abs(u / 0.57) ** 2.2 + high * (math.cos(a) + 0.2 * math.cos(2 * a))
            crest.append((u - high * 0.8 * math.sin(a), rise, 0.012 + 0.036 * ((1 + math.cos(a)) / 2) ** 1.3))
        crest = [p for p in crest if abs(p[0]) < 0.57]
        wave("wave", [(-0.5725, *crest[0][1:]), *crest, (0.5725, *crest[-1][1:])], 0.53 - 0.068 * i, white())


def own_screen(t):
    """A screen that takes another shape: wide, a handheld's, a phone's."""
    shapes = ((0.92, 0.37), (0.62, 0.4), (0.3, 0.56))
    k = t * 2
    a, b = (shapes[0], shapes[1]) if k < 1 else (shapes[1], shapes[2])
    part = k if k < 1 else k - 1
    w, h = mix(a[0], b[0], part), mix(a[1], b[1], part)
    y, z = 0.44, FLOOR + 0.09 + h / 2
    sheet("frame", [(x, z + c) for x, c in rounded(w / 2 + 0.018, h / 2 + 0.018, 0.026)], y, y + 0.03, dark())
    # the picture keeps its height and shows as much of the game as fits beside it, with the car in the middle
    across = min(1.0, w / h * 9 / 16)
    left = min((1 - across) / 2 + 0.02, 1 - across)
    glass((0, y - 0.001, z), w, h, "game", 9.0, 2.4, (left, 0, left + across, 1))
    lamp((0, 0.74, z), RUBY, 0.45, 0.08)
    box("neck", (-0.028, y + 0.012, FLOOR + 0.02), (0.028, y + 0.03, z), white())
    sheet("foot", [(-0.15, FLOOR), (0.15, FLOOR), (0.12, FLOOR + 0.022), (-0.12, FLOOR + 0.022)], y - 0.09, y + 0.11, white(), edge())


def monitors_back(t):
    """Three monitors stand about anyhow, turn into line, and one picture runs across all of them."""
    y, top, line, away = 0.42, FLOOR + 0.17, FLOOR + 0.265, 1 - t
    box("desk", (-0.54, 0.22, top - 0.024), (0.54, 0.68, top), white(), core=edge())
    for side in (-1, 1):
        for a, b in ((0.27, 0.33), (0.57, 0.63)):
            sheet("leg", [(side * 0.5, FLOOR), (side * 0.475, FLOOR), (side * 0.4, top - 0.025), (side * 0.46, top - 0.025)], a, b, white(), edge())
        box("beam", (side * 0.462 - 0.012, 0.33, FLOOR + 0.07), (side * 0.462 + 0.012, 0.57, FLOOR + 0.095), white())
    # each: its glass, where it ends up, how far off it stands at first, how it is turned and how it hangs askew there
    for w, h, x, (dx, dy), turn, askew in ((0.205, 0.365, -0.392, (0.085, 0.0), 14, 62), (0.47, 0.305, -0.026, (0.07, 0.13), -24, -8), (0.27, 0.205, 0.372, (-0.005, -0.1), 32, 17)):
        # the picture is as wide as all three, and each shows what lies behind it
        u, v = [0.5 + 0.86 * (x + 0.035 + side * w / 2) for side in (-1, 1)], [0.24 + 0.86 * 16 / 9 * k for k in (0, h)]
        with group() as made:
            screen = monitor((x, y, line + h / 2), w, h, "game", 7.0, 2.0, (u[0], v[0], u[1], v[1]), 0.012)
            spin(screen, (x, y, line + h / 2), math.radians(askew) * max(away, -0.02))
            box("joint", (x - 0.03, y + 0.0225, line + h / 2 - 0.03), (x + 0.03, y + 0.034, line + h / 2 + 0.03), white())
            box("neck", (x - 0.02, y + 0.035, top + 0.012), (x + 0.02, y + 0.05, line + h / 2 + 0.02), white())
            sheet("foot", [(x - 0.08, top + 0.0005), (x + 0.08, top + 0.0005), (x + 0.06, top + 0.014), (x - 0.06, top + 0.014)], y - 0.04, y + 0.11, white(), edge())
        spin(made.objects, (x, y + 0.04, top), math.radians(turn) * away, "Z")
        shift(made.objects, (dx * away, dy * away, 0))
    lamp((-0.02, 0.6, line + 0.12), RUBY, 0.45, 0.08)
    lamp((-0.02, 0.6, line + 0.12), PAGE, 0.5, 0.08)


def pine(x, z, tall, tiers=3):
    """The outline of a fir tree cut out of card."""
    right = [(tall * 0.035, z)]
    for k in range(tiers):
        base, wide = z + tall * (0.14 + 0.25 * k), tall * (0.24 - 0.055 * k)
        right += [(wide * 0.5 if k else tall * 0.035, base), (wide, base)]
    return [(x - a, b) for a, b in right] + [(x, z + tall)] + [(x + a, b) for a, b in reversed(right)]


def frame_warp(t):
    """A landscape of paper layers behind a frame. It slides to the side, near layers more than far ones; the crosshair stays."""
    y, w, h, low, bar = 0.3, 0.84, 0.55, FLOOR + 0.03, 0.03
    z, case, mist = low + h / 2, dark(), lit("mist", EVENING, 21, 1.0)
    across, up = w / 2 + bar, low + h
    for a, b, c, d in ((-across, FLOOR + 0.001, across, low), (-across, up, across, up + bar), (-across, low, -w / 2, up), (w / 2, low, across, up)):
        box("frame", (a, y, b), (c, y + 0.03, d), case)
    half = lambda back: (w / 2 + bar * 0.6) * (1 + back / (3.3 + y))  # a layer ends behind the frame, seen from where the visitor stands
    # mountains: a card folded at every peak and valley: where, how high and how far back
    side = half(0.37)
    folds = [(x - 0.05 * t, z + high, back) for x, high, back in (
        (-0.75, 0.1, 0), (-0.52, -0.05, 0.045), (-0.34, 0.15, 0), (-0.17, 0.02, 0.045), (-0.09, 0.055, 0), (0.03, -0.05, 0.045),
        (0.14, 0.05, 0), (0.21, 0.02, 0.012), (0.37, 0.18, 0), (0.56, -0.04, 0.045), (0.72, 0.09, 0))]
    at = lambda x: next([mix(p, q, (x - a[0]) / (b[0] - a[0])) for p, q in zip(a, b)] for a, b in zip(folds, folds[1:]) if a[0] <= x <= b[0])
    tops = [at(-side), *(p for p in folds if abs(p[0]) < side), at(side)]
    n = len(tops)
    verts = [(x, y + 0.33 + back, top) for x, top, back in tops] + [(x, y + 0.33 + back, FLOOR) for x, top, back in tops]
    poly("mountains", verts, [(k, k + 1, n + k + 1, n + k) for k in range(n - 1)], white())
    # hills: how far back, how high, how rough, their waves, how far they slide, and their trees: where these stand in the end, how tall
    for i, (back, level, rough, waves, slides, trees) in enumerate((
            (0.25, -0.07, 0.045, ((1.3, 1.0), (3.1, 0.4)), 0.12,
             ((-0.53, 0.1), (-0.43, 0.12), (-0.385, 0.09), (-0.22, 0.13), (-0.17, 0.1), (0.13, 0.09), (0.175, 0.12), (0.29, 0.13), (0.41, 0.1))),
            (0.165, -0.15, 0.035, ((1.1, 1.0), (2.7, 0.5)), 0.21, ((-0.6, 0.17), (-0.47, 0.19), (-0.29, 0.2), (-0.225, 0.14), (0.1, 0.13), (0.25, 0.2), (0.39, 0.15))),
            (0.08, -0.225, 0.025, ((1.4, 1.0), (4.4, 0.3)), 0.34, ((-0.71, 0.24), (-0.57, 0.3), (-0.365, 0.3), (-0.255, 0.19), (0.19, 0.17), (0.32, 0.29), (0.44, 0.22))))):
        side, front = half(back), y + back
        ground = lambda x: z + level + rough * sum(math.sin(math.tau * f * (x + slides * t) + f * 2.4 + i * 1.3) * s for f, s in waves)
        sheet("hill", [(-side, FLOOR), (side, FLOOR)] + [(x, ground(x)) for x in (side - 2 * side * k / 80 for k in range(81))], front, front + 0.012, white(), edge())
        limb("mist", (-side, front + 0.05, FLOOR + 0.02), (side, front + 0.05, FLOOR + 0.02), 0.005, 0.005, mist, 4)
        for k, (x, tall) in enumerate(trees):
            x, behind = x + slides * (1 - t), front + 0.014 + 0.012 * (k % 2)
            sheet("tree", [(min(max(px, -side), side), pz) for px, pz in pine(x, ground(x) - 0.03, tall)], behind, behind + 0.008, white(), edge())
    sx, sz = 0.2 - 0.02 * t, z + 0.1
    raised("sun", circle(sx, sz, 0.1, 32), y + 0.43, y + 0.45, 0.01, lit("sun", EVENING, 6, 3.4))
    lamp((sx, y + 0.41, sz - 0.05), EVENING, 3.6, 0.04)
    # what stays: the crosshair on its thread and a bar in the corner
    sight = lit("sight", PAGE, 0.5, 2.0)
    hoop("crosshair", (0, y + 0.012, z), 0.064, 0.01, 0.011, sight, 24)
    for a, b in ((1, 0), (0, 1), (-1, 0), (0, -1)):
        limb("tick", (a * 0.044, y + 0.01, z + b * 0.044), (a * 0.098, y + 0.01, z + b * 0.098), 0.0055, 0.0055, sight, 4)
    limb("thread", (0, y + 0.012, z + 0.098), (0, y + 0.012, up + 0.003), 0.0035, 0.0035, paper("#c4213c", "thread"), 5)
    for k in range(4):
        x = -w / 2 + 0.03 + 0.043 * k
        sheet("bar", [(x, low + 0.026), (x + 0.036, low + 0.026), (x + 0.044, low + 0.05), (x + 0.008, low + 0.05)], y + 0.006, y + 0.014, sight)


def bent(name, outline, depth, thick, material):
    """A flat shape that follows a fold: `depth` tells how far back its front lies at each x."""
    n = len(outline)
    verts = [(x, depth(x) + back, z) for back in (0, thick) for x, z in outline]
    return poly(name, verts, [tuple(range(n)), tuple(range(n, 2 * n))] + [(j, (j + 1) % n, n + (j + 1) % n, n + j) for j in range(n)], material)


def blob(x, z, r, seed):
    """The outline of a hill on a map: nearly round."""
    turns = [math.tau * k / 30 for k in range(30)]
    far = [r * (1 + 0.13 * math.sin(2 * a + seed * 9) + 0.07 * math.sin(3 * a + seed * 23)) for a in turns]
    return [(x + math.cos(a) * q, z + math.sin(a) * q) for a, q in zip(turns, far)]


def holds(outline, x, z):
    """Whether a point lies inside an outline."""
    edges = zip(outline, outline[1:] + outline[:1])
    return sum((a[1] > z) != (b[1] > z) and x < mix(a[0], b[0], (z - a[1]) / (b[1] - a[1])) for a, b in edges) % 2 == 1


def clipped(outline, x, z, r, sides=40):
    """What is left of an outline inside a circle."""
    for k in range(sides):
        a = math.tau * k / sides
        out, far = [], [(px - x) * math.cos(a) + (pz - z) * math.sin(a) - r for px, pz in outline]
        for i, (p, d) in enumerate(zip(outline, far)):
            q, e = outline[i - 1], far[i - 1]
            if (d > 0) != (e > 0):
                out.append((mix(q[0], p[0], e / (e - d)), mix(q[1], p[1], e / (e - d))))
            if d <= 0:
                out.append(p)
        outline = out
    return outline if len(outline) > 2 else []


def magnifier(t):
    """A folded map with hills and a road of thread. A magnifying glass slides along it: what lies under it stands out, large and lit."""
    y, w, h, panels, deep, low = 0.54, 0.92, 0.66, 4, 0.07, FLOOR + 0.003
    fold = lambda x: y - deep + abs((x / w + 0.5) * panels % 2 - 1) * deep  # how far back the map lies there
    front, step = y - deep - 0.012, 0.011
    r, larger = 0.168, 1.8
    cx, cz = mix(-0.24, 0.125, t), low + 0.385
    under = lambda x, z: (cx + (x - cx) * larger, cz + (z - cz) * larger)
    # hills of four cards each: where they are and how wide
    places = ((0.118, 0.37, 0.104), (-0.345, 0.52, 0.088), (-0.35, 0.13, 0.08), (-0.115, 0.14, 0.088), (-0.112, 0.55, 0.068), (0.345, 0.53, 0.082), (0.35, 0.18, 0.088))
    hills = [[blob(x + 0.006 * k, low + z + 0.005 * k, size * (1 - 0.23 * k), i) for k in range(4)] for i, (x, z, size) in enumerate(places)]
    # the road ends in a loop around the top of the first hill
    road = [(mix(-0.455, 0.118, s), low + 0.3 + 0.055 * math.sin(8 * s + 0.4) * (1 - s) + 0.08 * s * s) for s in (k / 90 for k in range(91))]
    road += [(0.136 + math.cos(a) * 0.018, low + 0.38 + math.sin(a) * 0.018) for a in (math.pi + math.tau * k / 20 for k in range(1, 21))]
    climb = [max(sum(holds(shape, *p) for shape in hill) for hill in hills) for p in road]
    red = paper("#c4213c", "thread")
    with group() as made:
        xs = [-w / 2 + w * k / panels for k in range(panels + 1)]
        for a, b in zip(xs, xs[1:]):
            bent("map", [(a, low), (b, low), (b, low + h), (a, low + h)], fold, 0.008, white())
        for hill in hills:
            for k, shape in enumerate(hill):
                card = white()
                bent("hill", shape, lambda x: fold(x) - step * (k + 1), step * 1.2, card)
                # what does not lie under the glass hides in its rim
                large = clipped([under(*p) for p in shape], cx, cz, r - 0.004) or circle(cx + r + 0.013, cz, 0.004, 3)
                sheet("large hill", large, front - step * 1.6 * (k + 1), front - step * 1.6 * (k - 0.1), card)
        tube("road", [(x, fold(x) - step * up - 0.006, z) for (x, z), up in zip(road, climb)], [0.0055] * len(road), 5, red)
        seen = [(*under(x, z), up) for (x, z), up in zip(road, climb) if math.dist(under(x, z), (cx, cz)) < r - 0.008]
        tube("large road", [(x, front - step * 1.6 * up - 0.008, z) for x, z, up in seen], [0.0075] * len(seen), 5, red)
        sheet("spot", circle(cx, cz, r, 40), front, front + 0.006, white())
        hoop("rim", (cx, front - 0.04, cz), r + 0.026, 0.1, 0.026, white(), 28, 0.005)
        at, way = Vector((cx, front - 0.04, cz)), Vector((0.53, 0, -0.848))
        limb("neck", at + way * (r + 0.02), at + way * (r + 0.06), 0.026, 0.017, white(), 6)
        limb("handle", at + way * (r + 0.055), at + way * (r + 0.235), 0.02, 0.029, white(), 6)
        lamp((cx - 0.085, front - 0.16, cz + 0.085), EVENING, 2.7, 0.015)
    spin(made.objects, (0, y, low), -math.radians(10), "X")


def surround(t):
    """Headphones that hang on the red thread. Rings of paper lie in both cups and open out like ripples, the outer ones first."""
    y, z, r = 0.45, 0.4, 0.205
    crown, top = z + 0.12, z + 0.12 + r * 1.14
    red = paper("#c4213c", "thread")
    arc = [(math.cos(a) * r, crown + math.sin(a) * r * 1.14) for a in (math.pi * k / 16 for k in range(17))]
    ends = [(r + 0.012, z - 0.02), (r + 0.006, z + 0.06)]
    band = [(x, y, h) for x, h in (*ends, *arc, *((-x, h) for x, h in reversed(ends)))]
    tube("headband", band, [(0.034, 0.016)] * len(band), 6, white(), across=(0, 1, 0))
    soft = [(x * 0.86, y, crown + (h - crown) * 0.87) for x, h in arc[3:14]]
    tube("cushion", soft, [(0.02, 0.008)] + [(0.04, 0.02)] * 9 + [(0.02, 0.008)], 6, white(), across=(0, 1, 0))
    limb("thread", (0, y, top), (0, y, 0.973), 0.005, 0.005, red, 6)
    with group() as knot:
        hoop("knot", (0, y, top), 0.041, 0.012, 0.006, red, 12, 0.002)
    spin(knot.objects, (0, y, top), math.radians(90), "Z")
    for side in (-1, 1):
        with group() as cup:
            raised("cushion", circle(0, z, 0.118, 14), y + 0.03, y + 0.085, 0.016, white())
            hoop("cup", (0, y, z), 0.132, 0.07, 0.016, white(), 14, 0.008)
            sheet("inside", circle(0, z, 0.119, 14), y + 0.014, y + 0.024, white())
            for k in range(3):
                p = t ** (1 + 0.6 * (2 - k))
                out, size = mix(0.014, 0.08 + 0.061 * k, p), mix(0.042 + 0.032 * k, 0.15 + 0.037 * k, p)
                hoop("ripple", (0, y - out, z), size, 0.022, mix(0.011, 0.013, p), white(), 24, 0.003)
            lamp((0, y - 0.03, z), RUBY, 1.8, 0.012)
        spin(cup.objects, (0, y, z), side * math.radians(58), "Z")
        shift(cup.objects, (side * (r + 0.028), 0, 0))


def cup(at, side, turn):
    """A paper cup that lies on its side, its mouth turned a little to the visitor. Says where the middle of its bottom is."""
    small, big, long = 0.092, 0.142, 0.31
    slope = math.atan((big - small) / long)
    with group() as made:
        limb("cup", (0, 0, 0), (0, 0, long), small, big, white(), 16, caps=False)
        limb("inside", (0, 0, 0.02), (0, 0, long), small - 0.004, big - 0.006, white(), 16, caps=False)
        limb("bottom", (0, 0, 0.02), (0, 0, 0.026), small, small, white(), 16)
        # the last fold of the rim laps over the first
        tube("rim", [(math.cos(a) * big, math.sin(a) * big, long) for a in (math.tau * k / 16 for k in range(18))], [0.011] * 18, 6, white())
        r = [small + (big - small) * z / long + 0.008 for z in (0.085, 0.21)]
        limb("sleeve", (0, 0, 0.085), (0, 0, 0.21), r[0], r[1], white(), 16, caps=False)
    spin(made.objects, (0, 0, 0), side * (math.pi / 2 - slope), "Y")
    spin(made.objects, (0, 0, 0), -side * math.radians(turn), "Z")
    middle = Vector(at) + Vector((0, 0, small * math.cos(slope) + 0.014))
    shift(made.objects, middle)
    return middle


def microphone(t):
    """Two paper cups on a red thread. It is pulled tight, and light comes on in the farther one."""
    near = cup((mix(-0.14, -0.22, t), 0.37, FLOOR), -1, 46)
    x, y, z = 0.28, 0.54, FLOOR
    for w, d, thick, turn in ((0.2, 0.15, 0.085, 0.1), (0.18, 0.14, 0.07, -0.16), (0.185, 0.135, 0.075, 0.05), (0.16, 0.12, 0.06, -0.08)):
        box("pages", (x - w + 0.008, y - d + 0.01, z + 0.01), (x + w - 0.012, y + d - 0.01, z + thick - 0.01), edge(), turn=turn)
        for low in (z, z + thick - 0.008):
            box("cover", (x - w, y - d, low), (x + w, y + d, low + 0.008), white(), core=edge(), turn=turn)
        z += thick + 0.001
    far = cup((mix(0.2, 0.24, t), y + 0.09, z), 1, 54)
    lamp(far + Vector((0.07, -0.1, 0.018)), MORNING, 0.36, 0.03)
    lamp((0.16, 0.66, 0.44), MORNING, 2.6, 0.05)
    loose = max(0.0, 1 - t)
    way = bow([near, near.lerp(far, 0.3) + Vector((0.05, 0, -0.3)) * loose, near.lerp(far, 0.7) + Vector((-0.2, 0, -0.25)) * loose, far], 20)
    thread([(p.x, p.y, max(p.z, FLOOR + 0.006)) for p in way])


def folded(name, outline, inner, y, back, material):
    """A shell folded from flat facets. Each point is (x, z, how far it stands out from y); its sides reach back to `back`."""
    points, n = [*outline, *inner], len(outline)
    flat, _, faces, same, *_ = geometry.delaunay_2d_cdt([Vector(p[:2]) for p in points], [], [list(range(n))], 1, 1e-6)
    verts = [(p.x, y - points[ids[0]][2], p.y) for p, ids in zip(flat, same)]
    where = {i: k for k, ids in enumerate(same) for i in ids}
    rim, far = [where[i] for i in range(n)], [len(verts) + i for i in range(n)]
    verts += [(x, back, z) for x, z in inset([p[:2] for p in outline], 0.008)]
    sides = [(rim[i], rim[(i + 1) % n], far[(i + 1) % n], far[i]) for i in range(n)]
    return poly(name, verts, [*map(tuple, faces), tuple(far), *sides], material)


def dualsense(t):
    """A controller that hangs on two threads: its triggers go down, its sticks lean over, and paper lines show that it trembles."""
    # its points are millimetres from its middle, and `u` is how large one of them is in the room
    y, z, u = 0.4, 0.52, 0.0049
    at = lambda *points: [(x * u, z + h * u, *(d * u for d in deep)) for x, h, *deep in points]
    bar = lit("light bar", PAGE, 18, 5.0)
    with group() as pad:
        raised("middle", at((-46, -20), (-20, -25), (20, -25), (46, -20), (44, 28), (-44, 28)), y - 0.03, y + 0.05, 0.012, dark())
        raised("touchpad", at((-22, 6), (22, 6), (25.5, 33), (-25.5, 33)), y - 0.058, y + 0.02, 0.007, white())
        for s in (-1, 1):
            side = lambda *points: at(*((s * x, *rest) for x, *rest in points))[::s]
            rim = side((28.5, 33, 7), (39, 36, 4), (58, 35.5, 2), (71, 28, 0), (78, 14, 0), (81.5, -8, 0), (83, -32, 0), (81, -50, 0), (75, -62, 0),
                       (66, -66, 0), (57, -61, 1), (50.5, -48, 3), (46, -34, 5), (43, -22, 6), (41.5, -10, 7), (37.5, 1, 7), (30.5, 5, 7), (27, 16, 7))
            plate = [(57.5 + 15.5 * math.cos(a), 12 + 15.5 * math.sin(a), 13.5) for a in (math.tau * k / 6 for k in range(6))]
            folded("shell", rim, side(*plate, (65, -11, 18), (68, -33, 16.5), (69, -51, 9), (39, 24, 10)), y, y + 0.075, white())
            sheet("light bar", side((23.6, 6), (26.4, 6), (29.6, 33), (26.8, 33)), y - 0.048, y, bar)
            x, low = s * 25 * u, z - 10 * u
            hoop("well", (x, y - 0.034, low), 14.5 * u, 0.02, 0.012, dark(), 18)
            with group() as thumb:
                limb("stick", (x, y - 0.026, low), (x, y - 0.085, low), 0.026, 0.03, dark(), 10)
                raised("cap", circle(x, low, 11.5 * u, 14), y - 0.108, y - 0.078, 0.01, white())
                hoop("dip", (x, y - 0.11, low), 8 * u, 0.008, 0.008, white(), 14)
            spin(thumb.objects, (x, y - 0.026, low), math.radians(-24 * t), "X")
            spin(thumb.objects, (x, y - 0.026, low), math.radians(18 * t), "Z")
            raised("bumper", side((39, 37.5), (58, 37), (70.5, 30), (73, 34), (61, 42), (41, 43)), y + 0.004, y + 0.075, 0.006, white())
            with group() as trigger:
                raised("trigger", side((43, 28), (59, 28), (69, 24), (70, 40), (61, 48.5), (44, 50.5)), y + 0.084, y + 0.17, 0.016, white(), 0.03)
            spin(trigger.objects, (0, y + 0.084, z + 28 * u), math.radians(-16 * t), "X")
            shift(trigger.objects, (0, 0, mix(6, -5, t) * u))
        for a in range(4):
            x, h = 57.5 + 10.6 * math.cos(a * math.pi / 2), 12 + 10.6 * math.sin(a * math.pi / 2)
            raised("button", circle(x * u, z + h * u, 5.4 * u, 12), y - 0.083, y - 0.06, 0.006, white())
        arm = [(-12.5, -4), (-4, -4), (-4, -12.5), (4, -12.5), (4, -4), (12.5, -4), (12.5, 4), (4, 4), (4, 12.5), (-4, 12.5), (-4, 4), (-12.5, 4)]
        raised("cross", at(*((x - 57.5, h + 12) for x, h in arm)), y - 0.081, y - 0.06, 0.005, white())
    spin(pad.objects, (0, y, z), math.radians(20), "X")
    for s in (-1, 1):
        limb("thread", (s * 0.165, y - 0.02, z + 0.155), (s * 0.165, y - 0.02, 0.973), 0.0045, 0.0045, paper("#c4213c", "thread"), 6)
        for k in range(3):
            r, wide = mix(0.03, 0.122 + 0.035 * k, t), math.radians(25 + 5 * k)
            arc = [(r, mix(-wide, wide, j / 8)) for j in range(9)] + [(r + 0.013, mix(wide, -wide, j / 8)) for j in range(9)]
            outline = [(s * (66 * u + math.cos(a) * q), z - 36 * u + math.sin(a) * q) for q, a in arc]
            sheet("trembling", outline, y + 0.1 + 0.003 * k, y + 0.12 + 0.003 * k, white(), edge())
    lamp((0, y + 0.36, z - 0.02), PAGE, 4.4, 0.04)


def gyro(t):
    """A gyroscope of three rings: each one turns in the next, and the light in the middle stays where it is."""
    middle = Vector((0, 0.44, 0.5))
    core = ball("core", middle, 0.062, lit("core", MOON, 1, 3.0), 1)
    core.visible_shadow = False
    lamp(middle, MOON, 3.0, 0.014)
    rings = []
    # how large, the axis it turns about, from where to where; the inner ones come along
    for name, r, axis, start, end in (("inner", 0.148, "Z", 6, -78), ("middle", 0.224, "X", -8, -57), ("outer", 0.3, "Z", -12, 34)):
        with group() as made:
            hoop(name, middle, r, 0.054, 0.018, white(), 24, 0.008)
            way = Vector((0, 0, 1)) if axis == "Z" else Vector((1, 0, 0))
            for s in (-1, 1) if name != "outer" else ():
                limb("axle", middle + way * s * (r - 0.004), middle + way * s * (r + 0.056), 0.009, 0.009, white(), 6)
        rings = spin(rings + made.objects, middle, math.radians(mix(start, end, t)), axis)
    x, y, z = middle
    limb("post", (x, y, FLOOR + 0.02), (x, y, z - 0.3), 0.036, 0.013, white(), 6)
    cone("foot", (x, y, FLOOR), 0.14, 0.06, 0.05, white(), 8)


def bellows(name, base, r, high, material, folds=3, sides=16):
    """A round paper spring that stands out of a sheet towards the visitor."""
    x, y, z = base
    rings = [(y - high * j / (2 * folds), r * (0.7 if j % 2 else 1)) for j in range(2 * folds + 1)]
    turns = [math.tau * k / sides for k in range(sides)]
    faces = [(j * sides + k, j * sides + (k + 1) % sides, (j + 1) * sides + (k + 1) % sides, (j + 1) * sides + k) for j in range(2 * folds) for k in range(sides)]
    return poly(name, [(x + math.cos(a) * wide, out, z + math.sin(a) * wide) for out, wide in rings for a in turns], faces, material)


def touch_controls(t):
    """A phone on a stand. A stick and four round buttons rise out of its glass as in a pop-up book."""
    y, w, h, low = 0.3, 0.9, 0.5, FLOOR + 0.15
    z, tilt = low + h / 2, math.radians(42)
    spring, cap = lit("bellows", EVENING, 2, 1.7, (0, 0.71, -0.71)), lit("caps", MORNING, 1, 1.8)
    with group() as phone:
        raised("phone", [(x, z + b) for x, b in rounded(w / 2, h / 2, 0.055, 5)], y - 0.006, y + 0.032, 0.008, dark())
        glass((0, y - 0.0075, z), w - 0.044, h - 0.044, "game", 8.0, 2.3, (0.0, 0.03, 1, 0.97))
        high = 0.006 + 0.085 * t
        for a in (0, math.pi / 2, math.pi, -math.pi / 2):
            x, up = 0.262 + math.cos(a) * 0.098, z + math.sin(a) * 0.104
            bellows("bellows", (x, y - 0.009, up), 0.045, high, spring)
            raised("button", circle(x, up, 0.047, 12, math.pi / 12), y - 0.028 - high, y - 0.009 - high, 0.015, cap, 0.013)
        x, high = -0.268, 0.006 + 0.1 * t
        hoop("ring", (x, y - 0.02, z), 0.132, 0.02, 0.016, lit("ring", MORNING, 1, 0.9), 28, 0.006)
        with group() as thumb:
            bellows("bellows", (x, y - 0.009, z), 0.062, high, spring)
            raised("stick", circle(x, z, 0.08, 16, math.pi / 16), y - 0.034 - high, y - 0.009 - high, 0.02, cap, 0.018)
            hoop("dip", (x, y - 0.037 - high, z), 0.05, 0.01, 0.012, cap, 16)
        spin(thumb.objects, (x, y, z), math.radians(14) * t, "Z")
        spin(thumb.objects, (x, y, z), math.radians(-14) * t, "X")
    spin(phone.objects, (0, y, low), -tilt, "X")
    # the stand is a card folded along its middle: how deep it lies, how high, half its width there, how far its fold stands out
    back = y + 0.036
    side = [(y - 0.08, FLOOR, 0.27, 0.035), (y - 0.045, low - 0.012, 0.2, 0.026), (y - 0.028, low - 0.006, 0.2, 0.026), (back, low - 0.016, 0.2, 0),
            (back + 0.3 * math.sin(tilt), low + 0.3 * math.cos(tilt), 0.12, 0), (y + 0.34, FLOOR, 0.27, 0)]
    verts = [(s * wide, a - fold * (s == 0), b) for s in (-1, 0, 1) for a, b, wide, fold in side]
    faces = [(j + k, j + (k + 1) % 6, j + 6 + (k + 1) % 6, j + 6 + k) for j in (0, 6) for k in range(6)]
    poly("stand", verts, [tuple(range(6)), tuple(range(12, 18)), *faces], white())


def library(t):
    """A shelf of games. One comes forward, and its cover lights up."""
    y, board = 0.46, FLOOR + 0.16
    box("board", (-0.54, y - 0.12, board - 0.03), (0.54, y + 0.2, board), white(), core=edge())
    for x in (-0.42, 0.42):
        sheet("bracket", [(x - 0.014, FLOOR), (x + 0.014, FLOOR), (x + 0.014, board - 0.03), (x - 0.014, board - 0.03)], y - 0.04, y + 0.16, white())
    x, gap = -0.5, (-0.15, 0.17)
    while x < 0.47:
        thick, high = RNG.uniform(0.036, 0.054), RNG.uniform(0.42, 0.5)
        if x < gap[1] and x + thick > gap[0]:
            x = gap[1]
        box("game", (x, y - 0.02, board), (x + thick, y + 0.17, board + high), white(), core=edge())
        x += thick + 0.005
    w, h = 0.29, 0.45
    with group() as made:
        box("cover", (-w / 2 + 0.01, y - 0.02, board), (w / 2 + 0.01, y + 0.03, board + h), white(), core=edge())
        glass((0.01, y - 0.0215, board + h / 2), w - 0.03, h - 0.03, "game", 9.0, 2.4, (0.36, 0, 0.7, 1))
    spin(made.objects, (0, y, board), math.radians(9) * t, "X")
    shift(made.objects, (0, -0.3 * t, 0.07 * t))


def steam_accounts(t):
    """A board with a key for everybody. One comes off its hook and swings on the red thread, and its tag lights up."""
    y, top = 0.56, 0.83
    sheet("board", [(a, top - 0.04 + b) for a, b in rounded(0.5, 0.04, 0.018, 1)], y - 0.016, y + 0.016, white(), edge())
    for side in (-1, 1):
        box("hanger", (side * 0.42 - 0.014, y - 0.004, top - 0.01), (side * 0.42 + 0.014, y + 0.004, 0.973), white())
    star = [p for k in range(5) for p in (circle(0, 0, 0.118, 5, math.pi / 2)[k], circle(0, 0, 0.055, 5, math.pi * 0.7)[k])]
    house = [(-0.068, -0.08), (0.068, -0.08), (0.068, 0.006), (0.096, 0.006), (0, 0.098), (-0.096, 0.006), (-0.068, 0.006)]
    heart = [(0, 0.046), (0.038, 0.082), (0.076, 0.076), (0.098, 0.036), (0.083, -0.008), (0, -0.098), (-0.083, -0.008), (-0.098, 0.036), (-0.076, 0.076), (-0.038, 0.082)]
    for k, shape in enumerate((star, circle(0, 0, 0.09, 12), house, heart)):
        x, z, front, lit = -0.375 + 0.25 * k, top - 0.05, y - 0.06, not k
        tube("hook", [(x, y - 0.01, z), (x, front - 0.012, z), (x, front - 0.02, z + 0.032)], [0.01, 0.01, 0.009], 6, white())
        with group() as made:
            low, cut = z - 0.145, RNG.uniform(0.026, 0.038)
            ring = [(math.cos(a) * 0.076, math.sin(a) * 0.076 + 0.02) for a in (math.radians(-79 + 338 * i / 14) for i in range(15))]
            blade = [(-0.0145, -0.31), (0.0145, -0.31), (0.0145, -0.282), (cut, -0.282), (cut, -0.256), (cut + 0.014, -0.256), (cut + 0.014, -0.282), (0.072, -0.282), (0.072, -0.2), (0.0145, -0.2)]
            pierced("key", [(x + a, low + b) for a, b in ring + blade], [circle(x, low + 0.02, 0.044, 10)], front - 0.002, front + 0.014, white(), edge())
            for side in (-1, 1):
                thread([(x, front - 0.008, z + 0.006), (x + side * 0.012, front - 0.008, z - 0.03), (x + side * 0.004, front - 0.008, low + 0.07)], 0.0045)
            # the tag is folded up to its middle
            sheet("tag", [(x + a, low + b) for a, b in shape], front - 0.013, front - 0.003, white(), edge())
            rim = [(x + a, front - 0.0145, low + b) for a, b in shape]
            for half in (0, 1):
                faces = [(0, 1 + i, 1 + (i + 1) % len(rim)) for i in range(half, len(rim), 2)]
                poly("tag fold", [(x, front - 0.042, low), *rim], faces, paper(MOON, f"lit {half}", glow=(3.6, 1.8)[half]) if lit else white())
        sway = RNG.uniform(-0.05, 0.05)
        if not lit:
            spin(made.objects, (x, front, z), sway)
        else:
            hang = Vector((-0.28, 0.13, 0.68))
            spin(made.objects, (x, front, z), 0.08 + 1.6 * (t - 1) * min(1, t * 1.6))
            by = Vector((mix(0, hang.x - x, t), mix(0, hang.y - front, t), mix(0, hang.z - z, t) + 0.06 * math.sin(min(t, 1) * math.pi)))
            shift(made.objects, by)
            # it lights the wall behind the star, so the other keys stand out dark
            lamp((mix(-0.38, -0.3, t), 0.62, mix(0.63, 0.52, t)), MOON, 4.6, 0.05)
            thread(bow([(hang.x, hang.y, 0.971), (hang.x, hang.y + 0.05 * (1 - t), mix(0.9, 0.85, t)), Vector((x, front - 0.008, z + 0.006)) + by], 12))


def curtain(t):
    """A little theatre. Its curtain opens, and there stands the game's cover instead of an empty stage."""
    y, low, top = 0.4, FLOOR + 0.06, FLOOR + 0.6
    box("stage", (-0.475, 0.17, FLOOR), (0.475, 0.84, low), white(), core=edge())
    box("step", (-0.2, 0.1, FLOOR), (0.2, 0.169, FLOOR + 0.03), white(), core=edge())
    for side in (-1, 1):
        x = side * 0.43
        box("post", (x - 0.03, y - 0.09, low + 0.001), (x + 0.03, y - 0.02, top), white(), core=edge())
        box("post foot", (x - 0.043, y - 0.105, low + 0.001), (x + 0.043, y - 0.005, low + 0.045), white(), core=edge())
        # every strip of the curtain keeps its width: the closer it is drawn, the deeper its folds
        folds, outer, wide, verts = 16, 0.41, 0.036, []
        rows = ((0.543, 0.18), (0.44, 0.182), (0.35, 0.2), (0.27, 0.245), (0.225, 0.29), (0.18, 0.287), (0.13, 0.262), (0.06, 0.242), (0.003, 0.232))
        for up, drawn in rows:
            inner = mix(0.003, drawn, t)
            deep = math.sqrt(max(wide**2 - ((outer - inner) / folds) ** 2, 0.0))
            verts += [(side * mix(inner, outer, i / folds), y + 0.05 - (deep if i % 2 else 0), low + up) for i in range(folds + 1)]
        n = folds + 1
        poly("curtain", verts, [(r * n + i, r * n + i + 1, (r + 1) * n + i + 1, (r + 1) * n + i) for r in range(len(rows) - 1) for i in range(folds)], white())
    for k in range(6):
        x, r, near = -0.335 + 0.134 * k, 0.077, y - 0.06 - 0.025 * (k % 2)
        rim = [(x + math.cos(a) * r, near - (0.022 if i % 2 else 0.0), top + math.sin(a) * r) for i, a in enumerate(math.pi + math.pi * j / 12 for j in range(13))]
        poly("valance", [(x, near + 0.01, top + 0.01), *rim], [(0, i + 1, i + 2) for i in range(12)], white())
    box("beam", (-0.468, y - 0.12, top), (0.468, y + 0.02, top + 0.05), white(), core=edge())
    crest = top + 0.051
    half = [(0.468, 0.0), (0.468, 0.022), (0.35, 0.03), (0.24, 0.06), (0.17, 0.11), (0.09, 0.145)]
    sheet("crest", [(a, crest + b) for a, b in half + [(0, 0.155)] + [(-a, b) for a, b in half[::-1]]], y - 0.07, y - 0.045, white(), edge())
    rim = [(math.cos(a) * 0.125, y - 0.085 - (0.02 if i % 2 else 0.0), crest + 0.002 + math.sin(a) * 0.125) for i, a in enumerate(math.pi * j / 14 for j in range(15))]
    poly("fan", [(0, y - 0.08, crest + 0.002), *rim], [(0, i + 1, i + 2) for i in range(14)], white())
    w, h, back = 0.31, 0.455, 0.57
    box("cover", (-w / 2, back, low), (w / 2, back + 0.04, low + h), white(), core=edge())
    glass((0, back - 0.0015, low + h / 2), w - 0.026, h - 0.026, "game", 22.0, 2.4, (0.36, 0, 0.7, 1))
    # behind the cover it is as pink as the game's sky
    lamp((0, 0.72, low + 0.25), PAGE, 0.7, 0.05)
    lamp((0, 0.72, low + 0.35), RUBY, 1.2, 0.05)


def handheld(centre, size, power=0.02, seen=0.02):
    """A handheld from the front, its picture as wide as `size`; the glass is dark until something shines on it."""
    x, y, z = centre
    k, body, key = size / 0.19, dark(), paper("#6d6876")
    with group() as made:
        sheet("body", [(x + a * k, z + b * k) for a, b in rounded(0.15, 0.062, 0.03)], y, y + 0.026, body)
        glass((x, y - 0.0012, z), size, size * 9 / 16, "game", power, seen)
        for side in (-1, 1):
            tube("grip", [(x + side * 0.128 * k, y + 0.034, z + b * k) for b in (0.052, 0.0, -0.054)], [0.016 * k, 0.021 * k, 0.017 * k], 6, body)
            at = (x + side * 0.1225 * k, z + (0.024 if side < 0 else -0.026) * k)
            limb("stick", (at[0], y + 0.002, at[1]), (at[0], y - 0.018, at[1]), 0.0095 * k, 0.0125 * k, key, 9)
            box("shoulder", (x + side * 0.1 * k - 0.02 * k, y + 0.004, z + 0.06 * k), (x + side * 0.1 * k + 0.02 * k, y + 0.022, z + 0.0665 * k), key, 0.003)
        for a, b in ((1, 0), (0, 1), (-1, 0), (0, -1)):
            limb("button", (x + (0.1225 + a * 0.0105) * k, y + 0.001, z + (0.022 + b * 0.0105) * k), (x + (0.1225 + a * 0.0105) * k, y - 0.006, z + (0.022 + b * 0.0105) * k), 0.0048 * k, 0.0043 * k, key, 7)
        for a, b in ((0.0145, 0.0045), (0.0045, 0.0145)):
            box("cross", (x - (0.1225 + a) * k, y - 0.006 + b / 10, z - (0.024 + b) * k), (x - (0.1225 - a) * k, y + 0.001, z - (0.024 - b) * k), key)
    return made.objects


def continue_here(t):
    """The game's picture leaves the television, slides along the thread and lands on the handheld. There it goes on."""
    big, small, wide, g = Vector((-0.335, 0.54, 0.4)), Vector((0.295, 0.26, 0.33)), 0.31, min(t, 1.0)
    top = big.z - 0.175
    box("board", (-0.555, 0.42, top - 0.115), (-0.115, 0.7, top), white(), core=edge())
    for x in (-0.445, -0.225):
        box("door", (x - 0.1, 0.411, top - 0.102), (x + 0.1, 0.419, top - 0.013), white())
        box("knob", (x + (0.075 if x < -0.3 else -0.075) - 0.008, 0.402, top - 0.062), (x + (0.075 if x < -0.3 else -0.075) + 0.008, 0.4105, top - 0.046), white())
    for x in (-0.52, -0.15):
        box("leg", (x - 0.014, 0.45, FLOOR), (x + 0.014, 0.67, top - 0.1155), white())
    monitor(big, 0.42, 0.236, "game", 0.02, max(0.05 * g, 0.004), rim=0.014)
    box("neck", (big.x - 0.03, big.y + 0.024, top + 0.012), (big.x + 0.03, big.y + 0.038, big.z), white())
    box("foot", (big.x - 0.1, big.y - 0.05, top + 0.0005), (big.x + 0.1, big.y + 0.09, top + 0.013), white(), core=edge())
    # the stand is one strip, bent into a roof with a lip in front
    tilt = math.radians(-11) - math.radians(50) * max(t - 1, 0)
    flat("stand", [(small.x - 0.13, 0.2, FLOOR), (small.x + 0.13, 0.2, FLOOR), (small.x + 0.1, small.y + 0.05, small.z + 0.02), (small.x - 0.1, small.y + 0.05, small.z + 0.02)], white(), 0.01)
    flat("stand", [(small.x - 0.13, 0.46, FLOOR), (small.x + 0.13, 0.46, FLOOR), (small.x + 0.1, small.y + 0.062, small.z + 0.02), (small.x - 0.1, small.y + 0.062, small.z + 0.02)], white(), 0.01)
    box("lip", (small.x - 0.11, small.y - 0.035, small.z - 0.107), (small.x + 0.11, small.y + 0.03, small.z - 0.096), white(), core=edge())
    spin(handheld(small, wide), small, tilt, "X")
    # on its way the picture is a card of light in front of everything
    size, ahead = mix(0.42, wide, g), 0.004 + 0.03 * min(6 * g, 8 * (1 - g), 1.0)
    at = Vector((mix(big.x, small.x, g), mix(big.y, small.y, min(2.5 * g, 1.0)) - ahead, mix(big.z, small.z, g) + 0.06 * math.sin(math.pi * g)))
    spin([glass(at, size, size * 9 / 16, "game", mix(8.0, 17.0, g), mix(2.4, 2.8, g))], at + Vector((0, ahead, 0)), tilt * g, "X")
    thread(soft([(big.x + 0.21, big.y + 0.03, big.z + 0.02), (-0.08, 0.47, 0.27), (-0.02, 0.38, 0.195), (0.035, 0.31, 0.23), (small.x - 0.228, small.y + 0.03, small.z)]))
    # the light goes along: from behind the television into the stand
    for colour, bright in ((EVENING, 1.7), (RUBY, 0.3)):
        lamp((big.x, big.y + 0.1, big.z), colour, max(0.5 * bright * (1 - g), 0.001), 0.05)
        lamp((small.x, small.y + 0.056, 0.12), colour, bright * g + 0.001, 0.03)


def control_center(t):
    """A panel slides in over the running game: three sliders and a dial, and the game shines through its slots."""
    x, y, z, w, h = 0.07, 0.6, FLOOR + 0.415, 0.88, 0.495
    sheet("frame", [(x + a, z + b) for a, b in rounded(w / 2 + 0.018, h / 2 + 0.018, 0.026)], y, y + 0.03, dark())
    glass((x, y - 0.001, z), w, h, "game", 9.0, 2.4, (0, 0.03, 0.9, 0.93))
    box("neck", (x - 0.03, y + 0.012, FLOOR + 0.02), (x + 0.03, y + 0.029, z - h / 2), white())
    sheet("foot", [(x - 0.16, FLOOR), (x + 0.16, FLOOR), (x + 0.13, FLOOR + 0.022), (x - 0.13, FLOOR + 0.022)], y - 0.1, y + 0.11, white(), edge())
    # the panel hangs from a rail
    near, rail = 0.34, 0.83
    box("rail", (-0.573, near + 0.004, rail - 0.012), (0.573, near + 0.018, rail + 0.012), white(), core=edge())
    a, mid, wide, high = mix(-0.39, -0.16, t), 0.51, 0.17, 0.25
    middle = mid + 0.108
    slots = [[(a + p, mid - 0.052 - 0.072 * k + q) for p, q in rounded(0.125, 0.0155, 0.012, 1)] for k in range(3)]
    pierced("panel", [(a + p, mid + q) for p, q in rounded(wide, high, 0.03, 2)], [circle(a, middle, 0.094, 18), *slots], near, near + 0.014, white(), edge())
    for side in (-1, 1):
        box("loop", (a + side * 0.1 - 0.018, near - 0.007, mid + high - 0.03), (a + side * 0.1 + 0.018, near - 0.001, rail + 0.02), white(), core=edge())
        box("loop", (a + side * 0.1 - 0.018, near - 0.007, rail + 0.021), (a + side * 0.1 + 0.018, near + 0.026, rail + 0.027), white())
    for k, (start, end) in enumerate(((-0.08, 0.055), (0.085, -0.035), (-0.09, 0.09))):
        at = Vector((a + mix(start, end, t), near - 0.03, mid - 0.052 - 0.072 * k))
        limb("knob", at, at + Vector((0, 0.029, 0)), 0.027, 0.031, white(), 10)
    # the dial's mark is cut out as well
    turn = math.radians(mix(220, 50, t))
    mark = [(a + math.cos(turn) * p - math.sin(turn) * q, middle + math.sin(turn) * p + math.cos(turn) * q) for p, q in ((0.024, -0.007), (0.058, -0.007), (0.058, 0.007), (0.024, 0.007))]
    pierced("dial", circle(a, middle, 0.072, 16), [mark], near - 0.034, near - 0.016, white(), edge())
    limb("axle", (a, near - 0.015, middle), (a, near + 0.015, middle), 0.018, 0.018, white(), 8)
    box("spoke", (a - 0.105, near + 0.0155, middle - 0.008), (a + 0.105, near + 0.023, middle + 0.008), white())


def stick(x, z, wide, high, y, way):
    """One half of a clapper: a dark stick with stripes that are folded along their middle and lean one way or the other."""
    box("stick", (x, y - 0.018, z), (x + wide, y + 0.022, z + high), dark(), 0.004)
    step, lean = wide / 6, high * 0.8
    for k in range(1, 7):
        left = x + step * (k - 0.62) + (0 if way > 0 else lean)
        # its left edge, its fold and its right edge, below and above; it ends where the stick ends
        near = [(left + step * 0.27 * i + lean * way * j, z + (high - 0.005 if j else 0.005)) for j in (0, 1) for i in (0, 1, 2)]
        near = [(min(max(cx, x + 0.005), x + wide - 0.005), cz) for cx, cz in near]
        verts = [(cx, y - 0.021 - 0.012 * (i % 3 == 1), cz) for i, (cx, cz) in enumerate(near)] + [(cx, y - 0.012, cz) for cx, cz in near]
        faces = [(0, 1, 4, 3), (1, 2, 5, 4), (0, 1, 7, 6), (1, 2, 8, 7), (3, 4, 10, 9), (4, 5, 11, 10), (0, 3, 9, 6), (2, 5, 11, 8)]
        poly("stripe", verts, faces, white())


def clips(t):
    """A clapperboard whose stick snaps shut. Its slate shows the game."""
    y, w, h, thick = 0.44, 0.74, 0.43, 0.08
    snap, rock, late = min(t, 1.0) ** 2.6, max(t - 1.0, 0.0) * 40, 1 - min(t, 1.0) ** 16
    top, middle = FLOOR + h, FLOOR + h / 2
    with group() as board:
        raised("slate", [(x, middle + z) for x, z in rounded(w / 2, h / 2, 0.02)], y - 0.012, y + 0.03, 0.008, dark())
        glass((0, y - 0.0135, middle), w - 0.05, (w - 0.05) * 9 / 16, "game", 10.0, 2.4)
        stick(-w / 2, top + 0.004, w, thick, y, 1)
        with group() as upper:
            stick(-w / 2, top + thick + 0.008, w, thick, y, -1)
        spin(upper.objects, (-w / 2 + 0.03, y, top + thick + 0.006), -math.radians(24) * (1 - snap))
        raised("hinge", circle(-w / 2 + 0.034, top + thick + 0.006, 0.03, 10), y - 0.046, y + 0.03, 0.008, white())
        strut = [(-0.1, y + 0.031, top - 0.04), (0.1, y + 0.031, top - 0.04), (0.14, y + 0.2, FLOOR + 0.034), (-0.14, y + 0.2, FLOOR + 0.034)]
        poly("strut", strut, [(0, 1, 2, 3)], white())
        # strokes that jump out from behind the slate, to where the sticks meet
        glow = lit("stroke", EVENING, 1, 1.5)
        for degrees, long in ((-14, 0.08), (12, 0.105), (38, 0.08)):
            a = math.radians(degrees)
            way, across = Vector((math.cos(a), 0, math.sin(a))), Vector((-math.sin(a), 0, math.cos(a))) * 0.012
            foot = Vector((w / 2 - 0.3 * late, y + 0.034, top + thick - 0.26 * late)) + way * 0.045
            tip = foot + way * long
            poly("stroke", [foot, tip + across, tip - across, tip + Vector((0, -0.012, 0))], [(0, 1, 3), (0, 3, 2), (0, 2, 1), (1, 2, 3)], glow)
    spin(board.objects, (0, y + 0.03, FLOOR), -math.radians(8 + rock), "X")
    spin(board.objects, (0, y, FLOOR), math.radians(-9), "Z")
    shift(board.objects, (-0.04, 0, 0))
    lamp((-0.04, y + 0.24, 0.4), RUBY, 0.45, 0.05)


def suspend(t):
    """An hourglass that is laid on its side: the sand stays where it is."""
    y, high, wide = 0.44, 0.6, 0.17
    middle = FLOOR + high / 2
    with group() as made:
        card = white()
        for z in (FLOOR, FLOOR + high - 0.04):
            cone("plate", (0, y, z), wide + 0.045, wide + 0.045, 0.04, card, 8)
        for k in range(4):
            a = math.radians(45 + 90 * k)
            x, back = math.cos(a) * (wide + 0.012), math.sin(a) * (wide + 0.012)
            limb("post", (x, y + back, FLOOR + 0.03), (x, y + back, FLOOR + high - 0.03), 0.013, 0.013, white(), 6)
        # the sand glows; the glass around it is only its folds
        sand = paper(MOON, "sand", glow=2.6)
        sand["glow"] = 2.6
        cone("sand below", (0, y, FLOOR + 0.042), wide * 0.8, 0.012, 0.15, sand, 10)
        cone("sand above", (0, y, middle + 0.02), 0.012, wide * 0.52, 0.13, sand, 10)
        for k in range(8):
            a = math.radians(22.5 + 45 * k)
            path = [(r * math.cos(a), y + r * math.sin(a), z) for r, z in ((wide * 0.92, FLOOR + 0.04), (wide * 0.86, FLOOR + 0.13), (0.026, middle), (wide * 0.86, FLOOR + high - 0.13), (wide * 0.92, FLOOR + high - 0.04))]
            for p, q in zip(path, path[1:]):
                limb("fold", p, q, 0.0045, 0.0045, white(), 4)
        lamp((0, y, middle), MOON, 5.0, 0.03)
    # it tips over its lower right edge and comes to lie on the floor
    spin(made.objects, (wide + 0.045, y, FLOOR), math.radians(90) * t)
    shift(made.objects, (mix(-0.2, -0.5, t), 0, 0))


def stream_doctor(t):
    """A television with a stethoscope round its neck. The chest piece comes up to the screen, and there is the pulse."""
    y, z, w, h = 0.4, FLOOR + 0.345, 0.365, 0.25
    pane = z + 0.028
    front, rim, back = ([(a, z + b) for a, b in rounded(w - c, h - c, 0.085 - c / 2, 2)] for c in (0.024, 0, 0.05))
    slits = [[(a + p, z - 0.196 + q) for p, q in ((-0.005, -0.02), (0.005, -0.02), (0.005, 0.02), (-0.005, 0.02))] for a in (0.0, 0.025, 0.05, 0.075, 0.1)]
    pierced("front", front, [[(a, pane + b) for a, b in rounded(0.245, 0.172, 0.06, 2)], *slits], y, y + 0.03, white(), edge())
    skin("bevel", [[(a, y, b) for a, b in front], [(a, y + 0.034, b) for a, b in rim]], white())
    skin("cabinet", [[(a, y + 0.0342, b) for a, b in rim], [(a, y + 0.16, b) for a, b in rim], [(a, y + 0.3, b) for a, b in back]], white(), caps=True)
    pierced("mask", [(a, pane + b) for a, b in rounded(0.244, 0.171, 0.06, 2)], [[(a, pane + b) for a, b in rounded(0.222, 0.149, 0.055, 2)]], y + 0.012, y + 0.024, dark())
    glass((0, y + 0.026, pane), 0.47, 0.32, "game", 11.0, 2.2, (0.28, 0.56, 0.72, 0.98))
    for side in (-1, 1):
        for back in (0.05, 0.22):
            limb("leg", (side * 0.2, y + back, z - h + 0.012), (side * 0.27, y + back - 0.01, FLOOR + 0.006), 0.022, 0.012, white(), 5)
        limb("aerial", (side * 0.01, y + 0.15, z + h), (side * 0.13, y + 0.15, z + h + 0.17), 0.011, 0.008, white(), 5)
        limb("knob", (-0.2 + side * 0.033, y - 0.018, z - 0.196), (-0.2 + side * 0.033, y - 0.001, z - 0.196), 0.02, 0.024, white(), 8)
    cone("aerial foot", (0, y + 0.15, z + h - 0.004), 0.06, 0.03, 0.03, white(), 8)
    # the pulse is a strip, folded to and fro
    beat = [(-0.215, 0), (-0.165, 0), (-0.142, 0.034), (-0.115, 0), (-0.09, 0), (-0.055, 0.112), (-0.012, -0.095), (0.015, 0), (0.12, 0)]
    strip("pulse", [(a, pane + 0.004 + b * mix(0.1, 1, t)) for a, b in beat], 0.016, y - 0.012, y + 0.02, white(), edge())
    # over the top and down on both sides: here the ear pieces, there the chest piece
    rubber, near = dark(), y - 0.02
    turn = math.radians(mix(100, -62, t))
    piece = Vector((mix(0.4, 0.128, t), near - 0.014, mix(FLOOR + 0.1, pane - 0.012, t)))
    out = Vector((math.cos(turn), 0, math.sin(turn)))
    way = [(-0.305, near, z + 0.03), (-0.305, near, z + 0.12), (-0.3, near, z + h - 0.03), (-0.288, near + 0.006, z + h + 0.004), (-0.255, y + 0.038, z + h + 0.0145), (-0.12, y + 0.065, z + h + 0.0145)]
    way += [(-a, b, c) for a, b, c in way[:1:-1]]
    loop = 0.13 + 0.23 * t**3
    way += bow([(0.305, near, z + 0.12), (mix(0.32, 0.35, t), near, z - 0.08), piece + out * loop + Vector((0.09 * t, 0, 0)), piece + out * (0.05 + loop * 0.4), piece + out * 0.085], 18)
    tube("tube", way, [0.0135] * len(way), 6, rubber)
    limb("stem", piece + out * 0.05, piece + out * 0.1, 0.013, 0.018, white(), 6)
    for side in (-1, 1):
        ear = [(-0.305 + a * side, near, z + 0.034 - b) for a, b in ((0, 0), (0.032, 0.042), (0.048, 0.1), (0.036, 0.155))]
        tube("ear piece", ear, [0.0095] * 4, 5, rubber)
        limb("ear tip", ear[-1], (-0.305 + side * 0.022, near, z - 0.14), 0.012, 0.017, rubber, 7)
    for r, thick, card in ((0.08, 0.012, rubber), (0.071, 0.02, white()), (0.04, 0.03, white())):
        limb("chest piece", piece + Vector((0, 0.013 - thick, 0)), piece + Vector((0, 0.013, 0)), r * 0.94, r, card, 12)
    lamp((0, 0.76, z + 0.1), EVENING, 1.2, 0.08)


def along(line, far):
    """The point that lies `far` along a line of points; beyond its end the line goes on straight."""
    for a, b in zip(line, line[1:]):
        long = (b - a).length
        if far <= long or b is line[-1]:
            return a + (b - a) * (far / long)
        far -= long


def quilt(lines, material, puff=0.01):
    """A stuffed blanket, sewn in squares: the points of its seams, row by row. What is in the squares pushes them up."""
    wide, verts, faces = len(lines[0]), [p for line in lines for p in line], []
    for i in range(len(lines) - 1):
        for j in range(wide - 1):
            corners = [i * wide + j, i * wide + j + 1, (i + 1) * wide + j + 1, (i + 1) * wide + j]
            a, b, c, d = (verts[k] for k in corners)
            out = (c - a).cross(d - b).normalized()
            verts.append((a + b + c + d) / 4 + out * (puff if out.dot(Vector((0, -0.6, 1))) > 0 else -puff))
            faces += [(p, q, len(verts) - 1) for p, q in zip(corners, corners[1:] + corners[:1])]
    return poly("quilt", verts, faces, material)


def power(t):
    """The PC lies asleep in its little bed. It sits up, the blanket slides down, and the ruby shines."""
    y, soft, wide, deep = 0.43, FLOOR + 0.16, 0.23, 0.2
    with group() as bed:
        for x, tall in ((-0.485, 0.36), (0.455, 0.23)):
            end = sheet("bed end", [(-0.21, 0), (0.21, 0), (0.21, tall - 0.05), (0.13, tall), (-0.13, tall), (-0.21, tall - 0.05)], -0.015, 0.015, white(), edge())
            shift(spin([end], (0, 0, 0), math.radians(90), "Z"), (x + 0.015, y, FLOOR))
        for side in (-1, 1):
            box("rail", (-0.454, y + side * 0.185 - 0.009, FLOOR + 0.045), (0.454, y + side * 0.185 + 0.009, FLOOR + 0.1), white())
        box("mattress", (-0.45, y - 0.172, FLOOR + 0.06), (0.45, y + 0.172, soft), white(), 0.02)
        pillow, up = box("pillow", (-0.44, y - 0.14, soft + 0.002), (-0.25, y + 0.14, soft + 0.066), white(), 0.028), step(t, 0.1, 0.8)
        shift(spin([pillow], (-0.25, y, soft), math.radians(62) * up, "Y"), (-0.088 * up, 0, -0.013 * up))
        hip, angle = mix(0.14, -0.13, t), math.radians(mix(-83, -9, t))
        spin(tower(hip + wide / 2, y, soft + 0.004, wide, 0.45, deep, 4.2), (hip, y, soft + 0.004), angle)
        # the blanket lies over the lower part of the case, as far up as it is pulled, and falls off towards the foot of the bed
        pulled = mix(0.31, 0.1, min(t, 1.0))
        under = [(hip + a * math.cos(angle) + b * math.sin(angle), b * math.cos(angle) - a * math.sin(angle)) for a, b in ((0, 0), (wide, 0), (wide, pulled), (0, pulled))]

        def lift(x):
            tops = [p[1] + (q[1] - p[1]) * (x - p[0]) / (q[0] - p[0]) for p, q in zip(under, under[1:] + under[:1]) if min(p[0], q[0]) <= x < max(p[0], q[0])]
            return max(tops, default=0.0)

        start = min(p[0] for p in under)
        xs = [mix(start, 0.44, k / 60) for k in range(61)]
        ridge = [Vector((x, 0, 0.026 + max(0.0, *(lift(x - 0.012 * k) - 0.018 * max(k - 2, 0) for k in range(-3, 15))))) for x in xs]
        long = sum((b - a).length for a, b in zip(ridge, ridge[1:]))
        lines = []
        for i in range(14):
            top = along(ridge, long * i / 13)
            high, brink = top.z, deep / 2 + 0.018
            falls = [Vector((brink, high)), Vector((brink + 0.022, 0.02 + 0.1 * high)), Vector((0.2, 0.004)), Vector((0.214, -0.2))]
            across = [Vector((-brink - 0.05, 0.3 * high)), *(Vector((k * brink / 1.5, high)) for k in (-1.5, -0.5, 0.5)), *(along(falls, (0.19 + 0.84 * high) * k / 5) for k in range(6))]
            lines.append([Vector((top.x, y - b, soft + z)) + Vector([RNG.uniform(-0.003, 0.003) for _ in range(3)]) for b, z in across])
        quilt(lines, white())
    spin(bed.objects, (0, y, 0), math.radians(-12), "Z")
    lamp((mix(0.1, -0.05, t), 0.7, FLOOR + 0.3), RUBY, 0.6, 0.06)


def invite(t):
    """An envelope opens, and out of its light rises a ticket to a game; the thread on it leads out of the box."""
    w, h, front, back = 0.35, 0.35, 0.41, 0.48
    high, nose = FLOOR + h, Vector((0, front - 0.075, FLOOR + h * 0.6))
    box("back", (-w, back, FLOOR), (w, back + 0.008, high), white())
    for side in (-1, 1):
        a, b = sorted((side * w, side * (w - 0.008)))
        box("gusset", (a, front + 0.013, FLOOR), (b, back - 0.001, high - 0.002), white())
        flat("corner", [(side * w, front, FLOOR), nose, (side * w, front, high)], white(), 0.012)
    flat("corner", [(-w, front - 0.016, FLOOR), (w, front - 0.016, FLOOR), nose + Vector((0.03, -0.016, 0.006)), nose + Vector((-0.03, -0.016, 0.006))], white(), 0.012)
    # the flap is bent twice: closed, it lies over the top first and then hangs down on the front
    bend, long, lid, shut = back - front + 0.026, 0.27, white(), 1 - step(t, 0.0, 0.55)
    neck = w * (1 - bend / long)
    with group() as flap:
        sheet("flap", [(-w, high), (w, high), (neck, high + bend), (-neck, high + bend)], back, back + 0.01, lid)
        tip = sheet("flap", [(-neck, high + bend), (neck, high + bend), (0.02, high + long), (-0.02, high + long)], back, back + 0.01, lid)
    spin([tip], (0, back, high + bend), math.radians(mix(-8, 62, shut)), "X")
    spin(flap.objects, (0, back, high), math.radians(mix(-6, 90, shut)), "X")
    # the ticket: torn off a roll at its notched edge, with a line of slots below, and a gamepad cut out of it
    pull = step(t, 0.3, 1.0)
    rise, half, at, r = 0.37 * pull, 0.168, back - 0.03, 0.019
    top, foot = high - 0.014 + rise, max(high - 0.52 + rise, FLOOR + 0.004)
    tear, pad = top - 0.327, top - 0.175
    low = max(tear - 0.02, foot + 0.001)
    edges = [(k * 0.056 + r * math.cos(math.radians(30 * j)), top - r * math.sin(math.radians(30 * j))) for k in range(3, -4, -1) for j in range(7)]
    rim = [(half, foot), *[(x, z) for x, z in edges if abs(x) <= half + 1e-6], (-half, foot)]
    eye = [(0.108 + 0.012 * math.cos(k * math.tau / 8), top - 0.058 + 0.012 * math.sin(k * math.tau / 8)) for k in range(8)]
    slots = [[(x - 0.01, tear - 0.0035), (x + 0.01, tear - 0.0035), (x + 0.01, tear + 0.0035), (x - 0.01, tear + 0.0035)] for x in (-0.136 + 0.034 * k for k in range(9))]
    side = ((0.1, 0.27), (0.17, 0.35), (0.34, 0.35), (0.46, 0.24), (0.55, 0.0), (0.6, -0.27), (0.53, -0.42), (0.42, -0.4), (0.24, -0.13))
    shape = [(x * 0.2, pad + z * 0.2) for x, z in (*side, *[(-x, z) for x, z in side[::-1]])]
    with group() as ticket:
        body = white()
        pierced("ticket", rim, [eye, shape, *slots], at, at + 0.01, body)
        sheet("light", [(-0.155, low), (0.155, low), (0.155, pad + 0.076), (-0.155, pad + 0.076)], at + 0.014, at + 0.016, paper(MOON, "ticket light", glow=1.9))
        for x, z, a, b in ((-0.058, 0.02, 0.018, 0.0055), (-0.058, 0.02, 0.0055, 0.018), (0.058, 0.03, 0.007, 0.007), (0.058, 0.007, 0.007, 0.007)):
            box("key", (x - a, at + 0.003 + a / 10, pad + z - b), (x + a, at + 0.0125 + a / 20, pad + z + b), body)
    leans = step(t, 0.4, 1.0)
    spin(spin(ticket.objects, (0, at, high), math.radians(5) * leans, "Y"), (0, at, high), math.radians(-7) * leans, "X")
    lamp((0, front - 0.014, FLOOR + 0.13), EVENING, 2.7, 0.016)
    for x in (-0.23, 0.23):
        lamp((x, front + 0.032, high - 0.08), EVENING, 4.4, 0.018)
    over = ((0.464, 0.05, FLOOR), (0.47, -0.006, FLOOR + 0.004), (0.472, -0.0075, -0.02))
    loose = ((0.12, front + 0.02, 0.3), (0.142, front - 0.052, 0.305), (0.168, front - 0.085, 0.2), (0.19, 0.31, 0.08), (0.25, 0.24, FLOOR), (0.37, 0.19, FLOOR), (0.44, 0.12, FLOOR), *over)
    drawn = ((0.137, at + 0.031, 0.662), (0.19, 0.41, 0.575), (0.25, 0.35, 0.41), (0.305, 0.3, 0.25), (0.36, 0.24, 0.125), (0.415, 0.17, 0.05), (0.447, 0.11, FLOOR), *over)
    thread(soft([Vector(a).lerp(Vector(b), pull) for a, b in zip(loose, drawn)]))


def split_screen(t):
    """A television's picture is divided by four. The parts come apart, and each is a screen with a whole picture of its own."""
    y, z, w, h, rim, g = 0.5, 0.49, 0.37, 0.208, 0.01, min(t, 1.0)
    box("neck", (-0.032, y + 0.08, FLOOR + 0.02), (0.032, y + 0.095, z), white())
    sheet("foot", [(-0.18, FLOOR), (0.18, FLOOR), (0.15, FLOOR + 0.022), (-0.15, FLOOR + 0.022)], y - 0.04, y + 0.2, white(), edge())
    sheet("hub", [(0.058 * math.cos((k + 0.5) * math.tau / 8), z + 0.058 * math.sin((k + 0.5) * math.tau / 8)) for k in range(8)], y + 0.026, y + 0.079, white(), edge())
    for side, up in ((-1, 1), (1, 1), (-1, -1), (1, -1)):
        at = Vector((side * mix(w / 2 + rim + 0.0005, 0.292, t), mix(y - 0.02, 0.2, t), z + up * mix(h / 2 + rim + 0.0005, 0.222, t)))
        left, low, size = mix(0.25 + 0.25 * side, 0, g), mix(0.25 + 0.25 * up, 0, g), mix(0.5, 1, g)
        screen = monitor(at, w, h, "game", 4.0, 2.3, (left, low, left + size, low + size), rim)
        spin(spin(screen, at, math.radians(-8 * side) * t, "Z"), at, math.radians(-5 * up) * t, "X")
        # a ribbon folded to and fro holds it and stretches with it
        start, end, folds = Vector((side * 0.018, y + 0.052, z + up * 0.014)), at + Vector((0, 0.06, 0)), 8
        way = end - start
        wide = Vector((-way.z, 0, way.x)).normalized() * 0.035
        zig = way.cross(wide).normalized() * math.sqrt(max(0.074**2 - (way.length / folds) ** 2, 1e-5)) / 2
        verts = [start + way * (k / folds) + (zig if k % 2 else -zig) + s * wide for k in range(folds + 1) for s in (-1, 1)]
        poly("ribbon", verts, [(2 * k, 2 * k + 2, 2 * k + 3, 2 * k + 1) for k in range(folds)], white())
    lamp((0, y + 0.14, z), PAGE, 1.1, 0.05)
    lamp((0, y + 0.14, z), RUBY, 0.8, 0.05)


def tray(name, outline, low, high, thick, material):
    """An open box of folded card: a bottom at `low` and walls up to `high` along a convex outline (x, y), counter-clockwise.
    With `low` above `high` it is a lid."""
    inner = []
    for a, b, c in zip((outline[-1], *outline), outline, (*outline[1:], outline[0])):
        u, v = (Vector(b) - Vector(a)).normalized(), (Vector(c) - Vector(b)).normalized()
        p, q = Vector((-u.y, u.x)), Vector((-v.y, v.x))
        inner.append(Vector(b) + (p + q) * (thick / (1 + p.dot(q))))
    n, floor = len(outline), low + math.copysign(thick, high - low)
    rings = [(outline, low), (outline, high), (inner, high), (inner, floor)]
    verts = [(x, y, z) for ring, z in rings for x, y in ring]
    faces = [tuple(range(n)), tuple(range(3 * n, 4 * n))]
    for r in range(3):
        faces += [(r * n + k, r * n + (k + 1) % n, (r + 1) * n + (k + 1) % n, (r + 1) * n + k) for k in range(n)]
    return poly(name, verts, faces, material)


def fir(x, y, z, tall):
    """A little fir of two cards, one slotted into the other."""
    half = [(0.02, 0), (0.02, 0.12), (0.26, 0.12), (0.12, 0.42), (0.2, 0.42), (0.08, 0.7), (0.13, 0.7), (0, 1)]
    shape = [(x + a * tall, z + b * tall) for a, b in (*half, *[(-a, b) for a, b in half[-2::-1]])]
    sheet("fir", shape, y - 0.004, y + 0.004, white())
    spin([sheet("fir", shape, y - 0.0041, y + 0.0039, white())], (x, y, 0), math.radians(90), "Z")


def internet(t):
    """A suitcase opens, and a house with light in its windows folds up out of it as in a pop-up book."""
    w, y0, y1, c, seam, high = 0.38, 0.18, 0.62, 0.05, FLOOR + 0.14, FLOOR + 0.205
    plan = [(-w + c, y0), (w - c, y0), (w, y0 + c), (w, y1 - c), (w - c, y1), (-w + c, y1), (-w, y1 - c), (-w, y0 + c)]
    tray("suitcase", plan, FLOOR, seam, 0.014, white())
    with group() as lid:
        tray("lid", plan, high, seam + 0.005, 0.014, white())
        for x in (-0.22, 0.22):
            box("belt", (x - 0.026, y0 - 0.011, seam + 0.008), (x + 0.026, y0 - 0.001, high - 0.004), white())
    opened = math.radians(103) * t
    spin(lid.objects, (0, y1, seam + 0.004), -opened, "X")
    for x in (-0.22, 0.22):
        box("belt", (x - 0.026, y0 - 0.011, FLOOR), (x + 0.026, y0 - 0.001, seam - 0.004), white())
        box("buckle", (x - 0.035, y0 - 0.024, seam - 0.055), (x + 0.035, y0 - 0.012, seam - 0.012), white(), core=edge())
    pierced("handle", [(-0.1, seam - 0.024), (0.1, seam - 0.024), (0.075, seam - 0.096), (-0.075, seam - 0.096)], [[(-0.072, seam - 0.036), (0.072, seam - 0.036), (0.054, seam - 0.076), (-0.054, seam - 0.076)]], y0 - 0.034, y0 - 0.016, white())
    for x in (-0.088, 0.088):
        box("ring", (x - 0.012, y0 - 0.015, seam - 0.034), (x + 0.012, y0 - 0.001, seam - 0.014), white())
    # what stands in it is folded flat towards the visitor at first, and stands up together with the lid
    base, a, b, eaves, ridge = FLOOR + 0.02, 0.33, 0.5, 0.4, 0.57
    lit = paper(EVENING, "window light", glow=3.2)
    with group() as house:
        wall, half = white(), 0.155
        gable = [(-half, base), (half, base), (half, base + eaves), (0, base + ridge), (-half, base + eaves)]
        panes = [[(x - u, base + z - v), (x + u, base + z - v), (x + u, base + z + v), (x - u, base + z + v)] for x, z, u, v in ((-0.075, 0.2, 0.04, 0.046), (0.075, 0.2, 0.04, 0.046), (-0.075, 0.33, 0.04, 0.046), (0.075, 0.33, 0.04, 0.046), (0, 0.455, 0.028, 0.032))]
        pierced("front", gable, panes, a, a + 0.01, wall)
        sheet("back", gable, b - 0.01, b, wall)
        for (x0, z0), _, (x1, z1), _ in panes:
            x, z = (x0 + x1) / 2, (z0 + z1) / 2
            box("window light", (x0 - 0.006, a + 0.013, z0 - 0.006), (x1 + 0.006, a + 0.015, z1 + 0.006), lit)
            box("bar", (x - 0.004, a + 0.002, z0), (x + 0.004, a + 0.009, z1), wall)
            box("bar", (x0, a + 0.003, z - 0.004), (x1, a + 0.008, z + 0.004), wall)
        for side in (-1, 1):
            p, q = sorted((side * half, side * (half - 0.01)))
            box("side", (p, a + 0.01, base), (q, b - 0.01, base + eaves), wall)
            steep = (ridge - eaves) / half
            sheet("roof", [(0, base + ridge + 0.003), (side * (half + 0.04), base + eaves - 0.04 * steep + 0.003), (side * (half + 0.047), base + eaves - 0.04 * steep + 0.014), (0, base + ridge + 0.024)], a - 0.03, b + 0.02, white())
        box("chimney", (0.07, 0.4, base + 0.47), (0.115, 0.445, base + 0.6), white())
        fir(-0.27, 0.36, base, 0.25)
        fir(0.265, 0.42, base, 0.31)
    up, size = max(min(opened, math.radians(91)), 0.03), mix(0.2, 1.0, min(t / 0.88, 1.0))
    fold = Matrix(((size, 0, 0, 0), (0, 1, -size * math.cos(up), base * size * math.cos(up)), (0, 0, size * math.sin(up), base - base * size * math.sin(up)), (0, 0, 0, 1)))
    for obj in house.objects:
        obj.data.transform(fold)
    for x in (-0.25, 0.25):
        lamp((x, 0.5, FLOOR + 0.07), MORNING, 3.5, 0.03)
    lamp((0, 0.26, FLOOR + 0.06), EVENING, 1.5, 0.03)


def workstation(t):
    """One PC with a screen on either side: somebody plays on the one, and the other comes in for somebody who works."""
    tower(0, 0.52, FLOOR + 0.014, 0.26, 0.5, power=2.6)
    for x in (-0.09, 0.09):
        box("foot", (x - 0.02, 0.43, FLOOR), (x + 0.02, 0.61, FLOOR + 0.014), dark())
    top, w, h, away = FLOOR + 0.22, 0.325, 0.19, 1 - t
    for side, far in ((-1, 0.0), (1, away)):
        x, y, z = side * 0.378, 0.36, top + 0.05 + h / 2
        with group() as made:
            box("table", (x - 0.175, y - 0.14, top - 0.02), (x + 0.175, y + 0.11, top), white(), core=edge())
            for a in (-1, 1):
                for b in (-0.115, 0.085):
                    limb("leg", (x + a * 0.165, y + b, FLOOR), (x + a * 0.15, y + b, top - 0.02), 0.008, 0.012, white(), 4)
            box("neck", (x - 0.018, y + 0.024, top + 0.01), (x + 0.018, y + 0.036, z), white())
            box("foot", (x - 0.06, y - 0.02, top + 0.0005), (x + 0.06, y + 0.08, top + 0.011), white(), core=edge())
            if side < 0:
                monitor((x, y, z), w, h, "game", 6.0)
                pad, at = dark(), y - 0.095
                box("pad", (x - 0.036, at - 0.018, top + 0.004), (x + 0.036, at + 0.018, top + 0.022), pad, 0.007)
                for a in (-1, 1):
                    tube("grip", [(x + a * 0.03, at + 0.01, top + 0.013), (x + a * 0.046, at - 0.008, top + 0.013), (x + a * 0.052, at - 0.034, top + 0.009)], [0.012, 0.015, 0.008], 6, pad)
            else:
                monitor((x, y, z), w, h, PAGE, max(5.0 * t, 0.02), max(2.4 * t, 0.02))
                # what is written on the page: strips that shine less
                for left, up, wide, high in ((-0.13, 0.055, 0.11, 0.014), (-0.13, 0.03, 0.15, 0.006), (-0.13, 0.014, 0.14, 0.006), (-0.13, -0.002, 0.15, 0.006), (-0.13, -0.018, 0.09, 0.006), (-0.13, -0.052, 0.15, 0.006), (-0.13, -0.068, 0.12, 0.006), (0.05, -0.068, 0.085, 0.137)):
                    glass((x + left + wide / 2, y - 0.002, z + up + high / 2), wide, high, PAGE, 0.02, max((0.9 if wide > 0.1 else 1.5) * t, 0.01))
                cone("mug", (x + 0.125, y - 0.09, top + 0.0005), 0.018, 0.021, 0.045, white(), 8)
        # it stands beside the PC at first and faces it
        place = Matrix.Translation((x - 0.07 * far * (1 - far), y + 0.24 * far, 0)) @ Matrix.Rotation(math.radians(-78) * far, 4, "Z") @ Matrix.Translation((-x, -y, 0))
        for obj in made.objects:
            obj.data.transform(place)
        # the thread runs over the floor, hangs from the edge of the table and leads over it to the screen
        a, b = -side * mix(0.12, -0.07, far), -side * mix(0.055, -0.05, far)
        rim, *rest = [place @ Vector((x + p, y + q, top + r)) for p, q, r in ((a, -0.148, -0.014), (a, -0.145, 0.0045), (a, -0.12, 0.006), (mix(a, b, 0.5), -0.06, 0.006), (b, 0.03, 0.007))]
        near = Vector((side * mix(0.18, 0.2, far), mix(0.2, 0.38, far), FLOOR))
        hangs = (*near.lerp(rim, 0.75).xy, FLOOR + 0.07)
        thread(soft([(side * 0.06, 0.415, FLOOR + 0.07), (side * 0.065, 0.36, FLOOR + 0.012), (side * mix(0.11, 0.13, far), mix(0.27, 0.33, far), FLOOR), near, hangs, rim, *rest]))


def plane(middle, ahead, back, size):
    """A paper plane that flies ahead, its back turned towards `back`."""
    ahead = Vector(ahead).normalized()
    up = Vector(back)
    up = (up - ahead * up.dot(ahead)).normalized()
    out = ahead.cross(up)
    card, below = white(), white()
    for side in (-1, 1):
        points = ((0.55, 0, 0), (-0.45, 0.03, 0.0), (-0.45, 0.2, 0.06), (-0.4, 0.37, 0.05), (-0.36, 0.0, -0.21))
        spots = [Vector(middle) + (ahead * p + out * q * side + up * r) * size for p, q, r in points]
        poly("wing", spots[:4], [(0, 1, 2), (0, 2, 3)], card)
        poly("keel", [spots[0], spots[1], spots[4]], [(0, 1, 2)], below)


def files(t):
    """Paper planes between two folders: one flies over, a smaller one comes back below. The red thread is their way."""
    ways = (
        (-1, 0.45, 0.6, ((-0.29, 0.28, 0.25), (-0.42, 0.4, 0.49), (-0.3, 0.52, 0.885), (0.2, 0.52, 0.865), (0.29, 0.28, 0.4))),
        (1, 0.29, 0.54, ((0.29, 0.28, 0.25), (0.33, 0.4, 0.42), (0.05, 0.46, 0.52), (-0.25, 0.42, 0.42), (-0.29, 0.28, 0.28))),
    )
    for side, size, far, points in ways:
        x, y, w, h = side * 0.31, 0.3, 0.165, 0.23
        with group() as made:
            leaf = [(x - w, FLOOR), (x + w, FLOOR), (x + w, FLOOR + h), (x - 0.03, FLOOR + h), (x - 0.055, FLOOR + h + 0.035), (x - w + 0.02, FLOOR + h + 0.035), (x - w, FLOOR + h + 0.01)]
            for name, outline, at, tilt, card in (
                ("folder", leaf, y + 0.03, -18, white()),
                ("page", [(x - w + 0.03, FLOOR + 0.01), (x + w - 0.03, FLOOR + 0.02), (x + w - 0.04, FLOOR + h + 0.02), (x - w + 0.025, FLOOR + h + 0.005)], y + 0.015, -11, paper(PAGE, "page", glow=2.6)),
                ("page", [(x - w + 0.02, FLOOR + 0.01), (x + w - 0.02, FLOOR + 0.01), (x + w - 0.02, FLOOR + h - 0.02), (x - w + 0.02, FLOOR + h - 0.02)], y, -4, paper(PAGE, "page below", glow=1.7)),
                ("folder", [(x - w, FLOOR), (x + w, FLOOR), (x + w, FLOOR + h - 0.03), (x - w, FLOOR + h - 0.03)], y - 0.012, 28, white()),
            ):
                piece = sheet(name, outline, at, at + 0.007, card, edge() if name == "folder" else None)
                spin([piece], (x, at, FLOOR), math.radians(tilt), "X")
        spin(made.objects, (x, y, 0), math.radians(side * 10), "Z")
        shift(made.objects, (0, 0, 0.004))
        lamp((x * 0.85, y - 0.035, 0.12), PAGE, 0.8, 0.03)
        way = bow(points, 60)[: round(60 * mix(0.14, far, t))]
        ahead = (way[-1] - way[-2]).normalized()
        thread(way)
        middle = way[-1] + ahead * size * 0.44
        plane(middle, ahead, (0.2 * side, -1, -0.35), size)
        # a little of the light goes along below the plane
        lamp(middle + Vector((0, -0.22, -0.38)) * size, PAGE, 2.6 * size, 0.04)


def assistant(t):
    """A robot at its desk. It looks up from the screen to the visitor, its eyes light up, and one hand leaves the keys."""
    x, y, desk, pane = -0.09, 0.56, FLOOR + 0.2, FLOOR + 0.38
    box("desk", (-0.46, 0.22, desk - 0.022), (0.46, 0.5, desk), white(), core=edge())
    for side in (-1, 1):
        box("side", (side * 0.43 - 0.011, 0.235, FLOOR), (side * 0.43 + 0.011, 0.49, desk - 0.0235), white(), core=edge())
        sheet("drawer", [(side * 0.209 + a, desk - 0.08 + b) for a, b in rounded(0.196, 0.046, 0.008, 1)], 0.291, 0.299, white(), edge())
        limb("knob", (side * 0.209, 0.272, desk - 0.08), (side * 0.209, 0.29, desk - 0.08), 0.014, 0.01, white(), 8)
    box("panel", (-0.418, 0.3, FLOOR + 0.06), (0.418, 0.312, desk - 0.0235), white())
    box("keyboard", (x - 0.18, 0.25, desk + 0.001), (x + 0.18, 0.39, desk + 0.018), dark())
    for k in range(24):
        a, b = x - 0.166 + 0.042 * (k % 8), 0.26 + 0.042 * (k // 8)
        box("key", (a, b, desk + 0.019), (a + 0.034, b + 0.034, desk + 0.036), white())
    # the screen stands at the end of the desk and looks at the robot
    with group() as made:
        sheet("screen", [(0.31 + a, pane + b) for a, b in rounded(0.16, 0.108, 0.014)], 0.4, 0.416, dark())
        glass((0.31, 0.3985, pane), 0.296, 0.192, MOON, 24.0, 3.0)
        for k, long in enumerate((0.21, 0.15, 0.185)):
            box("line", (0.198, 0.393, pane + 0.042 - 0.046 * k), (0.198 + long, 0.3975, pane + 0.056 - 0.046 * k), white())
        box("neck", (0.29, 0.417, desk + 0.01), (0.33, 0.43, desk + 0.12), white())
        box("foot", (0.24, 0.36, desk + 0.001), (0.38, 0.45, desk + 0.012), white(), core=edge())
        lamp((0.24, 0.6, pane + 0.06), MOON, 1.3, 0.05)
    spin(made.objects, (0.31, 0.41, 0), math.radians(-46), "Z")
    neck = desk + 0.2
    box("body", (x - 0.12, y - 0.07, desk - 0.06), (x + 0.12, y + 0.07, neck), white(), 0.035)
    sheet("chest", [(x + a, desk + 0.115 + b) for a, b in rounded(0.055, 0.035, 0.012, 1)], y - 0.077, y - 0.071, white(), edge())
    tube("neck", [(x, y, neck - 0.004 + 0.012 * k) for k in range(5)], [(0.042, 0.056)[k % 2] for k in range(5)], 8, white())
    with group() as head:
        z, front = neck + 0.15, y - 0.1
        box("head", (x - 0.158, front, z - 0.108), (x + 0.158, y + 0.09, z + 0.108), white(), 0.034)
        sheet("visor", [(x + a, z + b) for a, b in rounded(0.118, 0.066, 0.034)], front - 0.006, front + 0.002, dark())
        for side in (-1, 1):
            sheet("eye", [(x + side * 0.052 + a * 0.86, z + b * 1.15) for a, b in circle(0, 0, 0.027, 12)], front - 0.011, front - 0.0072, paper(MOON, "eye", glow=6.0))
            limb("ear", (x + side * 0.157, y - 0.005, z), (x + side * 0.184, y - 0.005, z), 0.05, 0.04, white(), 8)
        limb("stalk", (x, y, z + 0.106), (x, y, z + 0.145), 0.01, 0.008, white(), 6)
        tube("tip", [(x, y, z + 0.138), (x, y, z + 0.161), (x, y, z + 0.187)], [0.002, 0.024, 0.002], 6, edge())
    spin(head.objects, (x, y, 0), math.radians(mix(56, -4, t)), "Z")
    spin(head.objects, (x, y, neck), math.radians(-5 * t), "Y")
    for side in (-1, 1):
        shoulder, lifted = Vector((x + side * 0.125, y - 0.01, desk + 0.145)), t if side < 0 else 0
        hand = Vector((x + side * 0.1, 0.37, desk + 0.085)).lerp(Vector((x - 0.29, 0.4, desk + 0.27)), lifted)
        tube("arm", bow([shoulder, (shoulder + hand) / 2 + Vector((side * 0.1, 0, -0.07)), hand], 13)[:-1], [0.031] * 13, 4, white())
        claw = [math.radians(mix(-90, 75, lifted) + 48 + 264 * k / 9) for k in range(10)]
        strip("hand", [(hand.x + math.cos(a) * 0.034, hand.z + math.sin(a) * 0.034) for a in claw], 0.024, hand.y - 0.018, hand.y + 0.014, white(), edge())


def backup(t):
    """A game, a key and a screen sink into a moving box on their threads, and its lids come up around them."""
    y, w, d, h, thin = 0.445, 0.27, 0.165, FLOOR + 0.3, 0.01
    with group() as carton:
        slot = [(-0.055, h - 0.1), (0.055, h - 0.1), (0.07, h - 0.082), (0.055, h - 0.064), (-0.055, h - 0.064), (-0.07, h - 0.082)]
        pierced("front", [(-w, FLOOR), (w, FLOOR), (w, h), (-w, h)], [slot], y - d, y - d + thin, white())
        box("back", (-w, y + d - thin, FLOOR), (w, y + d, h), white())
        for side in (-1, 1):
            box("side", (min(side * w, side * (w - thin)), y - d + thin, FLOOR), (max(side * w, side * (w - thin)), y + d - thin, h - 0.001), white())
        box("bottom", (-w + thin, y - d + thin, FLOOR), (w - thin, y + d - thin, FLOOR + thin), white())
        # the lids, by how far they stand off from upright
        for side, first, last in ((-1, 158, 98), (1, 105, 58)):
            lid = sheet("lid", [(-w, h + 0.002), (w, h + 0.002), (w - 0.014, h + d - 0.005), (-w + 0.014, h + d - 0.005)], y + side * d - thin / 2, y + side * d + thin / 2, white())
            spin([lid], (0, y + side * d, h), math.radians(-side * mix(first, last, t)), "X")
        for side, first, last in ((-1, 110, 52), (1, 145, 72)):
            lid = sheet("lid", [(-d + 0.004, h + 0.002), (d - 0.004, h + 0.002), (d - 0.018, h + d - 0.005), (-d + 0.018, h + d - 0.005)], -thin / 2, thin / 2, white())
            shift(spin([lid], (0, 0, 0), math.radians(90), "Z"), (side * w, y, 0))
            spin([lid], (side * w, y, h), math.radians(side * mix(first, last, t)), "Y")
    spin(carton.objects, (0, y, 0), math.radians(-28), "Z")
    # one after the other they come down
    for x, up, first, last in ((-0.165, 0.495, 0.0, 0.8), (0.014, 0.61, 0.2, 1.0), (0.19, 0.5, 0.1, 0.9)):
        sink = 0.26 * (1 - step(t, first, last))
        with group() as made:
            if x < 0:
                box("cover", (x - 0.09, y - 0.02, up - 0.25), (x + 0.09, y, up), white(), core=edge())
                glass((x, y - 0.0212, up - 0.125), 0.158, 0.228, "game", 2.0, 2.0, (0.36, 0, 0.75, 1))
            elif x < 0.1:
                shine = paper(MOON, "key light", glow=1.6)
                turn = [(math.cos(k * math.tau / 12), math.sin(k * math.tau / 12)) for k in range(12)]
                pierced("key", [(x + 0.062 * p, up - 0.06 + 0.062 * q) for p, q in turn], [[(x + 0.03 * p, up - 0.06 + 0.03 * q) for p, q in turn]], y + 0.01, y + 0.03, shine)
                sheet("key", [(x + p, up - q) for p, q in ((-0.014, 0.115), (-0.014, 0.29), (0.058, 0.29), (0.058, 0.262), (0.014, 0.262), (0.014, 0.236), (0.046, 0.236), (0.046, 0.21), (0.014, 0.21), (0.014, 0.115))], y + 0.011, y + 0.029, shine)
            else:
                monitor((x, y - 0.01, up - 0.075), 0.19, 0.12, PAGE, 0.8, 1.2)
                box("neck", (x - 0.014, y + 0.013, up - 0.185), (x + 0.014, y + 0.024, up - 0.07), white())
                box("foot", (x - 0.048, y - 0.025, up - 0.196), (x + 0.048, y + 0.045, up - 0.1855), white(), core=edge())
            limb("thread", (x, y + (0.02 if 0 < x < 0.1 else -0.005), up - 0.004), (x, y, 0.974 - sink), 0.0045, 0.0045, paper("#c4213c", "thread"), 6)
        shift(made.objects, (0, 0, sink))
    lamp((0, y + 0.08, FLOOR + 0.17), MOON, 6.5, 0.05)


def pin_lock(t):
    """A padlock. Its shackle turns back over its hole and clicks shut, and the light stays behind the keyhole."""
    y, w, h = 0.36, 0.25, 0.2
    z, top = FLOOR + h, FLOOR + 2 * h
    front = [(a, z + b) for a, b in rounded(w - 0.055, h - 0.055, 0.055, 1)]
    rim = [(a, z + b) for a, b in rounded(w, h, 0.08, 1)]

    def keyhole(more):
        r = 0.036 + more
        return [(math.cos(a) * r, z + 0.035 + math.sin(a) * r) for a in (math.radians(-55 + 290 * k / 8) for k in range(9))] + [(-0.04 - more, z - 0.09 - more), (0.04 + more, z - 0.09 - more)]

    pierced("front", front, [keyhole(0)], y, y + 0.025, white(), edge())
    pierced("shield", keyhole(0.03), [keyhole(0)], y - 0.015, y - 0.0015, white(), edge())
    skin("bevel", [[(a, y, b) for a, b in front], [(a, y + 0.05, b) for a, b in rim]], white())
    skin("sides", [[(a, y + 0.0502, b) for a, b in rim], [(a, y + 0.22, b) for a, b in rim]], white())
    glass((0, y + 0.05, z), 0.2, 0.26, RUBY, 16.0, 7.0)
    lamp((0, y + 0.17, z), RUBY, 2.4, 0.05)
    # the shackle turns about its long leg and drops into the other hole
    reach, deep = 0.135, y + 0.13
    for side in (-1, 1):
        cone("collar", (side * reach, deep, top - 0.002), 0.06, 0.052, 0.024, white(), 8)
    arch = [math.pi * k / 8 for k in range(9)]
    way = [(-reach, top - 0.18, 0.0), *((-math.cos(a) * reach, top + 0.09 + math.sin(a) * reach, a) for a in arch), (reach, top - 0.04, math.pi)]
    shackle = skin("shackle", [[(x - math.cos(a) * p, deep + q, b + math.sin(a) * p) for p, q in rounded(0.038, 0.038, 0.02, 1)] for x, b, a in way], white(), caps=True)
    spin([shackle], (-reach, deep, 0), math.radians(-42) * max(0.0, 1 - t / 0.65), "Z")
    shift([shackle], (0, 0, 0.13 * (1 - max(0.0, (t - 0.45) / 0.55))))
    # a paper boat tells whose hands are meant
    a, x, near = 0.11, 0.38, 0.2
    hull = [(-0.5, 0, 0), (0.5, 0, 0), (1, 0, 0.62), (0, -0.36, 0.36), (-1, 0, 0.62), (0, 0.36, 0.36), (-0.4, 0, 0.3), (0.4, 0, 0.3), (0, 0.06, 1.05), (0, -0.12, 0.3)]
    boat = poly("boat", [(x + p * a, near + q * a, FLOOR + 0.001 + r * a) for p, q, r in hull], [(0, 1, 3), (1, 2, 3), (0, 3, 4), (0, 1, 5), (1, 2, 5), (0, 5, 4), (6, 9, 8), (9, 7, 8)], white())
    spin([boat], (x, near, 0), math.radians(-18), "Z")


def bird(middle, size, t):
    """The red bird, seen from its side: its near wing still lies on the table at first, and its neck has no head yet."""
    red = [paper(shade, f"bird {shade}") for shade in ("#d8294a", "#c4213c", "#b11a38")]
    with group() as made:
        # the body is a boat of four folds, the tail and the neck are pointed and folded along their back
        keel, chest, stern, top = (0.0, 0, 0.0), (0.19, 0, 0.12), (-0.19, 0, 0.12), 0.165
        for k, side in enumerate((-1, 1)):
            hip = (0.0, side * 0.07, top)
            poly("body", [keel, chest, hip, stern], [(0, 1, 2), (0, 2, 3)], red[k])
            poly("tail", [(-0.04, side * 0.006, 0.04), (-0.53, 0, 0.3), (-0.13, side * 0.044, 0.15)], [(0, 1, 2)], red[2 - k])
            poly("neck", [(0.06, side * 0.006, 0.05), (0.345, 0, 0.5), (0.12, side * 0.044, 0.18)], [(0, 1, 2)], red[k])
        # the head: the neck's own tip, folded forward and down
        nod, joint = math.radians(mix(57, -24, t)), Vector((0.3, 0, 0.43))
        ahead, up = Vector((math.cos(nod), 0, math.sin(nod))), Vector((-math.sin(nod), 0, math.cos(nod)))
        for k, side in enumerate((-1, 1)):
            crown = joint + up * 0.044 + Vector((0, side * 0.022, 0))
            poly("head", [joint - up * 0.026 - ahead * 0.02, joint + ahead * 0.17, crown, joint - ahead * 0.05 + up * 0.02], [(0, 1, 2), (0, 2, 3)], red[2 * k])
        # the wings are swept back, and each has a fold along its middle
        for k, (side, angle) in enumerate(((1, 72), (-1, mix(-17, 47, t)))):
            a = math.radians(angle)
            out, off = Vector((0, side * math.cos(a), math.sin(a))), Vector((0, side * math.sin(a), -math.cos(a)))
            root = Vector((0, side * 0.04, top - 0.04))
            points = [root + Vector((x, 0, 0)) + out * (0.58 * z) + off * fold for x, z, fold in ((0.15, 0, 0), (-0.135, 0, 0), (-0.2, 0.52, 0), (-0.25, 1.0, 0), (0.035, 0.62, 0), (0.0, 0.36, 0.022))]
            poly("wing", points, [(0, 1, 5), (1, 2, 5), (2, 3, 5), (3, 4, 5), (4, 0, 5)], red[k])
    place = Matrix.Translation(middle) @ Matrix.Rotation(math.radians(-27), 4, "Z") @ Matrix.Scale(size, 4)
    for obj in made.objects:
        obj.data.transform(place)
    return made.objects


def spool(x, y, z, r, high, turns=9):
    """Red thread, wound round a spool of card."""
    cone("spool foot", (x, y, z), r * 1.12, r * 1.12, 0.012, white(), 14)
    way = [(x, y, z + 0.0125 + (high - 0.025) * k / (turns * 2)) for k in range(turns * 2 + 1)]
    tube("winding", way, [r * (0.86 if k % 2 else 0.8) for k in range(len(way))], 14, paper("#c4213c", "thread"))
    cone("spool top", (x, y, z + high - 0.012), r * 1.12, r * 1.12, 0.012, white(), 14)
    cone("spool hole", (x, y, z + high), r * 0.42, r * 0.42, 0.003, dark(), 10)


def scissors(x, z, y, size, gap):
    """A pair of scissors that hangs on the wall by one of its handles, `gap` degrees open."""
    with group() as made:
        for k, side in enumerate((-1, 1)):
            near = y - 0.012 * k
            with group() as half:
                blade = [(-0.03, 0.0), (0.03, 0.02), (0.026, -0.2), (0.0, -0.52), (-0.024, -0.42)]
                raised("blade", [(a * side, b) for a, b in blade], near - 0.01, near, 0.006, white())
                strip("arm", [(0.0, 0.0), (-0.035 * side, 0.12), (-0.075 * side, 0.2)], 0.034, near - 0.01, near, white(), edge())
                hoop("handle", (-0.105 * side, near - 0.005, 0.3), 0.088, 0.02, 0.03, white(), 14, 0.0)
            spin(half.objects, (0, near, 0), math.radians(-gap / 2 * side))
        limb("screw", (0, y - 0.032, 0), (0, y + 0.002, 0), 0.016, 0.018, dark(), 8)
    place = Matrix.Translation((x, 0, z)) @ Matrix.Scale(size, 4)
    for obj in made.objects:
        obj.data.transform(place)
    return made.objects


def workshop(t):
    """The bench where all of this is folded: the lamp goes on, and the red bird gets its last fold."""
    top, near, far = FLOOR + 0.27, 0.2, 0.7
    # the bench, with a shelf and rolls of paper below it
    box("bench", (-0.53, near, top - 0.03), (0.53, far, top), white(), core=edge())
    for side in (-1, 1):
        for y in (near + 0.03, far - 0.06):
            box("leg", (side * 0.49 - 0.018, y, FLOOR), (side * 0.49 + 0.018, y + 0.036, top - 0.0305), white(), core=edge())
    box("shelf", (-0.47, near + 0.07, FLOOR + 0.05), (0.47, far - 0.03, FLOOR + 0.064), white(), core=edge())
    for k, (x, z, r) in enumerate(((0.2, 0.0, 0.04), (0.29, 0.0, 0.044), (0.385, 0.0, 0.041), (0.245, 0.07, 0.04), (0.34, 0.072, 0.042))):
        roll = [(x, near + 0.1 + 0.008 * (k % 3), FLOOR + 0.068 + r + z), (x, far - 0.06, FLOOR + 0.068 + r + z)]
        tube("roll", roll, [r, r], 14, white())
        limb("roll end", (x, roll[0][1] - 0.001, roll[0][2]), (x, roll[0][1] + 0.002, roll[0][2]), r * 0.62, r * 0.62, dark(), 14)
    # a sheet hangs over the edge, and what was cut out of it is missing: a moon, a house, a star
    left, right, low = -0.42, -0.02, top - 0.205
    moon = [(math.cos(a) * 0.05, math.sin(a) * 0.05) for a in (math.radians(60 + 240 * k / 12) for k in range(13))] + [(0.028 + math.cos(a) * 0.044, math.sin(a) * 0.044) for a in (math.radians(280 - 200 * k / 9) for k in range(10))]
    house = [(-0.05, -0.05), (0.05, -0.05), (0.05, 0.012), (0.068, 0.012), (0, 0.068), (-0.068, 0.012), (-0.05, 0.012)]
    star = [p for k in range(5) for p in (circle(0, 0, 0.03, 5, math.pi / 2)[k], circle(0, 0, 0.012, 5, math.pi * 0.7)[k])]
    mid = (low + top) / 2 - 0.004
    holes = [[(left + 0.105 + a, mid + b) for a, b in moon], [(left + 0.26 + a, mid - 0.004 + b) for a, b in house], [(left + 0.36 + a, mid + 0.045 + b) for a, b in star]]
    hem = [(left, low + 0.012), (left + 0.13, low), (left + 0.27, low + 0.01), (right, low - 0.004), (right, top + 0.006), (left, top + 0.006)]
    pierced("cut sheet", hem, holes, near - 0.008, near - 0.004, white(), edge())
    flat("cut sheet", [(left, near - 0.006, top + 0.004), (right, near - 0.006, top + 0.004), (right - 0.02, near + 0.2, top + 0.004), (left + 0.015, near + 0.21, top + 0.004)], white(), 0.003)
    # on the wall: the scissors, a ruler and a shelf with thread
    back = 0.85
    for side in (-1, 1):
        limb("hook", (0.3 + side * 0.085, back - 0.07, 0.86), (0.3 + side * 0.085, back + 0.01, 0.855), 0.008, 0.008, white(), 6)
    scissors(0.3, 0.72, back - 0.045, 0.52, 34)
    box("ruler", (0.455, back - 0.012, 0.44), (0.505, back - 0.002, 0.9), white(), core=edge())
    for k in range(15):
        z = 0.46 + 0.03 * k
        box("mark", (0.505 - (0.026 if k % 5 == 0 else 0.015), back - 0.014, z), (0.503, back - 0.0125, z + 0.004), dark())
    board = 0.72
    box("board", (-0.53, back - 0.15, board - 0.022), (-0.02, back, board), white(), core=edge())
    for x in (-0.44, -0.11):
        sheet("bracket", [(x - 0.008, board - 0.09), (x + 0.008, board - 0.09), (x + 0.008, board - 0.0225), (x - 0.008, board - 0.0225)], back - 0.09, back, white())
    for x, r, high in ((-0.46, 0.045, 0.12), (-0.345, 0.052, 0.095), (-0.225, 0.045, 0.13), (-0.1, 0.05, 0.1)):
        spool(x, back - 0.075, board + 0.0005, r, high, 7)
    # on the bench: the spool in use, whose thread leads over the edge and out of the box
    spool(-0.43, 0.42, top + 0.0005, 0.06, 0.12, 8)
    # and the ruby, on a cushion of folded card
    gem, r = Vector((0.425, 0.4, top + 0.115)), 0.068
    skin("stand", [[(gem.x + math.cos(a) * q, gem.y + math.sin(a) * q, top + h) for a in (math.tau * k / 8 for k in range(8))] for q, h in ((0.085, 0.001), (0.055, 0.03), (0.075, 0.05), (0.03, 0.042))], white(), caps=True)
    tips, front = [gem + Vector((0, 0, r * 1.2)), gem - Vector((0, 0, r * 1.2))], [gem + Vector(p) * r for p in ((-1, 0, 0), (0, -0.8, 0), (1, 0, 0), (0, 0.8, 0))]
    for tip, shine in zip(tips, ((0.85, 0.34, 0.2, 0.2), (0.45, 0.14, 0.1, 0.1))):
        for k, glow in enumerate(shine):
            poly("ruby", [tip, front[k], front[(k + 1) % 4]], [(0, 1, 2)], paper("#e0204c", f"ruby {glow}", glow=glow))
    lamp(gem + Vector((0.02, 0.1, -0.02)), RUBY, 1.6, 0.03)
    # the lamp stands behind the bird and leans over it
    foot = Vector((-0.27, 0.6, top))
    cone("lamp foot", foot, 0.065, 0.05, 0.018, white(), 10)
    knee, neck = foot + Vector((-0.07, 0, 0.2)), foot + Vector((0.06, -0.06, 0.4))
    limb("lamp arm", foot + Vector((0, 0, 0.012)), knee, 0.009, 0.009, white(), 6)
    limb("lamp arm", knee, neck, 0.009, 0.009, white(), 6)
    way = Vector((0.5, -0.12, -0.8)).normalized()
    shade = limb("lamp shade", neck - way * 0.03, neck + way * 0.12, 0.035, 0.1, white(), 10, caps=False)
    limb("bulb", neck + way * 0.05, neck + way * 0.1, 0.026, 0.036, paper(MORNING, "bulb", glow=5.0), 8)
    beam(neck + way * 0.11, Vector((0.04, 0.38, top)), MORNING, 26, 84, 0.03)
    lamp(neck + way * 0.13, EVENING, 1.6, 0.03)
    bird((0.05, 0.37, top + 0.001), 0.66, t)
    thread(soft([(-0.385, 0.4, top + 0.07), (-0.345, 0.34, top + 0.012), (-0.2, 0.31, top + 0.006), (-0.1, 0.26, top + 0.006), (0.05, 0.19, top + 0.006), (0.09, 0.182, top - 0.03), (0.12, 0.17, 0.16), (0.2, 0.12, FLOOR), (0.38, 0.09, FLOOR), (0.47, 0.03, FLOOR), (0.48, -0.006, FLOOR + 0.002), (0.483, -0.0075, -0.02)]))


ALL = [name for name, value in list(globals().items()) if inspect.isfunction(value) and value.__module__ == __name__ and list(inspect.signature(value).parameters) == ["t"]]

if __name__ == "__main__":
    print(" ".join(ALL), file=sys.stdout)
