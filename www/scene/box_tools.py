"""Tools for the little rooms (boxes.py) that go beyond folding and cutting (paper.py): light, glass, shapes with holes in
them, and the red thread.
"""

import math
from pathlib import Path

import bpy  # first: it brings bmesh and mathutils
import bmesh
from mathutils import Matrix, Vector

from paper import box, dark, from_bmesh, group, paper, poly, sheet, srgb, tube
from things import rounded

GAME = Path(__file__).resolve().parent / "game.webp"
FLOOR = 0.026
# the only colours there are
EVENING, RUBY, MOON, MORNING, PAGE = COLOURS = ("#ff9a5c", "#ff2a4c", "#f8c878", "#ffe2b8", "#dfe8ff")


def mix(a, b, t):
    return a + (b - a) * t


def step(t, start, end):
    """How far a part of the movement is that lasts from `start` to `end`. It goes a little beyond when the whole does."""
    return min(max((t - start) / (end - start), 0.0), 1.0) + max(t - 1.0, 0.0)


def lamp(at, colour, power, size=0.06):
    """The light in the room: a soft point nobody sees. Hide it behind or inside the thing it seems to come from."""
    data = bpy.data.lights.new("lamp", "POINT")
    data.color, data.energy, data.shadow_soft_size = srgb(colour), power, size
    obj = bpy.data.objects.new("lamp", data)
    obj.location = at
    bpy.context.scene.collection.objects.link(obj)
    return obj


def lit(name, colour, power, seen=2.4, towards=(-0.75, -0.35, 0.56)):
    """Paper with a light behind it. It lights the room with `power` and looks as bright as `seen`, most of all on the folds that
    face `towards`."""
    material = paper("#ebe6dd", name)
    nodes, links = material.node_tree.nodes, material.node_tree.links
    shine = nodes["Principled BSDF"]
    shine.inputs["Emission Color"].default_value = (*srgb(colour), 1)
    ray, how, side, way, fold, switch = (nodes.new(f"ShaderNode{kind}") for kind in ("LightPath", "Mix", "NewGeometry", "VectorMath", "MapRange", "Math"))
    way.operation, way.inputs[1].default_value = "DOT_PRODUCT", towards
    fold.inputs["From Min"].default_value, fold.inputs["To Min"].default_value, fold.inputs["To Max"].default_value = -1.0, seen * 0.3, seen * 1.25
    links.new(side.outputs["Normal"], way.inputs[0])
    links.new(way.outputs["Value"], fold.inputs["Value"])
    how.inputs["A"].default_value = power
    links.new(fold.outputs["Result"], how.inputs["B"])
    links.new(ray.outputs["Is Camera Ray"], how.inputs["Factor"])
    switch.name, switch.operation = "switch", "MULTIPLY"
    links.new(how.outputs["Result"], switch.inputs[0])
    links.new(switch.outputs[0], shine.inputs["Emission Strength"])
    material["glow"] = power
    return material


