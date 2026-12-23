"""Bakes the stage's light and writes the files the page loads.

The world never moves, so its light is path-traced once. Each source goes into a mask of its own, and the page adds
them up with the colours of the moment. A screen counts as three sources, so that the picture's upper left, upper
right and lower half colour a room on their own:

    colour = paper x (moon x mask + ruby x mask + morning x mask + left[room] x mask + right[room] x mask + low[room] x mask)

    python bake.py prepare <work>                   build the world, drop what nobody can see, unfold it
    python bake.py light   <work> <run> <px> <spp>  one run (night, screens or morning); start them side by side
    python bake.py export  <work> <out>             denoise, pack and write stage.json, stage.bin and the lights
"""

import ctypes
import json
import math
import os
import pickle
import subprocess
import sys
import time
from pathlib import Path

import bpy  # first: it brings bmesh and mathutils
import bmesh
import numpy as np
from mathutils import Vector
from mathutils.bvhtree import BVHTree
from PIL import Image

import paper
import place
import views
import world

PARTS, LAND = place.PARTS, place.PARTS.index("land")
# what red, green and blue of a run stand for
RUNS = {"night": ("moon", "ruby", None), "screens": ("left", "right", "low"), "morning": ("morning", None, None)}
# the lights the page keeps together: in the red, green and blue of two textures (engine/stage.ts)
LIGHTS = (("moon", "ruby", "morning"), ("left", "right", "low"))
# who is baked in a run, and who else is there then: the people are out of the house by morning, and only the cat sleeps in
CAST = {
    "night": (("things", "people"), ("people", "things"), ("sleeper", "things")),
    "screens": (("things", "people"), ("people", "things")),
    "morning": (("things", "sleeper"), ("people", "things"), ("sleeper", "things")),
}
THREADS = int(os.environ.get("THREADS", "3"))
# the narrowest a piece of paper may be in the atlas: four pixels of the 2048 the page loads
LEAST = 4 / 2048


def crew(part):
    """Which of the three baked meshes a part belongs to."""
    name = PARTS[part]
    return "sleeper" if name == "in the morning" else "people" if name.startswith("in ") else "things"


# ---------------------------------------------------------------- prepare


def triangles():
    """Every triangle of the still world: corners, their numbers, owner, material, room, part and joint."""
    out = []
    for obj in bpy.data.objects:
        if obj.type != "MESH" or obj.get("role") != "still":
            continue
        mesh = obj.data
        mesh.calc_loop_triangles()
        at = [obj.matrix_world @ v.co for v in mesh.vertices]
        for tri in mesh.loop_triangles:
            material = mesh.materials[tri.material_index]
            out.append((tuple(at[i] for i in tri.vertices), tuple(tri.vertices), obj.name, material.name, obj["room"], PARTS.index(obj["part"]), obj.get("joint", 0)))
    return out


def spread(corners, step=0.45, most=60):
    """Points on a triangle, dense enough that a large wall behind furniture is not taken for hidden."""
    a, b, c = corners
    longest = max((b - a).length, (c - b).length, (a - c).length)
    n = max(1, min(int(longest / step), 9))
    points = [(a + b + c) / 3, *(((a + b + c) / 3).lerp(p, 0.86) for p in corners)]
    for i in range(n + 1):
        for j in range(n + 1 - i):
            u, v = (i + 0.33) / (n + 1), (j + 0.33) / (n + 1)
            points.append(a + (b - a) * u + (c - a) * v)
    return points[:most]


def seen_from(eyes, corners, tree):
    """The smallest distance from which a triangle is seen, or None, and whether its back is what is seen."""
    a, b, c = corners
    normal = (b - a).cross(c - a)
    if normal.length < 1e-9:
        return None, False
    normal.normalize()
    middle = (a + b + c) / 3
    points = spread(corners)
    for eye in sorted(eyes, key=lambda e: (e - middle).length_squared):
        side = normal.dot(eye - middle)
        if abs(side) < 1e-4:
            continue
        out = normal * (0.0015 if side > 0 else -0.0015)
        for p in points:
            start = p + out
            way = eye - start
            far = way.length
            if tree.ray_cast(start, way / far, far)[0] is None:
                return far, side < 0
    return None, False


def together(work, share):
    """What work(0), work(1) and so on give back, each on a processor core of its own."""
    ways = []
    for k in range(share):
        read, write = os.pipe()
        child = os.fork()
        if not child:
            try:
                with os.fdopen(write, "wb") as pipe:
                    pickle.dump(work(k), pipe)
            except BaseException as error:
                print(f"part {k}: {error!r}", file=sys.stderr, flush=True)
            os._exit(0)
        os.close(write)
        ways.append((child, read))
    out = []
    for child, read in ways:
        with os.fdopen(read, "rb") as pipe:
            out.append(pickle.load(pipe))
        os.waitpid(child, 0)
    return out


