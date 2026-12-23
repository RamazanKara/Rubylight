"""Folding and cutting tools for the paper world: every shape on rubylight.de's stage is made with these.

Everything is folded from the same white paper. Colour comes only from light: the game on a screen, the ruby
in the PC, the moon and, at the end of the page, the morning. Only glass, devices and hair are darker card.

Coordinates are metres. X runs to the right, Y away from the viewer, Z up. The house is cut open at y = 0,
so a room is seen from the front and everybody in it faces away from the viewer, towards a screen that
faces the viewer. Each object carries four custom properties the exporter reads: `room` (whose screen
lights it), `role` ("still" for the baked world, or the name of a screen or the ruby), `part` and `joint`.
"""

import math
import random

import bpy  # first: it brings bmesh and mathutils
import bmesh
from mathutils import Matrix, Vector

RNG = random.Random(7)
_materials = {}


def srgb(hexa):
    """A linear RGB triple from '#rrggbb'."""
    value = [int(hexa[i : i + 2], 16) / 255 for i in (1, 3, 5)]
    return tuple(c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4 for c in value)


def paper(hexa, name=None, glow=0.0):
    """A matte paper material of one colour; `glow` makes it a light source of that colour."""
    key = name or f"paper{hexa}{glow or ''}"
    if key in _materials:
        return _materials[key]
    material = bpy.data.materials.new(key)
    material.use_nodes = True
    shader = material.node_tree.nodes["Principled BSDF"]
    shader.inputs["Base Color"].default_value = (*srgb(hexa), 1)
    shader.inputs["Roughness"].default_value = 0.95
    shader.inputs["Specular IOR Level"].default_value = 0.12
    if glow:
        shader.inputs["Emission Color"].default_value = (*srgb(hexa), 1)
        shader.inputs["Emission Strength"].default_value = glow
    material["hex"] = hexa
    material["glow"] = glow
    _materials[key] = material
    return material


def white():
    """The one paper, a touch lighter, darker, warmer or cooler from piece to piece."""
    light, warm = RNG.choice((-6, -3, 0, 2, 5)), RNG.choice((-2, 0, 2))
    return paper(f"#{236 + light + warm:02x}{231 + light:02x}{222 + light - warm:02x}")


def edge():
    """The cut edge of the card, where it is palest."""
    return paper("#fffaf0")


def grey():
    """Hair and fur: the same paper in grey."""
    return paper(RNG.choice(("#a9a5ae", "#b1adb6")))


def dark():
    """Devices and their glass."""
    return paper("#24202c")


class Kit:
    """Where new objects go, so that builders need not repeat it."""

    room = 0
    role = "still"
    part = "home"  # see place.PARTS
    joint = 0  # the number of the joint in `joints`, from 1; 0 stands still
    joints = []


def put(name, mesh, material, edge=None):
    """Links a mesh as an object of the current room; `edge` is the material of faces marked as cut edges."""
    mesh.materials.append(material)
    if edge is not None:
        mesh.materials.append(edge)
    obj = bpy.data.objects.new(name, mesh)
    obj["room"] = Kit.room
    obj["role"] = Kit.role
    obj["part"] = Kit.part
    obj["joint"] = Kit.joint
    bpy.context.scene.collection.objects.link(obj)
    return obj


def from_bmesh(name, bm, material, edge=None):
    mesh = bpy.data.meshes.new(name)
    bm.to_mesh(mesh)
    bm.free()
    return put(name, mesh, material, edge)


def poly(name, verts, faces, material):
    """A mesh from corner points and faces."""
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata([tuple(v) for v in verts], [], faces)
    mesh.validate()
    bm = bmesh.new()
    bm.from_mesh(mesh)
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    bm.to_mesh(mesh)
    bm.free()
    return put(name, mesh, material)


def box(name, lo, hi, material, bevel=0.0, core=None, turn=0.0, tilt=0.0):
    """A box between two corners. `core` paints the faces looking at the viewer as a cut edge."""
    bm = bmesh.new()
    bmesh.ops.create_cube(bm, size=1)
    size = Vector(hi) - Vector(lo)
    centre = (Vector(hi) + Vector(lo)) / 2
    for v in bm.verts:
        v.co = Vector((v.co.x * size.x, v.co.y * size.y, v.co.z * size.z))
    if bevel:
        bmesh.ops.bevel(bm, geom=bm.edges[:], offset=min(bevel, min(size) * 0.45), segments=1, affect="EDGES")
    if core:
        for f in bm.faces:
            f.normal_update()
            if f.normal.y < -0.95:
                f.material_index = 1
    spin = Matrix.Rotation(turn, 4, "Z") @ Matrix.Rotation(tilt, 4, "X")
    bmesh.ops.transform(bm, matrix=Matrix.Translation(centre) @ spin, verts=bm.verts)
    return from_bmesh(name, bm, material, core)