def glass(centre, width, height, shows=EVENING, power=9.0, seen=2.4, part=(0.0, 0.0, 1.0, 1.0)):
    """A lit screen that faces the visitor. It shows the game or another picture (a file, and `part` of it: left, bottom, right,
    top), or one plain colour, and lights the room with `power`; `seen` is how bright it looks itself."""
    x, y, z = centre
    w, h = width / 2, height / 2
    mesh = bpy.data.meshes.new("glass")
    mesh.from_pydata([(x - w, y, z - h), (x + w, y, z - h), (x + w, y, z + h), (x - w, y, z + h)], [], [(0, 1, 2, 3)])
    uv = mesh.uv_layers.new(name="UVMap")
    left, low, right, top = part
    for loop, corner in zip(uv.data, ((left, low), (right, low), (right, top), (left, top))):
        loop.uv = corner
    material = bpy.data.materials.new("glass")
    material.use_nodes = True
    nodes, links = material.node_tree.nodes, material.node_tree.links
    nodes.clear()
    out, shine = nodes.new("ShaderNodeOutputMaterial"), nodes.new("ShaderNodeBsdfPrincipled")
    shine.inputs["Base Color"].default_value = (0.004, 0.004, 0.006, 1)
    shine.inputs["Roughness"].default_value = 0.35
    links.new(shine.outputs[0], out.inputs[0])
    if shows == "game" or isinstance(shows, Path):
        picture = nodes.new("ShaderNodeTexImage")
        picture.image = bpy.data.images.load(str(GAME if shows == "game" else shows), check_existing=True)
        links.new(picture.outputs[0], shine.inputs["Emission Color"])
    else:
        shine.inputs["Emission Color"].default_value = (*srgb(shows), 1)
    # it lights the room more than it dazzles
    ray, how = nodes.new("ShaderNodeLightPath"), nodes.new("ShaderNodeMix")
    how.inputs["A"].default_value, how.inputs["B"].default_value = power, seen
    links.new(ray.outputs["Is Camera Ray"], how.inputs["Factor"])
    switch = nodes.new("ShaderNodeMath")
    switch.name, switch.operation = "switch", "MULTIPLY"
    links.new(how.outputs["Result"], switch.inputs[0])
    switch.inputs[1].default_value = 1.0
    links.new(switch.outputs[0], shine.inputs["Emission Strength"])
    material["glow"] = power
    mesh.materials.append(material)
    obj = bpy.data.objects.new("glass", mesh)
    bpy.context.scene.collection.objects.link(obj)
    return obj


def shift(objects, by):
    """Moves finished meshes and lamps."""
    for obj in objects:
        if obj.type == "MESH":
            obj.data.transform(Matrix.Translation(by))
        else:
            obj.location += Vector(by)
    return objects


def spin(objects, pivot, angle, axis="Y"):
    """Turns finished meshes about a point: "Y" tips them to the side, "X" leans them back, "Z" turns them round."""
    pivot = Vector(pivot)
    m = Matrix.Translation(pivot) @ Matrix.Rotation(angle, 4, axis) @ Matrix.Translation(-pivot)
    for obj in objects:
        if obj.type == "MESH":
            obj.data.transform(m)
        else:
            obj.location = m @ obj.location
    return objects


def circle(x, z, r, sides=12, turn=0.0):
    """The outline of a round piece, as (x, z) pairs."""
    return [(x + math.cos(turn + math.tau * k / sides) * r, z + math.sin(turn + math.tau * k / sides) * r) for k in range(sides)]


def inset(outline, by):
    """The same outline, `by` further in."""
    n = len(outline)
    turn = 1 if sum(a[0] * b[1] - b[0] * a[1] for a, b in zip(outline, outline[1:] + outline[:1])) > 0 else -1
    out = []
    for i, (x, z) in enumerate(outline):
        (ax, az), (bx, bz) = outline[i - 1], outline[(i + 1) % n]
        a, b = Vector((az - z, x - ax)).normalized() * turn, Vector((z - bz, bx - x)).normalized() * turn
        both = (a + b) / max(0.3, 1 + a.dot(b))
        out.append((x + both.x * by, z + both.y * by))
    return out


def raised(name, outline, y0, y1, rim, material, deep=None):
    """A piece of card from y0 to y1 whose front is folded back along its rim."""
    n, back = len(outline), y0 + (deep or rim)
    verts = [(x, y0, z) for x, z in inset(outline, rim)] + [(x, back, z) for x, z in outline] + [(x, y1, z) for x, z in outline]
    faces = [tuple(range(n)), tuple(range(2 * n, 3 * n))]
    faces += [(k * n + i, k * n + (i + 1) % n, (k + 1) * n + (i + 1) % n, (k + 1) * n + i) for k in (0, 1) for i in range(n)]
    return poly(name, verts, faces, material)