def everyone(tris, eyes, tree, share):
    """seen_from for many triangles."""
    out = [None] * len(tris)
    for k, some in enumerate(together(lambda k: [seen_from(eyes[t[5]], t[0], tree) for t in tris[k::share]], share)):
        out[k::share] = some
    return out


def looked_at(tree, share):
    """The numbers of the triangles the views show, each with the nearest eye: one ray for every spot of their pictures.
    seen_from asks for a few points of each triangle and overlooks what only shows through a gap."""
    fans = []
    for name, view in views.VIEWS.items():
        x, y, z = view["eye"]
        left, right, low, high = view["box"]
        deep = view["depth"] - y
        wide = min(max(4.5 * (right - left), 3.5 * (high - low)), 1.1 * deep, 13.0)
        tall = min(3.2 * (high - low), 0.9 * deep, 8.0)
        centre = Vector(((left + right) / 2, view["depth"], (low + high) / 2))
        fine = 2 if deep > 20 else 1
        for dx, dz, step in ((0, 0, 1), (-0.3, 0, 3), (0.3, 0, 3), (0, -0.2, 3), (0, 0.2, 3)):
            across, up = 1000 * fine // step, 700 * fine // step
            fans += [(Vector((x + dx, y, z + dz)), centre + Vector((0, 0, tall * (2 * j / up - 1))), wide, across) for j in range(up + 1)]

    def rows(k):
        found = {}
        for eye, middle, wide, across in fans[k::share]:
            for i in range(across + 1):
                _, _, number, far = tree.ray_cast(eye, middle + Vector((wide * (2 * i / across - 1), 0, 0)) - eye)
                if number is not None and (number not in found or far < found[number][0]):
                    found[number] = (far, tuple(eye))
        return found

    best = {}
    for found in together(rows, share):
        for number, (far, eye) in found.items():
            if number not in best or far < best[number][0]:
                best[number] = (far, eye)
    return best


def prepare(work):
    began = time.time()
    paper.clear()
    world.build()
    tris = triangles()
    # the land stands beside itself, so that its trees throw their shadows across the seam too
    beside = [Vector((k * place.PERIOD, 0, 0)) for k in (-1, 1)]
    copies = [((tuple(p + by for p in t[0]), t[1], f"{t[2]} beside {i}", *t[3:]), None, False) for i, by in enumerate(beside) for t in tris if t[5] == LAND]
    # people come and go: what they hide counts as seen
    order = [t for t in tris if crew(t[5]) == "things"]
    count = len(order)
    order += [t for t in tris if crew(t[5]) == "people"]
    verts, faces = [p for t in order for p in t[0]], [(3 * i, 3 * i + 1, 3 * i + 2) for i in range(len(order))]
    alone, full = BVHTree.FromPolygons(verts[: 3 * count], faces[:count]), BVHTree.FromPolygons(verts, faces)
    fixed = [Vector(e) for e in views.eyes()]
    ride = [Vector(views.VIEWS["train"]["eye"]) + Vector((k * 14.0, 0, 0)) for k in range(-5, 6)]
    eyes = {number: fixed + (ride if name in ("home", "cabin") else []) for number, name in enumerate(PARTS)}
    share = THREADS * 3
    things = [t for t in tris if t[5] != LAND and crew(t[5]) != "people"]
    guests = [t for t in tris if crew(t[5]) == "people"]
    found = {id(t): f for some, tree in ((things, alone), (guests, full)) for t, f in zip(some, everyone(some, eyes, tree, share))}
    more = 0
    for tree in (alone, full):
        for number, (far, eye) in looked_at(tree, share).items():
            t = order[number]
            if t[5] != LAND and not found[id(t)][0]:
                a, b, c = t[0]
                found[id(t)] = far, (b - a).cross(c - a).dot(Vector(eye) - a) < 0
                more += 1
    # the land rides past: only faces that look away from everybody are dropped
    passing = [Vector((x, y, z)) for x in range(-48, 49, 16) for y, z in ((-34.0, 8.0), (-34.0, 5.4), (-64.9, 3.4), (-122.6, 6.4))]
    skin, hidden = [], []
    for tri in tris:
        if tri[5] == LAND:
            a, b, c = tri[0]
            normal, middle = (b - a).cross(c - a), (a + b + c) / 3
            fronts = [normal.dot(e - middle) > 0 for e in passing if e.y < middle.y]
            near, back = (None, False) if normal.length < 1e-9 or not fronts or max(a.z, b.z, c.z) < -3 else (min((e - middle).length for e in passing if e.y < middle.y), not any(fronts))
            if near and back and abs(normal.normalized().y) > 0.98:
                near = None  # the back of a sheet
        else:
            near, back = found[id(tri)]
            if tri[6] and not near:  # what can turn may show its other side
                near, back = min((e - tri[0][0]).length for e in eyes[tri[5]]), False
        if back and tri[2].startswith("pine"):
            near = None  # between the teeth of a tree's skirt one would look into the dark inside it
        (skin if near else hidden).append((tri, near, back))
    print(f"{len(tris)} triangles, {len(skin)} can be seen, {more} of them only through a gap, {time.time() - began:.1f} s")
    hidden += copies

    keep = {m.name: m for m in bpy.data.materials}
    for obj in list(bpy.data.objects):
        if obj.type == "MESH" and obj.get("role") == "still":
            bpy.data.objects.remove(obj)
    for which, part in (("skin", skin), ("hidden", hidden)):
        for who in ("things", "people", "sleeper"):
            build_mesh(which, who, [p for p in part if crew(p[0][5]) == who], keep)
    unfold([bpy.data.objects[f"skin {who}"] for who in ("things", "people", "sleeper")])
    print(f"unfolded, {time.time() - began:.1f} s")
    bpy.context.scene["joints"] = json.dumps([{**j, "at": [round(x, 5) for x in j["at"]], "faces": round(j["faces"], 4)} for j in paper.Kit.joints])
    bpy.ops.wm.save_as_mainfile(filepath=str(work / "world.blend"))


