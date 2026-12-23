"""The people in the paper world, and their cat: seen from behind or over the shoulder, folded from strips and rings
of the same white paper as everything else."""

import math
from contextlib import nullcontext

import bmesh
from mathutils import Matrix, Vector
from mathutils.bvhtree import BVHTree

from paper import RNG, ball, dark, from_bmesh, grey, group, joined, limb, move, moving, poly, tube, white


def strips(name, roots, material):
    """Hair and fringes: narrow strips with a fold along the middle. Each root is (top, tip, half width, out)."""
    bm = bmesh.new()
    for top, tip, wide, out in roots:
        along = (tip - top).normalized()
        side = along.cross(out).normalized() * wide
        ridge = out.normalized() * wide * 0.55
        middle = top.lerp(tip, 0.45) + out.normalized() * (tip - top).length * 0.12
        a, b = bm.verts.new(top - side * 0.55), bm.verts.new(top + side * 0.55)
        c, d = bm.verts.new(middle - side), bm.verts.new(middle + side)
        m0, m1, t = bm.verts.new(top + ridge * 0.6), bm.verts.new(middle + ridge), bm.verts.new(tip)
        for face in ((a, m0, m1, c), (m0, b, d, m1), (c, m1, t), (m1, d, t)):
            bm.faces.new(face)
    return from_bmesh(name, bm, material)


def on_head(head, size, turn, rise, lift=1.0):
    """A point on the skull: `turn` 0 is the back of the head, `rise` runs from -90 (chin) to 90 degrees (crown)."""
    a, b = math.radians(turn), math.radians(rise)
    way = Vector((math.sin(a) * math.cos(b), -math.cos(a) * math.cos(b), math.sin(b)))
    return head + Vector((way.x * size[0], way.y * size[1], way.z * size[2])) * lift, way


def hair(head, size, style):
    material = grey()
    curls = style == "curls"
    with group() as made:
        ball("hair base", head + Vector((0, -0.006, 0.008)), 1.0, material, 2, tuple(s * (1.09 if curls else 1.035) for s in size), below=-0.28, front=0.45)
        for i in range(118 if curls else 0):  # wound round the head from the top like the seeds of a sunflower: close everywhere
            turn = (i * 137.508 + 180) % 360 - 180 + RNG.uniform(-5, 5)
            if abs(turn) < 118:
                at, _ = on_head(head, size, turn, math.degrees(math.asin(0.98 - 1.23 * i / 117)) + RNG.uniform(-3, 3), 1.12)
                ball("curl", at, RNG.uniform(0.026, 0.036), material, 1, jitter=0.12)
    if curls:
        joined(made.objects)
        return
    # combed up into a knot, row by row: rise of the root, how far the strip reaches, half width, how many go round, from which turn on
    rows = ((-8, 0.05, 0.02, 9, 80), (14, 0.06, 0.024, 11, 100), (36, 0.06, 0.026, 11, 112))
    roots = []
    for row, (rise, reach, wide, count, span) in enumerate(rows):
        for i in range(count):
            turn = -span + 2 * span * i / (count - 1) + RNG.uniform(-5, 5) + (span / count if row % 2 else 0)
            start, way = on_head(head, size, turn, rise + RNG.uniform(-3, 3), 1.05)
            up = Vector((0, 0, 1)) - way * way.z
            tip = start + up.normalized() * reach * RNG.uniform(0.88, 1.12)
            off = tip - head
            k = math.sqrt((off.x / size[0]) ** 2 + (off.y / size[1]) ** 2 + (off.z / size[2]) ** 2)
            tip = head + off * (RNG.uniform(1.07, 1.15) / k)
            roots.append((start, tip, wide * RNG.uniform(0.9, 1.1), way))
    strips("hair", roots, material)
    if style == "bun":
        knot = head + Vector((0, -size[1] * 0.62, size[2] * 0.98))
        ball("bun", knot, 0.05, material, 2, (1.05, 1, 0.92), 0.05)
        strips("bun strips", [(knot + Vector((math.sin(a) * 0.012, -0.02, 0.048)), knot + Vector((math.sin(a) * 0.05, -math.cos(a) * 0.05, -0.02)), 0.018, Vector((math.sin(a), -math.cos(a), 0.4))) for a in (-1.2, -0.4, 0.4, 1.2)], material)
    if style == "tail":
        knot = head + Vector((0, -size[1] * 1.02, size[2] * 0.36))
        ball("band", knot, 0.024, white(), 1)
        strips("tail", [(knot + Vector((i * 0.007, -0.012, 0.008)), knot + Vector((i * 0.022, -0.045 - 0.012 * (i % 2), -0.27 - 0.02 * (i % 3))), 0.024, Vector((i * 0.3, -1, 0.1))) for i in range(-2, 3)], material)