def pierced(name, outline, holes, y0, y1, material, core=None):
    """A flat shape like `sheet`, with holes cut out of it (each a list of x, z)."""
    bm = bmesh.new()
    cuts = []
    for loop in (outline, *holes):
        ring = [bm.verts.new((x, y0, z)) for x, z in loop]
        cuts += [bm.edges.new(pair) for pair in zip(ring, ring[1:] + ring[:1])]
    bmesh.ops.triangle_fill(bm, use_beauty=True, edges=cuts, normal=(0, -1, 0))
    made = bmesh.ops.extrude_face_region(bm, geom=bm.faces[:])
    bmesh.ops.translate(bm, verts=[v for v in made["geom"] if isinstance(v, bmesh.types.BMVert)], vec=(0, y1 - y0, 0))
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    for f in bm.faces:
        f.normal_update()
        f.material_index = int(core is not None and f.normal.y < -0.95)
    return from_bmesh(name, bm, material, core)


def skin(name, rings, material, caps=False):
    """Flat faces that join rings of corners, one behind the other; `caps` closes both ends."""
    n = len(rings[0])
    faces = [(r * n + k, r * n + (k + 1) % n, (r + 1) * n + (k + 1) % n, (r + 1) * n + k) for r in range(len(rings) - 1) for k in range(n)]
    ends = [tuple(range(n)), tuple(range((len(rings) - 1) * n, len(rings) * n))] if caps else []
    return poly(name, [corner for ring in rings for corner in ring], faces + ends, material)


def strip(name, way, thick, y0, y1, material, core=None):
    """A strip of card that stands on its edge and is folded along a way (a list of x, z)."""
    way = [Vector(p) for p in way]
    over, under = [], []
    for i, at in enumerate(way):
        a = (at - way[i - 1]).normalized() if i else (way[1] - at).normalized()
        b = (way[i + 1] - at).normalized() if i + 1 < len(way) else a
        up = Vector((-a.y - b.y, a.x + b.x)).normalized()
        up *= thick / 2 / max(0.3, up.dot(Vector((-a.y, a.x))))
        over.append(tuple(at + up))
        under.append(tuple(at - up))
    return sheet(name, over + under[::-1], y0, y1, material, core)


def hoop(name, centre, radius, wide, thick, material, sides=20, ridge=0.0):
    """A strip of card folded into a ring that faces the visitor; `ridge` is how far the fold along its middle stands out."""
    x, y, z = centre
    section = [(-wide / 2, 0), (0, ridge), (wide / 2, 0), (wide / 2, -thick), (0, ridge - thick), (-wide / 2, -thick)]
    turns = [math.tau * (k + 0.5) / sides for k in range(sides)]
    verts = [(x + (radius + dr) * math.cos(a), y + dy, z + (radius + dr) * math.sin(a)) for a in turns for dy, dr in section]
    faces = [(6 * k + i, 6 * k + (i + 1) % 6, 6 * ((k + 1) % sides) + (i + 1) % 6, 6 * ((k + 1) % sides) + i) for k in range(sides) for i in range(6)]
    return poly(name, verts, faces, material)


def flat(name, corners, material, thick=0.008):
    """A flat piece of card that lies anywhere in the room: the corners of the side one sees; its thickness is behind them."""
    corners = [Vector(c) for c in corners]
    n = len(corners)
    normal = sum((a.cross(b) for a, b in zip(corners, corners[1:] + corners[:1])), Vector()).normalized()
    back = normal * (thick if normal.dot(Vector((0, 1, -0.25))) > 0 else -thick)
    sides = [(k, (k + 1) % n, (k + 1) % n + n, k + n) for k in range(n)]
    return poly(name, [*corners, *(c + back for c in corners)], [tuple(range(n)), tuple(range(n, 2 * n)), *sides], material)


def bow(points, count=16):
    """A soft curve from the first point to the last; the points between draw it towards them."""
    way = []
    for k in range(count + 1):
        left = [Vector(p) for p in points]
        while len(left) > 1:
            left = [a.lerp(b, k / count) for a, b in zip(left, left[1:])]
        way.append(left[0])
    return way