def build_mesh(which, who, part, keep):
    mesh = bpy.data.meshes.new(f"{which} {who}")
    index, order, points, polys, mats, rooms, weights, groups, joints = {}, {}, [], [], [], [], [], [], []
    for (corners, ids, owner, material, room, belongs, joint), near, back in part:
        face = []
        for corner, i in zip(corners, ids):
            key = (owner, i)
            if key not in index:
                index[key] = len(points)
                points.append(tuple(corner))
            face.append(index[key])
        polys.append(tuple(reversed(face)) if back else tuple(face))
        if material not in order:
            order[material] = len(order)
            mesh.materials.append(keep[material])
        mats.append(order[material])
        rooms.append(room)
        weights.append(near or 99.0)
        groups.append(belongs)
        joints.append(joint)
    mesh.from_pydata(points, [], polys)
    mesh.polygons.foreach_set("material_index", mats)
    mesh.attributes.new("room", "INT", "FACE").data.foreach_set("value", rooms)
    mesh.attributes.new("near", "FLOAT", "FACE").data.foreach_set("value", weights)
    mesh.attributes.new("part", "INT", "FACE").data.foreach_set("value", groups)
    mesh.attributes.new("joint", "INT", "FACE").data.foreach_set("value", joints)
    obj = bpy.data.objects.new(mesh.name, mesh)
    bpy.context.scene.collection.objects.link(obj)