def hand(at, towards, side, skin, thumb, fingers, types):
    """A hand that holds something: a folded palm, four fingers in one piece and a thumb. `fingers` leads them round what
    is held: a point beside it and one behind it. A thumb on a stick can steer, and the fingers of a hand that `types` can press."""
    at, towards = Vector(at), Vector(towards).normalized()
    up = Vector((0, 0, 1))
    across = towards.cross(up).normalized() * side
    which = "left" if side < 0 else "right"
    palm = [at - towards * 0.055, at - towards * 0.02, at + towards * 0.03]
    tube("palm", palm, [(0.024, 0.017), (0.036, 0.02), (0.034, 0.017)], 6, skin, across)
    knuckle = at + towards * 0.03
    way = fingers or (knuckle + (towards * 0.5 - across * 0.45) * 0.055, knuckle + (towards * 0.1 - across) * 0.075)
    with moving(f"{which} fingers", at + towards * 0.02) if types else nullcontext():
        tube("fingers", [knuckle - towards * (0.012 if types else 0), *way], [(0.03, 0.014), (0.028, 0.012), (0.022, 0.009)], 6, skin, up)
    root = at - towards * 0.02 + up * 0.008
    if thumb:
        tip = Vector(thumb) + Vector((0, -0.007, 0))
        with moving(f"{which} thumb", root):
            tube("thumb", [root, root.lerp(tip, 0.5) + up * 0.012 - Vector((0, 0.008, 0)), tip], [0.013, 0.012, 0.0085], 6, skin)
    else:
        tube("thumb", [root, at + towards * 0.022 - across * 0.02 + up * 0.03, at + towards * 0.05 - across * 0.036 + up * 0.03], [0.013, 0.012, 0.008], 5, skin)