def soft(points):
    """A way that runs softly through some points. It doesn't sink into the floor."""
    p = [Vector(q) for q in points]
    p = [2 * p[0] - p[1], *p, 2 * p[-1] - p[-2]]
    way = []
    for a, b, c, d in zip(p, p[1:], p[2:], p[3:]):
        for k in range(8):
            u = k / 8
            way.append(0.5 * (2 * b + (c - a) * u + (2 * a - 5 * b + 4 * c - d) * u * u + (3 * b - a - 3 * c + d) * u * u * u))
    way.append(p[-2])
    for q in way:
        q.z = max(q.z, FLOOR + 0.005) if q.y > 0 else q.z
    return way


def thread(way, thick=0.005):
    """The site's red thread, laid along a way."""
    return tube("thread", way, [thick] * len(way), 6, paper("#c4213c", "thread"))


def monitor(centre, width, height, shows="game", power=6.0, seen=2.4, part=(0.0, 0.0, 1.0, 1.0), rim=0.012):
    """A lit glass in its dark frame."""
    x, y, z = centre
    with group() as made:
        sheet("frame", [(x + a, z + b) for a, b in rounded(width / 2 + rim, height / 2 + rim, rim * 1.4)], y, y + 0.022, dark())
        glass((x, y - 0.001, z), width, height, shows, power, seen, part)
    return made.objects


def tower(x, y, z, wide=0.25, high=0.44, deep=0.2, power=4.0):
    """The PC as one looks into its side window: a dark case, and in its folds the ruby that shines."""
    case, thin, rim = dark(), 0.014, 0.028
    x0, x1, y0, y1, low, top = x - wide / 2, x + wide / 2, y - deep / 2, y + deep / 2, z + high * 0.25, z + high - rim
    with group() as made:
        pierced("case side", [(x0, z), (x1, z), (x1, z + high), (x0, z + high)], [[(x0 + rim, low), (x1 - rim, low), (x1 - rim, top), (x0 + rim, top)]], y0, y0 + thin, case)
        for a, b in (((x0, y0 + thin, z), (x0 + thin, y1, z + high)), ((x1 - thin, y0 + thin, z), (x1, y1, z + high)), ((x0 + thin, y1 - thin, z), (x1 - thin, y1, z + high)),
                     ((x0 + thin, y0 + thin, z + high - thin), (x1 - thin, y1 - thin, z + high)), ((x0 + thin, y0 + thin, low - thin - 0.004), (x1 - thin, y1 - thin, low - 0.004))):
            box("case", a, b, case)
        # the inside is folded towards the ruby, so that its light finds facets
        middle, r = (low + top) / 2, (wide - 2 * rim) * 0.36
        rims = [(x0 + thin, low - 0.003), (x1 - thin, low - 0.003), (x1 - thin, z + high - thin), (x0 + thin, z + high - thin)]
        half = [((a[0] + b[0]) / 2, (a[1] + b[1]) / 2) for a, b in zip(rims, rims[1:] + rims[:1])]
        ring = [(a, y0 + 0.05 + 0.05 * k, b) for pair in zip(rims, half) for k, (a, b) in enumerate(pair)]
        poly("case folds", [(x, y1 - thin - 0.006, middle), *ring], [(0, 1 + k, 1 + (k + 1) % 8) for k in range(8)], paper("#3a3448"))
        # every fold of the ruby shines a little differently
        tips, front = [(x, y, middle + r * 1.25), (x, y, middle - r * 1.25)], [(x - r, y, middle), (x, y - r * 0.8, middle), (x + r, y, middle), (x, y + r * 0.8, middle)]
        for tip, shine in zip(tips, ((1.25, 0.5, 0.3, 0.3), (0.7, 0.22, 0.2, 0.2))):
            for k, glow in enumerate(shine):
                poly("ruby", [tip, front[k], front[(k + 1) % 4]], [(0, 1, 2)], paper("#e0204c", f"ruby {glow}", glow=glow))
        lamp((x, y0 - 0.012, middle), RUBY, power, 0.03)
    return made.objects