def unfold(objects):
    """Light-map coordinates in one atlas: neighbouring faces stay together, near surfaces get more room."""
    for o in bpy.data.objects:
        o.select_set(o in objects)
    bpy.context.view_layer.objects.active = objects[0]
    for obj in objects:
        obj.data.uv_layers.new(name="light")
    bpy.ops.object.mode_set(mode="EDIT")
    bpy.ops.mesh.select_all(action="SELECT")
    bpy.ops.uv.smart_project(angle_limit=math.radians(50), island_margin=0.0, area_weight=0.0, correct_aspect=False, scale_to_bounds=False)
    pieces = {obj.name: islands(obj) for obj in objects}
    count = 0
    for obj in objects:
        bm, uv = editing(obj)
        near = bm.faces.layers.float["near"]
        for piece in pieces[obj.name]:
            faces = [bm.faces[i] for i in piece]
            straighten(faces, uv)
            flat = 0.0
            for f in faces:
                p = [l[uv].uv for l in f.loops]
                flat += abs((p[1] - p[0]).cross(p[2] - p[0])) / 2
            real = sum(f.calc_area() for f in faces)
            closest = min(f[near] for f in faces)
            density = 1.0 / max(0.6, min(closest, 60.0)) ** 0.8
            scale = math.sqrt(real / flat) * density * 0.01 if flat > 1e-12 else 0.0
            # apart from each other: the packer takes touching corners of two islands for one island
            put(faces, uv, (scale, scale), Vector((count % 100, count // 100)) * 4.0)
            count += 1
        bmesh.update_edit_mesh(obj.data)
    pack()
    # a sliver no pixel falls on would show its neighbour's light: now that the scale is known, make the thin ones wider
    thin, count = 0, 0
    for obj in objects:
        bm, uv = editing(obj)
        for piece in pieces[obj.name]:
            faces = [bm.faces[i] for i in piece]
            at = [l[uv].uv for f in faces for l in f.loops]
            size = [max(p[k] for p in at) - min(p[k] for p in at) for k in (0, 1)]
            wider = [max(1.0, LEAST / max(s, 1e-7)) for s in size]
            thin += max(wider) > 1
            put(faces, uv, wider, Vector((count % 100, count // 100)) * 4.0)
            count += 1
        bmesh.update_edit_mesh(obj.data)
    pack()
    bpy.ops.object.mode_set(mode="OBJECT")
    print(f"{count} islands, {thin} of them made wider")


def editing(obj):
    bm = bmesh.from_edit_mesh(obj.data)
    bm.faces.ensure_lookup_table()
    return bm, bm.loops.layers.uv["light"]


def put(faces, uv, scale, spot):
    """Scales a piece of the atlas from its lower left corner and puts that corner on a spot."""
    at = [l[uv].uv for f in faces for l in f.loops]
    x, y = min(p.x for p in at), min(p.y for p in at)
    for f in faces:
        for l in f.loops:
            p = l[uv].uv
            l[uv].uv = ((p.x - x) * scale[0] + spot.x, (p.y - y) * scale[1] + spot.y)


def straighten(faces, uv):
    """Turns a piece of the atlas until the smallest frame around it stands upright. The packer lays such frames side by side,
    and only an upright one says how thin a piece is."""
    loops = [l for f in faces for l in f.loops]
    at = np.array([tuple(l[uv].uv) for l in loops])
    edges = np.array([tuple(l.link_loop_next[uv].uv - l[uv].uv) for l in loops])
    ways = np.arctan2(edges[:, 1], edges[:, 0])[np.hypot(edges[:, 0], edges[:, 1]) > 1e-9] % (math.pi / 2)
    turned = [at @ np.array([[math.cos(a), -math.sin(a)], [math.sin(a), math.cos(a)]]) for a in np.unique(ways.round(4))]
    if turned:
        for l, p in zip(loops, min(turned, key=lambda p: np.ptp(p, axis=0).prod())):
            l[uv].uv = p


def pack():
    bpy.ops.uv.select_all(action="SELECT")
    bpy.ops.uv.pack_islands(rotate=True, rotate_method="CARDINAL", scale=True, margin_method="FRACTION", margin=0.0012, shape_method="AABB")


def islands(obj):
    """The faces that lie together in the atlas, by their numbers."""
    bm, uv = editing(obj)
    group = [-1] * len(bm.faces)
    out = []
    for face in bm.faces:
        if group[face.index] >= 0:
            continue
        stack, island = [face], []
        group[face.index] = len(out)
        while stack:
            f = stack.pop()
            island.append(f.index)
            for loop in f.loops:
                for other in loop.edge.link_loops:
                    g = other.face
                    if g is f or group[g.index] >= 0:
                        continue
                    a = {v.vert.index: v[uv].uv for v in (loop, loop.link_loop_next)}
                    b = {v.vert.index: v[uv].uv for v in (other, other.link_loop_next)}
                    if all((a[i] - b[i]).length < 1e-5 for i in a if i in b):
                        group[g.index] = len(out)
                        stack.append(g)
        out.append(island)
    return out


# ---------------------------------------------------------------- one run


def lights(run):
    """Leaves on what belongs to a run. Red, green and blue are three sources that never mix: all paper is grey here."""
    scene = bpy.context.scene
    ruby = (0, 1, 0)
    for obj in bpy.data.objects:
        if obj.type == "LIGHT":
            obj.hide_render = run != "night"
            obj.data.color = ruby
    for material in bpy.data.materials:
        if not material.node_tree:
            continue
        tree, name = material.node_tree, material.name
        shader = tree.nodes["Principled BSDF"]
        r, g, b, _ = shader.inputs["Base Color"].default_value
        grey = 0.2126 * r + 0.7152 * g + 0.0722 * b
        shader.inputs["Base Color"].default_value = (0, 0, 0, 1) if name.startswith("screen ") else (grey, grey, grey, 1)
        shader.inputs["Specular IOR Level"].default_value = 0.0
        shader.inputs["Emission Strength"].default_value = 0.0
        if run == "night" and name == "ruby":
            shader.inputs["Emission Strength"].default_value = material.get("glow", 0)
            shader.inputs["Emission Color"].default_value = (*ruby, 1)
        if run == "screens" and name.startswith("screen "):
            areas(tree, shader)
    scene.world = bpy.data.worlds.new("sky")
    scene.world.use_nodes = True
    shine = scene.world.node_tree.nodes["Background"]
    colour = (1, 0, 0) if run == "night" else (1, 1, 1)
    shine.inputs[0].default_value = (*colour, 1)
    shine.inputs[1].default_value = {"night": 0.35, "morning": 0.55}.get(run, 0.0)
    suns = {
        "night": (("rim", 1.1, 0.03, (0.34, -0.42, -0.60)), ("front", 0.75, 0.6, (0.45, 0.72, -0.55))),
        "morning": (("sun", 3.2, 0.05, (-0.86, 0.42, -0.30)),),
    }
    for name, power, angle, way in suns.get(run, ()):
        data = bpy.data.lights.new(name, "SUN")
        data.energy, data.angle, data.color = power, angle, colour
        obj = bpy.data.objects.new(name, data)
        obj.rotation_euler = Vector(way).to_track_quat("-Z", "Y").to_euler()
        scene.collection.objects.link(obj)


def areas(tree, shader):
    """A screen shines red in its upper left, green in its upper right and blue in its lower half."""
    node, link = tree.nodes.new, tree.links.new
    at = node("ShaderNodeSeparateXYZ")
    link(node("ShaderNodeUVMap").outputs["UV"], at.inputs[0])

    def step(way, value, limit):
        made = node("ShaderNodeMath")
        made.operation = way
        link(value, made.inputs[0])
        made.inputs[1].default_value = limit
        return made.outputs[0]

    def both(a, b):
        made = node("ShaderNodeMath")
        made.operation = "MULTIPLY"
        link(a, made.inputs[0])
        link(b, made.inputs[1])
        return made.outputs[0]

    up, down = step("GREATER_THAN", at.outputs["Y"], 0.5), step("LESS_THAN", at.outputs["Y"], 0.5)
    left, right = step("LESS_THAN", at.outputs["X"], 0.5), step("GREATER_THAN", at.outputs["X"], 0.5)
    colour = node("ShaderNodeCombineColor")
    link(both(up, left), colour.inputs[0])
    link(both(up, right), colour.inputs[1])
    link(down, colour.inputs[2])
    link(colour.outputs[0], shader.inputs["Emission Color"])
    shader.inputs["Emission Strength"].default_value = 1.0


def light(work, run, size, samples):
    bpy.ops.wm.open_mainfile(filepath=str(work / "world.blend"))
    lights(run)
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU"
    scene.cycles.samples = samples
    scene.cycles.max_bounces = 8
    scene.cycles.diffuse_bounces = 7
    scene.cycles.sample_clamp_indirect = 6
    scene.cycles.use_adaptive_sampling = False
    scene.render.threads_mode = "FIXED"
    scene.render.threads = THREADS
    scene.render.bake.margin = 0
    out = np.zeros((size, size, 4), dtype=np.float32)  # the fourth says where light was measured
    for who, *others in CAST[run]:
        began = time.time()
        skin = bpy.data.objects[f"skin {who}"]
        image = bpy.data.images.new(f"mask {who}", size, size, alpha=True, float_buffer=True)
        image.colorspace_settings.name = "Non-Color"
        for material in skin.data.materials:
            node = material.node_tree.nodes.new("ShaderNodeTexImage")
            node.image = image
            material.node_tree.nodes.active = node
        for o in bpy.data.objects:
            o.select_set(o == skin)
            if o.type == "MESH" and o.name.startswith(("skin ", "hidden ")):
                o.hide_render = o.name.split(" ", 1)[1] not in (who, *others)
        bpy.context.view_layer.objects.active = skin
        bpy.ops.object.bake(type="DIFFUSE", pass_filter={"DIRECT", "INDIRECT"}, use_clear=True)
        pixels = np.empty(size * size * 4, dtype=np.float32)
        image.pixels.foreach_get(pixels)
        pixels = pixels.reshape(size, size, 4)
        filled = pixels[..., 3] > 0
        out[filled] = pixels[filled]
        print(f"{run}, {who}: {size} px, {samples} samples, {time.time() - began:.1f} s")
    np.save(work / f"{run}.npy", out)


# ---------------------------------------------------------------- export


def charts(size):
    """The number of the piece of paper each pixel of the atlas belongs to, 0 for none, and which pieces touch in the world."""
    from PIL import Image, ImageDraw

    image = Image.new("I", (size, size))
    draw = ImageDraw.Draw(image)
    count, beside = 0, [set()]
    for who in ("things", "people", "sleeper"):
        mesh = bpy.data.objects[f"skin {who}"].data
        uv = mesh.uv_layers["light"].uv
        parent = list(range(len(mesh.polygons)))

        def root(i):
            while parent[i] != i:
                parent[i] = i = parent[parent[i]]
            return i

        first = {}
        for face in mesh.polygons:
            for i, v in zip(face.loop_indices, face.vertices):
                at = uv[i].vector
                parent[root(face.index)] = root(first.setdefault((v, round(at.x * 1e5), round(at.y * 1e5)), face.index))
        number, corner = {}, {}
        for face in mesh.polygons:
            mine = number.setdefault(root(face.index), count + len(number) + 1)
            draw.polygon([(uv[i].vector.x * size - 0.5, uv[i].vector.y * size - 0.5) for i in face.loop_indices], fill=mine)
            for v in face.vertices:
                corner.setdefault(v, set()).add(mine)
        count += len(number)
        beside += [set() for _ in number]
        for some in corner.values():
            for one in some:
                beside[one] |= some
    return np.array(image, dtype=np.int32), beside


NEXT = [(dy, dx) for dy in (-1, 0, 1) for dx in (-1, 0, 1) if dy or dx]


def grow(level, known, owner, steps=None):
    """Light for pixels without any, from the pixels beside them. Without `steps` only from the same piece of paper, until all
    of it has some."""
    same = steps is None
    level, known, owner = level.copy(), known.copy(), owner.copy()
    for _ in range(steps or sum(level.shape)):
        total, weight, whose = np.zeros_like(level), np.zeros(level.shape, dtype=np.float32), np.zeros_like(owner)
        for by in NEXT:
            near, sure, name = (np.roll(a, by, axis=(0, 1)) for a in (level, known, owner))
            sure = sure & (name == owner) if same else sure & ((whose == 0) | (whose == name))
            whose = np.where(sure, name, whose)
            total += near * sure
            weight += sure
        new = ~known & (weight > 0) & ((owner > 0) if same else (owner == 0))
        if not new.any():
            break
        level[new] = total[new] / weight[new]
        if not same:
            owner[new] = whose[new]
        known |= new
    return level, known


def meadow(size):
    """Two sets of pixels: the meadow around the house, and the part of it the house's hill covers."""
    mesh = bpy.data.objects["skin things"].data
    uv, part = mesh.uv_layers["light"].uv, mesh.attributes["part"].data
    around, under = np.zeros((size, size), dtype=bool), np.zeros((size, size), dtype=bool)
    for face in mesh.polygons:
        if part[face.index].value != LAND or face.normal.z < 0.9 or abs(face.center.y) > 11 or abs(face.center.x) > 16 or face.center.z > -0.8:
            continue
        flat = np.array([(*(uv[i].vector * size), 1.0) for i in face.loop_indices])
        there = np.array([mesh.vertices[v].co[:2] for v in face.vertices])
        x0, y0, x1, y1 = (*np.floor(flat[:, :2].min(axis=0)).astype(int), *np.ceil(flat[:, :2].max(axis=0)).astype(int))
        x, y = np.meshgrid(np.arange(x0, x1), np.arange(y0, y1))
        share = np.stack([x + 0.5, y + 0.5, np.ones_like(x)], axis=-1) @ np.linalg.inv(flat)
        at, inside = share @ there, (share > -0.2).all(axis=-1)
        around[y[inside], x[inside]] = True
        hill = (at[..., 0] / 9.2) ** 2 + ((at[..., 1] - 2.2) / 6.5) ** 2 < 1
        under[y[inside & hill], x[inside & hill]] = True
    return around, under


def settle(raw, measured, owner, beside):
    """One mask without noise. The denoiser knows nothing of pieces of paper and lets them shine into each other:
    each gets back the light that was measured on it, and the smallest are smoothed on their own."""
    raw, measured = raw.copy(), measured & (owner > 0)
    flat = owner.ravel()
    size = np.bincount(flat, weights=measured.ravel(), minlength=len(beside))
    mean = lambda a: np.bincount(flat, weights=(a * measured).ravel(), minlength=len(beside)) / np.maximum(size, 1)
    light = mean(raw)
    # a piece too narrow for any pixel takes the light of the pieces it touches
    for dark in np.flatnonzero(size == 0):
        near = [i for i in beside[dark] if size[i]]
        if dark and near:
            light[dark] = np.mean(light[near])
    raw = np.where((size == 0)[owner], light[owner], raw)
    measured |= (size == 0)[owner] & (owner > 0)
    size = np.bincount(flat, weights=measured.ravel(), minlength=len(beside))
    level, known = grow(raw, measured, owner)
    clean = denoise(grow(level, known, owner, 4)[0])
    clean = np.where(owner > 0, np.maximum(clean + (mean(raw) - mean(clean))[owner], 0), 0)
    calm = level
    for _ in range(3):
        total, weight = calm.copy(), np.ones(level.shape, dtype=np.float32)
        for by in NEXT:
            mine = np.roll(owner, by, axis=(0, 1)) == owner
            total += np.roll(calm, by, axis=(0, 1)) * mine
            weight += mine
        calm = total / weight
    clean = np.where((size[owner] < 90) & (owner > 0), calm, clean).astype(np.float32)
    return grow(clean, known, owner, 3)[0]


def denoise(level):
    """Open Image Denoise from the library Blender ships (its build has no separate light-map filter)."""
    name = "libOpenImageDenoise.so.2"
    lib = ctypes.CDLL(next(str(p / "lib" / name) for p in Path(bpy.__file__).parents if (p / "lib" / name).exists()))
    for f in ("oidnNewDevice", "oidnNewFilter"):
        getattr(lib, f).restype = ctypes.c_void_p
    height, width = level.shape
    source = np.ascontiguousarray(np.repeat(level[..., None], 3, axis=2), dtype=np.float32)
    out = np.zeros_like(source)
    device = ctypes.c_void_p(lib.oidnNewDevice(1))
    lib.oidnCommitDevice(device)
    filt = ctypes.c_void_p(lib.oidnNewFilter(device, b"RT"))
    share = lib.oidnSetSharedFilterImage
    share.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_void_p, ctypes.c_int] + [ctypes.c_size_t] * 5
    share(filt, b"color", source.ctypes.data, 3, width, height, 0, 0, 0)
    share(filt, b"output", out.ctypes.data, 3, width, height, 0, 0, 0)
    lib.oidnSetFilterBool.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_bool]
    lib.oidnSetFilterBool(filt, b"hdr", True)
    lib.oidnCommitFilter(filt)
    lib.oidnExecuteFilter(filt)
    message = ctypes.c_char_p()
    if lib.oidnGetDeviceError(device, ctypes.byref(message)):
        raise SystemExit(f"denoiser: {message.value}")
    return out.mean(axis=2)


def planes(rows):
    """Columns of 16-bit numbers as differences, low bytes apart from high ones: half the size once packed."""
    out = b""
    for column in np.asarray(rows, dtype=np.int64).T:
        step = np.diff(column, prepend=0)
        step = (step + 32768) % 65536 - 32768
        step = (step << 1) ^ (step >> 31)
        out += (step & 255).astype(np.uint8).tobytes() + (step >> 8 & 255).astype(np.uint8).tobytes()
    return out


def corners(order):
    """Triangle corners as the distance from the highest number so far."""
    top, out = 0, []
    for i in order:
        out.append(top - i)
        top = max(top, i + 1)
    out = np.array(out, dtype=np.int64)
    return (out & 255).astype(np.uint8).tobytes() + (out >> 8 & 255).astype(np.uint8).tobytes()


def picture(level, file):
    """One light as an ordinary grey picture. Three lights in the colours of one file would be smaller, but colours in
    full detail (4:4:4) are a kind of AVIF that some iPhones don't open."""
    png = file.with_suffix(".png")
    Image.fromarray((level * 255 + 0.5).astype(np.uint8)).save(png, compress_level=1)
    quality = os.environ.get("QUALITY", "56")
    subprocess.run(["avifenc", "-q", quality, "-s", "1", "-y", "420", "-d", "8", "-a", "tune=psnr", "--cicp", "1/13/6", "-j", "4", png, file], check=True, stdout=subprocess.DEVNULL)
    png.unlink()
    print(file.name, f"{level.shape[1]} px,", file.stat().st_size, "bytes")


def opened(file):
    """The numbers in a finished light, as a browser gets them."""
    png = file.with_suffix(".png")
    subprocess.run(["avifdec", "-d", "8", file, png], check=True, stdout=subprocess.DEVNULL)
    with Image.open(png) as image:
        level = np.asarray(image.convert("L")).astype(int)
    png.unlink()
    return level


def spots(files):
    """Three points of the texture that these three lights make, with the numbers there. The page compares them, to see
    whether the browser has opened the pictures rightly."""
    rgb = np.stack([opened(file) for file in files], axis=-1)
    count = len(rgb) // 4
    squares = rgb.reshape(count, 4, count, 4, 3).swapaxes(1, 2).reshape(count, count, 16, 3)
    even = np.ptp(squares, axis=2).max(axis=-1) < 10
    found = []
    for light in range(3):  # where this one outshines the other two the most
        lead = squares[..., light].mean(axis=-1) - np.delete(squares, light, axis=-1).mean(axis=2).max(axis=-1)
        y, x = (4 * int(i) + 2 for i in np.unravel_index(np.where(even, lead, -999).argmax(), lead.shape))
        found.append([x, y, *rgb[y, x].tolist()])
    return found


def export(work, out):
    out.mkdir(parents=True, exist_ok=True)
    bpy.ops.wm.open_mainfile(filepath=str(work / "world.blend"))
    masks, scales, owner = {}, {}, None
    for run, names in RUNS.items():
        if not (work / f"{run}.npy").exists():
            continue
        rgb = np.load(work / f"{run}.npy")
        if owner is None:
            owner, beside = charts(rgb.shape[0])
            around, under = meadow(rgb.shape[0])
        # the land rides past the train again and again, but the house only now and then: no dark hole where it would stand
        rgb[under, :3] = np.median(rgb[around & ~under & (rgb[..., 3] > 0), :3], axis=0)
        for i, name in enumerate(names):
            if name:
                masks[name] = settle(rgb[..., i], rgb[..., 3] > 0, owner, beside)
    # the three areas of a screen share one scale, so that they add up to its light
    for some in (("moon",), ("ruby",), ("morning",), ("left", "right", "low")):
        some = [n for n in some if n in masks]
        for n in some:
            level = np.concatenate([masks[m][masks[m] > 0] for m in some])
            scales[n] = float(np.percentile(level, 99.8)) if len(level) else 1.0
    empty = np.zeros_like(next(iter(masks.values())))
    files = {name: out / f"light-{name}.avif" for some in LIGHTS for name in some}
    for name, file in files.items():
        picture(np.clip(masks.get(name, empty) / scales.get(name, 1), 0, 1)[::-1] ** (1 / 2.2), file)

    index, rows, faces, groups = {}, [], [], []
    # each part counts its joints from 1; the number shares a byte with the room's
    joints = json.loads(bpy.context.scene["joints"])
    count = {name: 0 for name in PARTS}
    for joint in joints:
        count[joint["part"]] += 1
        joint["number"] = count[joint["part"]]
    for who in ("things", "people", "sleeper"):
        skin = bpy.data.objects[f"skin {who}"].data
        skin.calc_loop_triangles()
        uv = skin.uv_layers["light"].uv
        room, belongs, turns = (skin.attributes[name].data for name in ("room", "part", "joint"))
        tones = {m.name: m.get("hex", "#ffffff") for m in skin.materials}
        for tri in skin.loop_triangles:
            groups.append(belongs[tri.polygon_index].value)
            hexa = tones[skin.materials[tri.material_index].name]
            joint = turns[tri.polygon_index].value
            info = (*(int(hexa[i : i + 2], 16) for i in (1, 3, 5)), room[tri.polygon_index].value + 8 * (joints[joint - 1]["number"] if joint else 0))
            for v, l in zip(tri.vertices, tri.loops):
                u = uv[l].vector
                key = (who, v, round(u.x * 65535), round((1 - u.y) * 65535), info)  # from the top, as images are stored
                if key not in index:
                    index[key] = len(rows)
                    rows.append((*skin.vertices[v].co, key[2], key[3], info))
                faces.append(index[key])
    pos = np.array([r[:3] for r in rows], dtype=np.float32)
    tris = np.array(faces, dtype=np.uint32).reshape(-1, 3)
    groups = np.array(groups)
    blob, parts = bytearray(), []
    for number, name in enumerate(PARTS):
        chosen = tris[groups == number]
        used, flat = np.unique(chosen, return_inverse=True)
        flat = flat.reshape(-1, 3)
        p = pos[used]
        a, b = p.min(axis=0), p.max(axis=0)
        if len(used) > 65535:
            raise SystemExit(f"{name} has {len(used)} corners; one part can hold 65535")
        first = np.full(len(used), len(flat) * 3)
        np.minimum.at(first, flat.ravel(), np.arange(flat.size))
        order = np.argsort(first)  # corners in the order the triangles need them
        rank = np.empty_like(order)
        rank[order] = np.arange(len(order))
        used, flat, p = used[order], rank[flat], p[order]
        parts.append({"name": name, "vertices": len(used), "triangles": len(flat), "low": [round(x, 5) for x in a.tolist()], "high": [round(x, 5) for x in b.tolist()], "at": len(blob),
                      "joints": [{k: j[k] for k in ("name", "at", "faces")} for j in joints if j["part"] == name]})
        blob += planes(np.round((p - a) / (b - a) * 65535))
        blob += planes([rows[i][3:5] for i in used])
        blob += np.array([rows[i][5] for i in used], dtype=np.uint8).T.tobytes()
        blob += corners(flat.ravel().tolist())
    (out / "stage.bin").write_bytes(blob)

    screens, ruby = {}, []
    for obj in bpy.data.objects:
        role = obj.get("role", "")
        if role.startswith("screen:"):
            screens[role[7:]] = {"room": int(obj["room"]), "corners": [[round(c, 5) for c in v.co] for v in obj.data.vertices]}
        elif role == "ruby":
            ruby = [[round(c, 5) for c in v.co] for v in obj.data.vertices]
    stage = {"rooms": place.ROOMS, "period": place.PERIOD, "scales": scales, "parts": parts, "screens": screens, "ruby": ruby, "views": views.VIEWS, "spots": [spots([files[name] for name in some]) for some in LIGHTS]}
    (out / "stage.json").write_text(json.dumps(stage, separators=(",", ":")))
    print("stage.bin", len(blob), "bytes,", sum(p["triangles"] for p in parts), "triangles,", sum(p["vertices"] for p in parts), "vertices")


if __name__ == "__main__":
    step, folder = sys.argv[1], Path(sys.argv[2])
    folder.mkdir(parents=True, exist_ok=True)
    if step == "prepare":
        prepare(folder)
    elif step == "light":
        light(folder, sys.argv[3], int(sys.argv[4]), int(sys.argv[5]))
    elif step == "export":
        export(folder, Path(sys.argv[3]))