def person(x, y, seat, *, style, lean=0.12, reach=0.36, hands=0.30, apart=0.10, wear="hood", knees=0.46, feet=-0.42, aim=None, thumbs=None, fingers=None, types=False):
    """Somebody who sits with the back to the viewer.

    `lean` pushes the shoulders back into a sofa, `reach`, `hands` and `apart` place the hands in front of the
    body, `aim` is what the hands point at, `thumbs` where the thumbs rest and `fingers` the way of the fingers (both
    from the seat, mirrored), `feet` is how far they hang below the seat (0: legs stretched out). With `types` the fingers
    can press keys.
    """
    cloth, trousers, card = white(), white(), white()
    hip = Vector((x, y, seat + 0.09))

    def spine(z):
        k = z / 0.6
        return hip + Vector((0, -lean * k * k * 0.75 - lean * 0.25 * k, z))

    with group() as body:
        rings = [(0.0, 0.168, 0.118), (0.07, 0.172, 0.12), (0.15, 0.158, 0.11), (0.24, 0.158, 0.108), (0.33, 0.172, 0.112), (0.41, 0.186, 0.113),
                 (0.475, 0.19, 0.106), (0.525, 0.166, 0.092), (0.558, 0.118, 0.078), (0.58, 0.074, 0.066)]
        tube("torso", [spine(z) for z, *_ in rings], [(a, b) for _, a, b in rings], 12, cloth, Vector((1, 0, 0)))
        neck = spine(0.585)
        head = neck + Vector((0, 0.02, 0.158))
        size = (0.092, 0.109, 0.122)
        tube("neck", [neck + Vector((0, 0, -0.02)), neck + Vector((0, 0.004, 0.04)), head + Vector((0, 0.0, -0.08))], [0.055, 0.05, 0.055], 8, card)
        if wear == "hood":
            around = [math.radians(a) for a in range(-128, 129, 32)]
            tube("hood", [neck + Vector((math.sin(a) * 0.098, -math.cos(a) * 0.088 - 0.006, -0.012 - 0.022 * math.cos(a))) for a in around],
                 [0.02, 0.034, 0.044, 0.05, 0.053, 0.05, 0.044, 0.034, 0.02], 6, cloth)
        else:
            for half in (0, 1):  # a ring out of two bows, whose ends reach into each other
                bow = [math.pi * half + math.pi * (i / 6 * 1.1 - 0.05) for i in range(7)]
                tube("collar", [neck + Vector((math.sin(a) * 0.064, -math.cos(a) * 0.057, -0.004)) for a in bow], [0.013] * 7, 4, cloth)
        shoulders = spine(0.5)
        for side in (-1, 1):
            shoulder = shoulders + Vector((side * 0.156, 0.0, -0.022))
            goal = Vector((x + side * apart, y + reach, seat + hands))
            span = goal - shoulder
            bend = Vector((side * 0.075, -0.03, -0.17)) * max(0.25, 1.15 - span.length)
            elbow = shoulder + span * 0.47 + bend * 1.05
            wrist = goal - (goal - elbow).normalized() * 0.055
            half = shoulder.lerp(elbow, 0.5) + Vector((side * 0.012, -0.004, 0.004))
            low = elbow.lerp(wrist, 0.5) + Vector((side * 0.004, 0, -0.006))
            cuff = elbow.lerp(wrist, 0.93)
            tube("sleeve", [shoulder + Vector((-side * 0.05, 0, 0.024)), shoulder + Vector((side * 0.012, 0, -0.012)), half, elbow, low, cuff], [0.034, 0.058, 0.056, 0.049, 0.044, 0.038], 8, cloth)
            tube("cuff", [elbow.lerp(wrist, 0.86), elbow.lerp(wrist, 1.02)], [0.043, 0.04], 8, cloth)
            pointing = (Vector(aim) - goal) if aim else (goal - elbow) * Vector((0.4, 1, 0.6))
            there = lambda p: Vector((x + side * p[0], y + p[1], seat + p[2]))
            hand(goal, pointing, side, card, there(thumbs) if thumbs else None, [there(p) for p in fingers] if fingers else None, types)
            hip_side = hip + Vector((side * 0.088, 0.02, -0.01))
            knee = Vector((x + side * 0.125, y + knees, seat + 0.085))
            foot = Vector((x + side * 0.13, y + knees + 0.05, seat + feet + 0.06))
            tube("upper leg", [hip_side, hip_side.lerp(knee, 0.5) + Vector((side * 0.008, 0, 0.008)), knee], [0.088, 0.08, 0.064], 8, trousers)
            if feet < -0.1:
                tube("lower leg", [knee + Vector((0, 0.012, 0.012)), knee.lerp(foot, 0.4) + Vector((0, -0.012, 0)), foot], [0.064, 0.058, 0.042], 8, trousers)
                tube("shoe", [foot + Vector((0, -0.05, -0.03)), foot + Vector((0, 0.03, -0.028)), foot + Vector((0, 0.13, -0.036)), foot + Vector((0, 0.17, -0.044))], [(0.036, 0.03), (0.046, 0.038), (0.044, 0.026), (0.03, 0.014)], 7, card)
    joined([o for o in body.objects if not o["joint"]])
    with moving("head", neck + Vector((0, 0.004, 0.05))):
        with group() as skull:
            ball("head", head, 1.0, card, 2, size)
            for side in (-1, 1):
                ball("ear", head + Vector((side * 0.094, 0.006, -0.008)), 0.023, card, 1, (0.5, 1, 1.35))
        joined(skull.objects)
        hair(head, size, style)


def laid(obj, middle, way):
    """Where a line from the middle of a folded shape comes out of it, and the direction the paper faces there."""
    tree = BVHTree.FromPolygons([v.co for v in obj.data.vertices], [tuple(p.vertices) for p in obj.data.polygons])
    way = way.normalized()
    at, normal, _, _ = tree.ray_cast(middle + way, -way)
    return at, normal if normal.dot(way) > 0 else -normal