def sheet(name, outline, y0, y1, material, core=None):
    """A flat shape in the XZ plane (list of x, z) cut out of card that reaches from y0 to y1."""
    bm = bmesh.new()
    front = [bm.verts.new((x, y0, z)) for x, z in outline]
    face = bm.faces.new(front)
    bmesh.ops.recalc_face_normals(bm, faces=[face])
    if face.normal.y > 0:
        face.normal_flip()
    made = bmesh.ops.extrude_face_region(bm, geom=[face])
    back = [g for g in made["geom"] if isinstance(g, bmesh.types.BMVert)]
    bmesh.ops.translate(bm, verts=back, vec=(0, y1 - y0, 0))
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    if core:
        for f in bm.faces:
            f.normal_update()
            if f.normal.y < -0.95:
                f.material_index = 1
    bmesh.ops.triangulate(bm, faces=[f for f in bm.faces if len(f.verts) > 4])
    return from_bmesh(name, bm, material, core)


def slab(name, outline, z0, z1, material):
    """A flat shape in the XY plane (list of x, y), from z0 to z1."""
    bm = bmesh.new()
    base = [bm.verts.new((x, y, z0)) for x, y in outline]
    face = bm.faces.new(base)
    made = bmesh.ops.extrude_face_region(bm, geom=[face])
    top = [g for g in made["geom"] if isinstance(g, bmesh.types.BMVert)]
    bmesh.ops.translate(bm, verts=top, vec=(0, 0, z1 - z0))
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    bmesh.ops.triangulate(bm, faces=[f for f in bm.faces if len(f.verts) > 4])
    return from_bmesh(name, bm, material)


def wall(name, at, span, height, holes, material):
    """A wall with rectangular openings: it stands in the XZ plane between y=at[0] and at[1]. holes: (x0, z0, x1, z1)."""
    a_cuts = sorted({*span, *(h[0] for h in holes), *(h[2] for h in holes)})
    z_cuts = sorted({*height, *(h[1] for h in holes), *(h[3] for h in holes)})
    bm = bmesh.new()
    grid = {}

    def vert(a, z, side):
        key = (round(a, 4), round(z, 4), side)
        if key not in grid:
            grid[key] = bm.verts.new((a, at[side], z))
        return grid[key]

    def open_at(a, z):
        if not (span[0] < a < span[1] and height[0] < z < height[1]):
            return True
        return any(h[0] < a < h[2] and h[1] < z < h[3] for h in holes)

    for i in range(len(a_cuts) - 1):
        for j in range(len(z_cuts) - 1):
            a0, a1, z0, z1 = a_cuts[i], a_cuts[i + 1], z_cuts[j], z_cuts[j + 1]
            am, zm = (a0 + a1) / 2, (z0 + z1) / 2
            if open_at(am, zm):
                continue
            for side in (0, 1):
                bm.faces.new([vert(a0, z0, side), vert(a1, z0, side), vert(a1, z1, side), vert(a0, z1, side)])
            step = 1e-3
            if open_at(a0 - step, zm):
                bm.faces.new([vert(a0, z0, 0), vert(a0, z1, 0), vert(a0, z1, 1), vert(a0, z0, 1)])
            if open_at(a1 + step, zm):
                bm.faces.new([vert(a1, z0, 0), vert(a1, z1, 0), vert(a1, z1, 1), vert(a1, z0, 1)])
            if open_at(am, z0 - step):
                bm.faces.new([vert(a0, z0, 0), vert(a1, z0, 0), vert(a1, z0, 1), vert(a0, z0, 1)])
            if open_at(am, z1 + step):
                bm.faces.new([vert(a0, z1, 0), vert(a1, z1, 0), vert(a1, z1, 1), vert(a0, z1, 1)])
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    bmesh.ops.dissolve_limit(bm, angle_limit=0.01, verts=bm.verts, edges=bm.edges)
    bmesh.ops.triangulate(bm, faces=[f for f in bm.faces if len(f.verts) > 4])
    return from_bmesh(name, bm, material)


def limb(name, start, end, r0, r1, material, sides=5, caps=True):
    """A tapered tube between two points: legs, arms, poles, trunks."""
    start, end = Vector(start), Vector(end)
    along = end - start
    bm = bmesh.new()
    bmesh.ops.create_cone(bm, cap_ends=caps, cap_tris=False, segments=sides, radius1=r0, radius2=r1, depth=along.length)
    turn = along.to_track_quat("Z", "Y").to_matrix().to_4x4()
    bmesh.ops.transform(bm, matrix=Matrix.Translation((start + end) / 2) @ turn, verts=bm.verts)
    return from_bmesh(name, bm, material)


def cone(name, base, r0, r1, height, material, sides=6):
    base = Vector(base)
    return limb(name, base, base + Vector((0, 0, height)), r0, r1, material, sides)


def ball(name, centre, size, material, detail=1, squash=(1, 1, 1), jitter=0.0, below=None, front=None):
    """A crumpled paper ball: an icosphere with flat faces. `below` and `front` cut it off there (in radii)."""
    bm = bmesh.new()
    bmesh.ops.create_icosphere(bm, subdivisions=detail, radius=size)
    for v in bm.verts:
        if below is not None:
            v.co.z = max(v.co.z, below * size)
        if front is not None:
            v.co.y = min(v.co.y, front * size)
        if jitter:
            v.co *= 1 + RNG.uniform(-jitter, jitter)
        v.co = Vector((v.co.x * squash[0], v.co.y * squash[1], v.co.z * squash[2])) + Vector(centre)
    return from_bmesh(name, bm, material)


