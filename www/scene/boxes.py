"""The little rooms of the feature wall: an open paper box with one folded thing in it for every feature that has a picture.

Each is a short film in stop motion: the light goes on and the thing moves. What is in them stands in things_in_boxes.py.
As on the big stage (bake.py), the light is path-traced in parts that know nothing of the time of day: the sky, the light
from where the visitor stands, and the light in the room itself. Night and day are two ways to add them up.

    python boxes.py try   <out.png> [name,name] [frame,frame]   a few small, grainy pictures in seconds, while modelling
    python boxes.py trace <work> [name,name] [samples]          path-trace the pictures that are missing or out of date
    python boxes.py look  <work> <out.png> [name,name] [frame,frame]   a sheet to judge them, night above day
    python boxes.py print <work> [name,name]                    write the sheets the page loads (src/assets/boxes)
    python boxes.py still <work> [name,name] [samples]          the sharp pictures of the opened rooms (src/assets/rooms)
"""

import hashlib
import inspect
import math
import os
import re
import sys
import time
from pathlib import Path

import bpy  # first: it brings bmesh and mathutils
import numpy as np
from mathutils import Vector
from PIL import Image

import paper
import things_in_boxes as things
from box_tools import COLOURS
from paper import box, edge, srgb, white

HERE = Path(__file__).resolve().parent
OUT = HERE.parent / "src/assets/boxes"
# the room: how wide, high and deep it is, and how thick its card
W, H, D, CARD = 1.2, 1.0, 0.86, 0.026
SIZE = (504, 420)
FRAMES = 12
THREADS = int(os.environ.get("THREADS", "6"))
# how bright the room's own light is in each picture: it flickers once and is there
GLOW = (0.0, 0.0, 0.5, 0.22, 0.8, 1.06, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0)
assert len(GLOW) == FRAMES
# the parts of the light, and how many of the samples each one gets
RUNS = {"sky": 0.5, "front": 0.5, "own": 1.0}


def ease(t):
    """From 0 to 1: a hand picks the thing up, pushes it a little too far and lets it settle."""
    t = min(max(t, 0.0), 1.0)
    return 1 + 2.2 * (t - 1) ** 3 + 1.2 * (t - 1) ** 2


def moment(frame):
    """How far the thing has moved in a picture. It waits until the light is on."""
    return ease((frame - 2) / (FRAMES - 3)) if frame > 2 else 0.0


# ---------------------------------------------------------------- the room and its light


def room():
    """The box is open towards the visitor; its cut edge is the picture's frame."""
    card, rim = white(), edge()
    w, h = W / 2, H
    box("floor", (-w, 0, 0), (w, D, CARD), card, core=rim)
    box("ceiling", (-w, 0, h - CARD), (w, D, h), white(), core=rim)
    for side in (-1, 1):
        box("wall", (min(side * w, side * (w - CARD)), 0.0004, CARD), (max(side * w, side * (w - CARD)), D, h - CARD), white(), core=rim)
    box("back", (-w, D, 0), (w, D + CARD, h), white())


def camera():
    """Its picture ends exactly at the outside of the box's front."""
    data = bpy.data.cameras.new("camera")
    data.sensor_fit, data.sensor_width = "HORIZONTAL", 1.0
    eye = Vector((0, -3.3, 0.72))
    data.lens = -eye.y / W
    data.shift_y = (H / 2 - eye.z) / W
    data.clip_start = 0.05
    obj = bpy.data.objects.new("camera", data)
    obj.location = eye
    obj.rotation_euler = (math.radians(90), 0, 0)
    bpy.context.scene.collection.objects.link(obj)
    bpy.context.scene.camera = obj


def lights():
    """The light from the visitor's side comes from the upper left, as everywhere on the site."""
    scene = bpy.context.scene
    scene.world = bpy.data.worlds.new("sky")
    scene.world.use_nodes = True
    data = bpy.data.lights.new("front", "AREA")
    data.shape, data.size, data.energy = "DISK", 0.9, 160
    obj = bpy.data.objects.new("front", data)
    obj.location = (-2.1, -3.0, 2.7)
    obj.rotation_euler = (Vector((0.05, 0.4, 0.3)) - obj.location).to_track_quat("-Z", "Y").to_euler()
    scene.collection.objects.link(obj)


def only(run):
    """Leaves one part of the light on."""
    background = bpy.context.scene.world.node_tree.nodes["Background"]
    background.inputs[0].default_value = (1, 1, 1, 1)
    background.inputs[1].default_value = 1.0 if run == "sky" else 0.0
    for obj in bpy.data.objects:
        if obj.type == "LIGHT":
            obj.hide_render = run != ("front" if obj.name == "front" else "own")
    for material in bpy.data.materials:
        if material.get("glow"):
            nodes, on = material.node_tree.nodes, run == "own"
            if "switch" in nodes:
                nodes["switch"].inputs[1].default_value = float(on)
            else:
                nodes["Principled BSDF"].inputs["Emission Strength"].default_value = material["glow"] if on else 0.0