def cat(x, y, z, turn=0.0, size=1.0, look=0.0):
    """The cat sits with folded paws and watches the screen; `look` turns its head. Head, ears and tail can move."""
    fur, black = grey(), dark()
    head = Vector((look * 0.02, 0.035, 0.375))
    joints = []
    with group() as whole:
        with group() as made:
            body = [(0, -0.10, 0.035), (0, -0.10, 0.10), (0, -0.065, 0.19), (0, -0.015, 0.27), (0, 0.02, 0.315)]
            tube("cat body", body, [(0.105, 0.11), (0.118, 0.12), (0.1, 0.105), (0.074, 0.075), (0.05, 0.05)], 9, fur, Vector((1, 0, 0)))
            for side in (-1, 1):
                limb("cat paw", (side * 0.03, -0.012, 0.25), (side * 0.036, 0.052, 0.012), 0.032, 0.024, fur, 6)
                ball("cat haunch", (side * 0.078, -0.055, 0.062), 0.062, fur, 1, (0.8, 1.25, 1))
            ball("cat chest", (0, 0.0, 0.225), 0.07, fur, 1, (0.95, 0.85, 1.3))
        joined(made.objects)
        with group() as skull:
            with moving("cat head", head - Vector((0, 0.012, 0.03)), -look) as joint:
                joints.append(joint)
                with group() as made:
                    ball("cat head", head, 0.074, fur, 1, (1.16, 0.94, 0.88))
                    ball("cat snout", head + Vector((0, 0.05, -0.024)), 0.031, fur, 1, (1.25, 0.86, 0.72))
                face = joined(made.objects)
                for side in (-1, 1):  # eyes and nose are cut from the dark card of the devices
                    at, out = laid(face, head, Vector((side * 0.5, 0.86, 0.1)))
                    right = Vector((0, 0, 1)).cross(out).normalized()
                    up = out.cross(right)
                    almond = ((-0.0135, -0.0015), (-0.006, 0.0072), (0.006, 0.0078), (0.0135, 0.0015), (0.006, -0.0072), (-0.006, -0.0078))
                    poly("cat eye", [at + out * 0.0007 + right * a + up * (b - side * a * 0.12) for a, b in almond], [(0, 1, 2, 3, 4, 5)], black)
                limb("cat nose", head + Vector((0, 0.066, -0.0155)), head + Vector((0, 0.0782, -0.0165)), 0.0085, 0.006, black, 3)
            for side, which in ((-1, "left"), (1, "right")):
                ear = head + Vector((side * 0.05, -0.004, 0.04))
                with moving(f"cat's {which} ear", ear, -look) as joint:
                    joints.append(joint)
                    poly("cat ear", [ear + Vector((-0.03, 0, -0.012)), ear + Vector((0.03, 0, -0.012 - 0.008 * (side > 0))), ear + Vector((side * 0.016, -0.004, 0.06)), ear + Vector((0, 0.028, -0.006))], [(0, 1, 2), (0, 2, 3), (1, 3, 2), (0, 3, 1)], fur)
        move(skull.objects, about=head, turn=-look)
        for joint in joints:
            joint["at"] = head + Matrix.Rotation(-look, 3, "Z") @ (joint["at"] - head)
        path = [Vector(p) for p in ((0.05, -0.17, 0.03), (0.13, -0.235, 0.024), (0.215, -0.2, 0.024), (0.25, -0.115, 0.026), (0.225, -0.05, 0.03))]
        with moving("cat tail", path[0]) as joint:
            joints.append(joint)
            tube("cat tail", path, [0.027, 0.027, 0.026, 0.023, 0.012], 6, fur)
    for joint in joints:
        joint["at"] = Vector((x, y, z)) + Matrix.Rotation(turn, 3, "Z") @ (joint["at"] * size)
        joint["faces"] += turn
    move(whole.objects, scale=size, turn=turn)
    return move(whole.objects, by=(x, y, z))


def sleeping_cat(x, y, z, turn=0.0):
    """The cat in the morning, rolled up."""
    fur = grey()
    with group() as made:
        ring = [Vector((math.cos(a) * 0.105, math.sin(a) * 0.09, 0.075)) for a in [math.tau * k / 14 for k in range(1, 13)]]
        tube("cat body", ring, [0.045, 0.066, 0.078, 0.085, 0.088, 0.088, 0.086, 0.08, 0.072, 0.062, 0.052, 0.045], 8, fur, Vector((0, 0, 1)))
        head = Vector((0.085, -0.075, 0.09))
        ball("cat head", head, 0.066, fur, 1, (1.08, 0.94, 0.86))
        for side in (-1, 1):
            ear = head + Vector((side * 0.04, 0.002, 0.036))
            poly("cat ear", [ear + Vector((-0.026, 0, 0)), ear + Vector((0.026, 0, 0)), ear + Vector((side * 0.012, 0.006, 0.058)), ear + Vector((0, 0.026, 0.004))], [(0, 1, 2), (0, 2, 3), (1, 3, 2), (0, 3, 1)], fur)
        tail = [Vector((math.cos(a) * 0.19, math.sin(a) * 0.17, 0.028)) for a in [math.radians(k) for k in range(30, -100, -26)]]
        tube("cat tail", tail, [0.03, 0.029, 0.027, 0.024, 0.014], 6, fur)
    whole = [joined(made.objects)]
    move(whole, turn=turn)
    return move(whole, by=(x, y, z))