def tube(name, path, radii, sides, material, across=None):
    """Rings along a path, joined like folded card: every other ring is turned by half a side.

    A radius is a number or (across, other way); `across` is the direction the first one points in.
    """
    path = [Vector(p) for p in path]
    bm = bmesh.new()
    rings = []
    x = Vector(across) if across else Vector((1, 0, 0))
    for i, at in enumerate(path):
        along = (path[min(i + 1, len(path) - 1)] - path[max(i - 1, 0)]).normalized()
        if abs(along.dot(x.normalized())) > 0.97:
            x = Vector((0, 0, 1)) if abs(along.z) < 0.9 else Vector((0, 1, 0))
        x = (x - along * x.dot(along)).normalized()
        y = along.cross(x)
        r = radii[i]
        rx, ry = r if isinstance(r, tuple) else (r, r)
        ring = []
        for k in range(sides):
            a = math.tau * (k + (0.5 if i % 2 else 0.0)) / sides
            ring.append(bm.verts.new(at + x * math.cos(a) * rx + y * math.sin(a) * ry))
        rings.append(ring)
    for i in range(len(rings) - 1):
        low, high = rings[i], rings[i + 1]
        for k in range(sides):
            n = (k + 1) % sides
            pair = ((low[k], low[n], high[k]), (low[n], high[n], high[k])) if i % 2 == 0 else ((low[k], high[n], high[k]), (low[k], low[n], high[n]))
            for corners in pair:
                bm.faces.new(corners)
    bm.faces.new(list(reversed(rings[0])))
    bm.faces.new(rings[-1])
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    return from_bmesh(name, bm, material)


def pleated(name, base, r0, r1, height, material, pleats=14, depth=0.12):
    """A folded lampshade: a ring of pleats, open at both ends."""
    x, y, z = base
    bm = bmesh.new()
    low, high = [], []
    for i in range(pleats * 2):
        a = math.pi * i / pleats
        k = 1 + (depth if i % 2 else -depth) * 0.5
        low.append(bm.verts.new((x + math.cos(a) * r0 * k, y + math.sin(a) * r0 * k, z)))
        high.append(bm.verts.new((x + math.cos(a) * r1 * k, y + math.sin(a) * r1 * k, z + height)))
    n = len(low)
    for i in range(n):
        bm.faces.new([low[i], low[(i + 1) % n], high[(i + 1) % n], high[i]])
    return from_bmesh(name, bm, material)


def move(objects, by=(0, 0, 0), turn=0.0, about=(0, 0, 0), scale=1.0):
    """Moves finished meshes in place: scale and turn around `about`, then shift."""
    about = Vector(about)
    m = (
        Matrix.Translation(Vector(by) + about)
        @ Matrix.Rotation(turn, 4, "Z")
        @ Matrix.Scale(scale, 4)
        @ Matrix.Translation(-about)
    )
    for obj in objects:
        obj.data.transform(m)
    return objects


def joined(objects):
    """Makes one piece of several that run into each other. What lies inside another one is cut away: a face that is half
    hidden would carry the dark of its hidden half into the light beside it."""
    first, *others = objects
    for other in others:
        both = first.modifiers.new("with", "BOOLEAN")
        both.operation, both.solver, both.object = "UNION", "EXACT", other
    bpy.context.view_layer.update()
    mesh = bpy.data.meshes.new_from_object(first.evaluated_get(bpy.context.evaluated_depsgraph_get()))
    first.modifiers.clear()
    bm = bmesh.new()
    bm.from_mesh(mesh)
    bmesh.ops.dissolve_limit(bm, angle_limit=0.004, verts=bm.verts, edges=bm.edges, delimit={"MATERIAL"})  # the seams of the cuts
    bm.to_mesh(mesh)
    bm.free()
    first.data = mesh
    for other in others:
        bpy.data.objects.remove(other)
    return first


class group:
    """Collects the objects made inside a with block, to move them together."""

    def __enter__(self):
        self.before = set(bpy.data.objects)
        return self

    def __exit__(self, *_):
        self.objects = [o for o in bpy.data.objects if o not in self.before]


class moving:
    """What is folded inside this block can turn about the point `at` while the page shows it (src/engine/life.ts).
    `faces` is the way it looks at rest: 0 is away from the viewer, more is further to the left."""

    def __init__(self, name, at, faces=0.0):
        self.joint = {"name": name, "part": Kit.part, "at": Vector(at), "faces": faces}

    def __enter__(self):
        self.before, Kit.joint = Kit.joint, len(Kit.joints) + 1
        Kit.joints.append(self.joint)
        return self.joint

    def __exit__(self, *_):
        Kit.joint = self.before


def clear():
    bpy.ops.wm.read_factory_settings(use_empty=True)
    _materials.clear()
    Kit.joint = 0
    Kit.joints.clear()
    RNG.seed(7)