def stage(name, frame):
    """Builds a room as it is in one picture. The dice are thrown anew, so that nothing but the thing itself changes."""
    paper.clear()
    camera()
    lights()
    room()
    paper.RNG.seed(name)
    getattr(things, name)(moment(frame))


# ---------------------------------------------------------------- trace


def source(thing):
    """The source of a thing and of every tool it uses."""
    found, todo = {}, [thing]
    while todo:
        f = todo.pop()
        if f not in found:
            found[f] = inspect.getsource(f)
            todo += filter(inspect.isroutine, map(f.__globals__.get, set(re.findall(r"(\w+)\(", found[f])))) if inspect.isfunction(f) else ()
    return "".join(sorted(found.values()))


def mark(name, samples):
    """What a picture was made from; it is traced again when any of it has changed."""
    around = "".join(inspect.getsource(f) for f in (room, camera, lights, only, stage, moment, ease, shoot))
    return hashlib.sha256(f"{source(getattr(things, name))}{COLOURS}{around}{SIZE}{samples}{W}{H}{D}{CARD}{FRAMES}".encode()).hexdigest()[:16]


def read(path, alpha=False):
    """The linear light in an EXR file, top row first."""
    image = bpy.data.images.load(str(path))
    image.colorspace_settings.name = "Non-Color"
    flat = np.empty(image.size[0] * image.size[1] * 4, dtype=np.float32)
    image.pixels.foreach_get(flat)
    out = flat.reshape(image.size[1], image.size[0], 4)[::-1, :, : 4 if alpha else 3].copy()
    bpy.data.images.remove(image)
    return out


def shoot(name, frame, samples, size, scratch):
    """Every part of the light in one picture."""
    stage(name, frame)
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU"
    scene.cycles.use_denoising = True
    scene.cycles.max_bounces = 8
    scene.cycles.diffuse_bounces = 6
    scene.cycles.sample_clamp_indirect = 6
    scene.cycles.seed = 3  # the same grain in every picture, so that what stands still doesn't shimmer
    scene.render.threads_mode, scene.render.threads = "FIXED", THREADS
    scene.render.resolution_x, scene.render.resolution_y = size
    scene.render.image_settings.file_format = "OPEN_EXR"
    scene.render.image_settings.color_depth = "32"
    scene.view_settings.view_transform = "Raw"
    parts = {}
    for run, share in RUNS.items():
        if run == "own" and not GLOW[frame]:
            parts[run] = np.zeros((size[1], size[0], 3), dtype=np.float16)
            continue
        only(run)
        scene.cycles.samples = max(8, int(samples * share))
        path = Path(f"{scratch}-{run}.exr")
        scene.render.filepath = str(path)
        bpy.ops.render.render(write_still=True)
        parts[run] = read(path).astype(np.float16)
        path.unlink()
    return parts


def trace(work, names, samples):
    # all marks at the start: somebody may go on folding while this runs
    marks = {name: mark(name, samples) for name in names}
    for name, wanted in marks.items():
        file = work / f"{name}.npz"
        if file.exists() and str(np.load(file)["mark"]) == wanted:
            continue
        began = time.time()
        frames = [shoot(name, frame, samples, SIZE, work / name) for frame in range(FRAMES)]
        np.savez(file, mark=wanted, **{run: np.stack([parts[run] for parts in frames]) for run in RUNS})
        print(f"{name}: {FRAMES} pictures in {time.time() - began:.0f} s", flush=True)


# ---------------------------------------------------------------- print

IN = np.array([[0.842479062253094, 0.0784335999999992, 0.0792237451477643], [0.0423282422610123, 0.878468636469772, 0.0791661274605434], [0.0423756549057051, 0.0784336, 0.879142973793104]])
BACK = np.array([[1.19687900512017, -0.0980208811401368, -0.0990297440797205], [-0.0528968517574562, 1.15190312990417, -0.0989611768448433], [-0.0529716355144438, -0.0980434501171241, 1.15107367264116]])


def film(light):
    """From light to screen colours, the same way as on the stage (src/engine/light.ts)."""
    v = light @ IN.T
    v = np.clip((np.log2(np.maximum(v, 1e-10)) + 12.47393) / 16.500004, 0, 1)
    a = v * v
    b = a * a
    v = 15.5 * b * a - 40.14 * b * v + 31.96 * b - 6.868 * a * v + 0.4298 * a + 0.1191 * v - 0.00232
    v = np.maximum(v, 0) ** 1.06
    grey = v @ np.array([0.2126, 0.7152, 0.0722])
    v = grey[..., None] + (v - grey[..., None]) * 1.22
    return np.clip(v @ BACK.T, 0, 1)


def tint(hexa, strength):
    return np.array(srgb(hexa)) * strength


# how much of each part there is by night and by day: with the sun up, one's eyes don't notice a small lamp as much
MOODS = {
    "night": {"sky": tint("#5f5fa6", 0.26), "front": tint("#8e98dc", 0.16), "own": 1.0},
    "day": {"sky": tint("#d9e2fb", 1.25), "front": tint("#fff1df", 1.5), "own": 0.5},
}


def picture(parts, frame, mood, glow=None):
    """One finished picture, 8 bits."""
    share = MOODS[mood]
    own = share["own"] * (GLOW[frame] if glow is None else glow)
    light = parts["sky"][frame] * share["sky"] + parts["front"][frame] * share["front"] + parts["own"][frame] * own
    return (film(light.astype(np.float64) * 1.1) * 255 + 0.5).astype(np.uint8)


def load(work, name):
    file = np.load(work / f"{name}.npz")
    return {run: file[run].astype(np.float32) for run in RUNS}


def look(out, names, frames, get):
    """A sheet to judge the films by: a row for the night and one for the day. `get(name)` gives a film's light by picture."""
    rows = []
    for name in names:
        parts = get(name)
        rows += [np.concatenate([picture(parts, f, mood) for f in frames], axis=1) for mood in MOODS]
    Image.fromarray(np.concatenate(rows, axis=0)).save(out)
    print(out)


def write(work, names):
    """All pictures of a film side by side, a sheet for the night and one for the day."""
    OUT.mkdir(parents=True, exist_ok=True)
    total = 0
    for name in names:
        parts = load(work, name)
        for mood in MOODS:
            sheet = np.concatenate([picture(parts, f, mood) for f in range(FRAMES)], axis=1)
            path = OUT / f"{name.replace('_', '-')}-{mood}.avif"
            Image.fromarray(sheet).save(path, quality=int(os.environ.get("QUALITY", "52")), speed=2, subsampling="4:2:0")
            total += path.stat().st_size
            print(f"{path.name}: {path.stat().st_size // 1024} KB")
    print(f"{total // 1024} KB in all")


# where a film doesn't rest in its last picture: Box.astro has the same names in `rests`
RESTS = {"suspend": 2}
# how wide the sharp pictures are; the workshop is shown larger than the others
WIDE = {"workshop": 1512}


def still(work, names, samples):
    """The picture a film rests in, sharp and with the light on."""
    out = OUT.with_name("rooms")
    out.mkdir(parents=True, exist_ok=True)
    for name in names:
        wide = WIDE.get(name, 1008)
        parts = shoot(name, RESTS.get(name, FRAMES - 1), samples, (wide, wide * 5 // 6), work / name)
        parts = {run: part[None].astype(np.float32) for run, part in parts.items()}
        for mood in MOODS:
            path = out / f"{name.replace('_', '-')}-{mood}.avif"
            Image.fromarray(picture(parts, 0, mood, 1.0)).save(path, quality=int(os.environ.get("QUALITY", "60")), speed=3, subsampling="4:2:0")
            print(f"{path.name}: {path.stat().st_size // 1024} KB")


def main():
    job, *rest = sys.argv[1:]
    work = Path(rest.pop(0)).expanduser() if job != "try" else None
    if work:
        work.mkdir(parents=True, exist_ok=True)
    out = rest.pop(0) if job in ("look", "try") else None
    names = rest.pop(0) if rest and not rest[0][0].isdigit() else "all"
    names = list(things.ALL) if names == "all" else names.replace("-", "_").split(",")
    frames = [int(f) for f in rest[0].split(",")] if job in ("look", "try") and rest else [0, 4, 7, FRAMES - 1]
    if job == "try":
        half = (SIZE[0] // 2, SIZE[1] // 2)

        def draft(name):
            shots = {f: shoot(name, f, 16, half, Path(out).with_suffix("")) for f in frames}
            return {run: {f: shots[f][run].astype(np.float32) for f in frames} for run in RUNS}

        look(out, names, frames, draft)
    elif job == "trace":
        trace(work, names, int(rest[-1]) if rest and rest[-1].isdigit() else 160)
    elif job == "still":
        still(work, names, int(rest[-1]) if rest and rest[-1].isdigit() else 128)
    elif job == "look":
        look(out, names, frames, lambda name: load(work, name))
    elif job == "print":
        write(work, names)


if __name__ == "__main__":
    main()
