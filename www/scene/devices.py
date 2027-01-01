"""The devices on the pages: a PC, televisions, a phone, a handheld and computers, folded from the paper of the big stage.

Each stands on its own, with its shadow and the light of its screen on ground that isn't there, so that it can be put on
any page. As in the little rooms (boxes.py), the light is path-traced in parts, and night and day add them up differently.

    python devices.py try   <out.png> [name,name]            small and grainy, in seconds, while modelling
    python devices.py trace <work> [name,name] [samples]     path-trace them
    python devices.py print <work> [name,name]               write the pictures the pages load (src/assets/devices)
"""

import math
import os
import sys
import time
from pathlib import Path

import bpy  # first: it brings bmesh and mathutils
import numpy as np
from bpy_extras.object_utils import world_to_camera_view
from mathutils import Vector
from PIL import Image

import paper
from box_tools import RUBY, glass, lamp, lit
from boxes import film, only, read, tint
from paper import box, group, limb, move, poly, sheet, slab, srgb, tube, white
from things import gamepad, lean, rounded

ASSETS = Path(__file__).resolve().parent.parent / "src/assets"
OUT = ASSETS / "devices"
# pixels for each unit of the drawing (a television is about 1.4 wide), and how far away one stands
FINE, FAR = 400, 9.0
THREADS = int(os.environ.get("THREADS", "6"))
# around the thing there is room for its shadow and for the light that falls out of it: left, right, below, above
ROOM = (0.3, 0.3, 0.16, 0.02)
# how far a thing is turned: it looks at the PC, which stands at the left of all of them
AWAY = -0.27


def dark():
    """The devices' card, a little lighter than on the big stage: these pictures are small."""
    return paper.paper("#37313f")


def standing(objects):
    """Puts finished things on the ground, so that nothing of them is below it."""
    low = min(v.co.z for obj in objects for v in obj.data.vertices)
    return move(objects, by=(0, 0, 0.0006 - low))


def home(column, row, left=0.0, right=1.0):
    """Nightjar's Home without its words, as it shines in the house (src/data/idle.ts has the same cells), or a part of its width."""
    x, edge = lambda share: (column * 512 + 1.5 + share * 509) / 1024, 1.5
    return ASSETS / "idle.webp", (x(left), 1 - (row * 256 + 256 - edge) / 768, x(right), 1 - (row * 256 + edge) / 768)


TV, LAPTOP, HANDHELD, PHONE = home(0, 0), home(0, 1), home(1, 1), home(0, 2)


def panel(x, z, wide, high, y, thick, shows=TV, rim=0.022, r=0.02, wide_rim=None, power=9.0, seen=2.0):
    """A screen: dark card with the glass on it, on a sheet of white card whose cut edge shows all around. `shows` is a picture
    and the part of it, `wide_rim` the frame's width at the sides, if it is another one there."""
    w, h, cut = wide / 2, high / 2, 0.007
    outline = lambda more: [(x + a, z + b) for a, b in rounded(w + more, h + more, r + more)]
    sheet("back", outline(cut), y + thick * 0.35, y + thick, white())
    sheet("front", outline(0), y, y + thick * 0.4, dark())
    pane = glass((x, y - 0.0016, z), wide - 2 * (wide_rim or rim), high - 2 * rim, shows[0], power, seen, shows[1])
    for node in pane.data.materials[0].node_tree.nodes:
        if node.type == "BSDF_PRINCIPLED":
            node.inputs["Specular IOR Level"].default_value = 0.05  # the day must not lie on the picture like milk


def keys(x, y, z, wide, deep, rows=4):
    """A keyboard: a tray with folded rows."""
    box("tray", (x - wide / 2, y - deep / 2, z), (x + wide / 2, y + deep / 2, z + 0.018), white(), 0.006)
    for k in range(rows):
        at = y - deep / 2 + deep * (k + 0.5) / rows
        box("row", (x - wide / 2 + 0.016, at - deep * 0.36 / rows, z + 0.018), (x + wide / 2 - 0.016, at + deep * 0.36 / rows, z + 0.03), dark(), 0.004)


def remote(x, y, z):
    box("remote", (x - 0.024, y - 0.085, z), (x + 0.024, y + 0.085, z + 0.02), white(), 0.008, turn=-0.5)


def prop(x, y, z, wide, high, deep):
    """What small things lean on: a strip of card with one fold."""
    poly("prop", [(x - wide / 2, y, z + high), (x + wide / 2, y, z + high), (x + wide / 2, y + deep, z), (x - wide / 2, y + deep, z), (x + wide / 2, y + deep * 0.92, z), (x - wide / 2, y + deep * 0.92, z)],
               [(0, 1, 2, 3), (1, 0, 5, 4), (2, 4, 5, 3)], white())


# ---------------------------------------------------------------- the devices


def the_pc():
    """The case with the ruby in it, as under the roof. It looks at all the others."""
    w, d, h, t = 0.6, 0.6, 0.74, 0.022
    low, card = 0.03, dark()
    with group() as made:
        for z in (low, low + h - t):
            box("lid", (-w / 2, -d / 2, z), (w / 2, d / 2, z + t), card)
        for x in (-w / 2, w / 2 - t):
            box("side", (x, -d / 2, low + t), (x + t, d / 2, low + h - t), card)
        box("back", (t - w / 2, d / 2 - t, low + t), (w / 2 - t, d / 2, low + h - t), card)
        for x in (-0.22, 0.22):
            for y in (-0.21, 0.21):
                box("foot", (x - 0.04, y - 0.04, 0), (x + 0.04, y + 0.04, low), card)
        # the inside is folded towards the ruby, so that its light finds facets
        x0, x1, z0, z1, middle = t - w / 2, w / 2 - t, low + t, low + h - t, low + h / 2
        rim = [(x0, -0.16, z0), (x1, -0.16, z0), (x1, -0.16, z1), (x0, -0.16, z1)]
        half = [((a[0] + b[0]) / 2, -0.05, (a[2] + b[2]) / 2) for a, b in zip(rim, rim[1:] + rim[:1])]
        ring = [p for pair in zip(rim, half) for p in pair]
        poly("folds", [(0, 0.22, middle), *ring], [(0, 1 + k, 1 + (k + 1) % 8) for k in range(8)], paper.paper("#3a3448"))
        # seen from the left of it, the ruby stands a little to the right in its case
        x, r, shine = 0.035, 0.222, lit("the ruby", RUBY, 1.6, 0.72, (-0.7, -0.25, 0.67))
        shine.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (*srgb("#8a1230"), 1)
        waist = [(x + math.sin(k * math.tau / 8) * r, -0.04 - math.cos(k * math.tau / 8) * r * 0.72, middle) for k in range(8)]
        ruby = poly("ruby", [(x, -0.04, middle + r * 1.02), *waist, (x, -0.04, middle - r * 1.02)],
                    [(0, 1 + k, 1 + (k + 1) % 8) for k in range(8)] + [(9, 1 + (k + 1) % 8, 1 + k) for k in range(8)], shine)
    move(made.objects, turn=0.3)
    # its light falls on everything but itself, or its facets would all be as bright
    others = bpy.data.collections.new("not the ruby")
    others.objects.link(ruby)
    others.collection_objects[0].light_linking.link_state = "EXCLUDE"
    lamp((0.1, -0.34, middle), RUBY, 9, 0.12).light_linking.receiver_collection = others
    return True


def television(feet):
    """A television on two feet or on one in the middle."""
    wide, high, low = 1.42, 0.815, 0.125
    panel(0, low + high / 2, wide, high, 0, 0.035, rim=0.017, r=0.012)
    box("belly", (-0.42, 0.03, low + 0.06), (0.42, 0.075, low + 0.42), dark(), 0.02)
    if feet == 2:
        for side in (-1, 1):
            for y in (-0.15, 0.17):
                limb("foot", (side * 0.55, y, 0.006), (side * 0.47, 0.018, low + 0.02), 0.012, 0.02, dark(), 4)
    else:
        box("neck", (-0.12, 0.02, 0.02), (0.12, 0.05, low + 0.1), dark(), 0.006)
        slab("foot", [(-0.34, 0.13), (-0.27, -0.13), (0.27, -0.13), (0.34, 0.13)], 0, 0.022, dark())


def tv():
    television(2)
    # the stick with the app on it looks out from behind
    box("stick", (0.7, 0.014, 0.43), (0.785, 0.034, 0.472), dark(), 0.005)
    remote(0.34, -0.3, 0)


def lgtv():
    television(1)


def appletv():
    television(2)
    box("little box", (0.5, -0.36, 0), (0.7, -0.16, 0.062), dark(), 0.022, turn=0.1)
    remote(0.3, -0.33, 0)


def phone():
    """Held sideways it is as wide as a hand is long; here it leans on a strip of card, and the controller lies before it."""
    with group() as made:
        panel(0, 0.215, 0.92, 0.43, 0, 0.034, PHONE, 0.016, 0.06)
        sheet("eye", [(-0.415 + a, 0.215 + b) for a, b in rounded(0.013, 0.013, 0.012)], -0.0034, -0.0018, dark())
    lean(made.objects, (0, 0, 0), 0.2)
    move(standing(made.objects), by=(0, 0.1, 0))
    prop(0, 0.19, 0, 0.34, 0.36, 0.24)
    with group() as pad:
        gamepad((0, 0, 0.022))
    for obj in pad.objects:
        obj.data.materials[0] = white()
    move(pad.objects, scale=2.3, turn=0.3)
    move(standing(pad.objects), by=(0.3, -0.4, 0))


def desktop():
    panel(0, 0.5, 1.14, 0.665, 0, 0.034, LAPTOP, 0.016, 0.014)
    box("neck", (-0.07, 0.03, 0.02), (0.07, 0.062, 0.42), white(), 0.008)
    slab("foot", [(-0.22, 0.15), (-0.19, -0.11), (0.19, -0.11), (0.22, 0.15)], 0, 0.018, white())
    keys(-0.08, -0.36, 0, 0.62, 0.2)
    box("mouse", (0.36, -0.42, 0), (0.43, -0.3, 0.036), white(), 0.016)


def handheld():
    """As in the bed, only larger: dark card, two sticks, a cross and four buttons."""
    k = 3.45
    body, key = dark(), paper.paper("#6d6876")
    with group() as made:
        panel(0, 0, 0.292 * k, 0.116 * k, 0, 0.06, HANDHELD, 0.0065 * k, 0.026 * k, 0.054 * k)
        for side in (-1, 1):
            tube("grip", [(side * 0.124 * k, 0.09, 0.05 * k), (side * 0.128 * k, 0.1, 0), (side * 0.126 * k, 0.09, -0.05 * k)], [0.012 * k, 0.018 * k, 0.013 * k], 6, body)
            limb("stick", (side * 0.121 * k, 0.004, 0.024 * k), (side * 0.121 * k, -0.04, 0.024 * k), 0.009 * k, 0.0115 * k, key, 9)
            box("trigger", ((side * 0.118 - 0.022) * k, 0.012, 0.055 * k), ((side * 0.118 + 0.022) * k, 0.08, 0.065 * k), key, 0.01)
        for a, b in ((1, 0), (0, 1), (-1, 0), (0, -1)):
            at = ((0.121 + a * 0.0085) * k, (-0.014 + b * 0.0085) * k)
            limb("button", (at[0], 0.002, at[1]), (at[0], -0.014, at[1]), 0.0043 * k, 0.0038 * k, key, 7)
        for a, b in ((0.0125, 0.0036), (0.0036, 0.0125)):
            box("cross", ((-0.121 - a) * k, -0.011 + b / 10, (-0.014 - b) * k), ((-0.121 + a) * k, 0.002, (-0.014 + b) * k), key)
    lean(made.objects, (0, 0, 0), 0.2)
    standing(made.objects)
    prop(0, 0.14, 0, 0.42, 0.3, 0.22)


def mac():
    """An open laptop out of white card."""
    card = white()
    box("base", (-0.55, -0.4, 0.008), (0.55, 0.33, 0.044), card, 0.012)
    for k in range(5):
        at = 0.215 - k * 0.078
        box("row", (-0.47, at - 0.029, 0.044), (0.47, at + 0.029, 0.05), dark(), 0.002)
    box("pad", (-0.17, -0.37, 0.044), (0.17, -0.18, 0.047), white(), 0.001)
    with group() as lid:
        panel(0, 0.36, 1.1, 0.71, 0.33, 0.028, LAPTOP, 0.018, 0.026)
    lean(lid.objects, (0, 0.345, 0.03), 0.17)


def ipad():
    """A tablet that leans, and a phone in front of it."""
    with group() as made:
        panel(0, 0.3, 0.82, 0.6, 0, 0.026, home(0, 1, 0.0, 0.875), 0.024, 0.04)
    lean(made.objects, (0, 0, 0), 0.24)
    move(standing(made.objects), by=(-0.1, 0.08, 0))
    prop(-0.1, 0.2, 0, 0.34, 0.42, 0.26)
    with group() as made:
        panel(0, 0.225, 0.224, 0.45, 0, 0.026, (ASSETS / "shots/phone-home-en-night.webp", (0.0, 0.0, 1.0, 1.0)), 0.011, 0.034)
        sheet("island", [(a, 0.415 + b) for a, b in rounded(0.026, 0.0075, 0.007)], -0.0034, -0.0018, dark())
    lean(made.objects, (0, 0, 0), 0.2)
    move(standing(made.objects), by=(0.36, -0.2, 0))
    prop(0.36, -0.13, 0, 0.13, 0.27, 0.16)


def pane(x, z, wide, high, r, rim=0.0145):
    """What is held in the air: a screen with corners as round as the real ones, or they would look out behind them."""
    panel(x, z, wide, high, 0, 0.036, rim=rim, r=r, power=0.6, seen=0.0)
    flat = bpy.data.objects["glass"].data
    outline = rounded(wide / 2 - rim, high / 2 - rim, r - rim)
    flat.clear_geometry()
    flat.from_pydata([(x + a, -0.0016, z + b) for a, b in outline], [], [tuple(range(len(outline)))])


def held():
    """A phone held upright in one hand, its screen towards whoever holds it. It hangs in the air: a scene is put behind it,
    and one of the app's real pictures into the hole where its glass is (apps.mjs)."""
    pane(0, 1.12, 0.47, 1.0, 0.072)
    with group() as made:
        palm = [(0.3, 0.19, 0.36), (0.235, 0.17, 0.56), (0.15, 0.145, 0.78), (0.07, 0.13, 1.0)]
        tube("palm", palm, [(0.13, 0.08), (0.185, 0.085), (0.2, 0.072), (0.17, 0.05)], 8, white(), (1, 0, 0.32))
        for k, z in enumerate((1.17, 1.055, 0.945, 0.845)):
            short = 0.014 * (k == 0) + 0.03 * (k == 3)
            way = [(0.02, 0.15, z - 0.06), (-0.17, 0.145, z - 0.02), (-0.318 + short, 0.088, z + 0.012), (-0.322 + short, 0.012, z + 0.026), (-0.268 + short / 2, -0.036, z + 0.032), (-0.236, -0.04, z + 0.034)]
            tube("finger", way, [0.05, 0.051, 0.05, 0.046, 0.038, 0.018], 6, white(), (0, 0, 1))
        tube("thumb", [(0.235, 0.15, 0.64), (0.335, 0.085, 0.8), (0.318, 0.012, 0.97), (0.262, -0.033, 1.085)], [0.078, 0.07, 0.055, 0.03], 6, white(), (0, 0, 1))
        sleeve = [(0.285, 0.185, 0.47), (0.335, 0.2, 0.26), (0.43, 0.23, -0.08), (0.56, 0.27, -0.5)]
        tube("sleeve", sleeve, [(0.168, 0.118), (0.198, 0.145), (0.222, 0.165), (0.25, 0.185)], 9, white(), (1, 0, 0.2))
        tube("cuff", [(0.276, 0.182, 0.51), (0.29, 0.187, 0.45), (0.303, 0.19, 0.395)], [(0.178, 0.126), (0.19, 0.137), (0.18, 0.128)], 9, white(), (1, 0, 0.2))
    return True


def hands(edge, grip, thumbs, top=None):
    """Two hands that hold something wide by its ends, `edge` from the middle: the palms behind it and the thumbs in front.
    `grip` is how high the thumbs come round the edge, `thumbs` where each of them ends. A finger lies over the upper edge, if
    `top` says where that is."""
    for side, tip in zip((-1, 1), thumbs):
        at = lambda *way: [(side * (edge + x), y, grip + z) for x, y, z in way]
        across = (side, 0, 0.32)
        tube("palm", at((0.1, 0.19, -0.42), (0.065, 0.17, -0.22), (-0.03, 0.145, 0.0), (-0.13, 0.13, 0.17)), [(0.13, 0.08), (0.18, 0.085), (0.19, 0.072), (0.15, 0.05)], 8, white(), across)
        if top:
            way = [(edge - 0.1, 0.14, grip + 0.14), (edge - 0.085, 0.12, top - 0.02), (edge - 0.115, 0.066, top + 0.046), (edge - 0.165, 0.004, top + 0.05), (edge - 0.2, -0.026, top + 0.03)]
            tube("finger", [(side * x, y, z) for x, y, z in way], [0.055, 0.054, 0.05, 0.044, 0.022], 6, white(), (0, 1, 0))
        tube("thumb", [*at((0.05, 0.15, -0.17), (0.1, 0.07, -0.06), (0.062, -0.022, 0.02)), (side * (tip[0] + 0.035), -0.05, tip[1] - 0.02), (side * tip[0], -0.05, tip[1])], [0.08, 0.072, 0.06, 0.046, 0.026], 6, white(), (0, 0, 1))
        tube("sleeve", at((0.095, 0.185, -0.31), (0.13, 0.2, -0.52), (0.2, 0.23, -0.86), (0.3, 0.27, -1.28)), [(0.168, 0.118), (0.198, 0.145), (0.222, 0.165), (0.25, 0.185)], 9, white(), (side, 0, 0.2))
        tube("cuff", at((0.088, 0.182, -0.27), (0.1, 0.187, -0.33), (0.112, 0.19, -0.385)), [(0.178, 0.126), (0.19, 0.137), (0.18, 0.128)], 9, white(), (side, 0, 0.2))


def held_wide():
    """A phone held sideways in both hands, the thumbs where the buttons on its screen are."""
    pane(0, 1.12, 1.0, 0.466, 0.072)
    hands(0.5, 1.03, ((0.404, 1.11), (0.44, 1.07)), 1.353)
    return True


def held_fold():
    """A phone that folds, opened, in both hands: two halves and the hinge between them."""
    wide, high, z = 0.94, 1.04, 1.12
    pane(0, z, wide, high, 0.062)
    for end in (-1, 1):
        box("hinge", (-0.017, -0.003, z + end * high / 2 - 0.012), (0.017, 0.036, z + end * high / 2 + 0.012), dark(), 0.003)
    hands(wide / 2, 0.9, ((0.418, 1.0), (0.418, 1.0)))
    return True


ALL = {"pc": the_pc, "phone": phone, "tv": tv, "lgtv": lgtv, "desktop": desktop, "handheld": handheld, "mac": mac, "ipad": ipad, "appletv": appletv, "held": held, "held-wide": held_wide, "held-fold": held_fold}
# These hang in the air, and the pages don't show them by themselves: apps.mjs puts them before a scene, larger than the others.
IN_THE_AIR = {"held": 900, "held-wide": 900, "held-fold": 900}


# ---------------------------------------------------------------- light and camera


def lights():
    """The light comes from the upper left, as everywhere on the site."""
    scene = bpy.context.scene
    scene.world = bpy.data.worlds.new("sky")
    scene.world.use_nodes = True
    data = bpy.data.lights.new("front", "AREA")
    data.shape, data.size, data.energy = "DISK", 1.6, 640
    obj = bpy.data.objects.new("front", data)
    obj.location = (-3.4, -3.9, 5.0)
    obj.rotation_euler = (Vector((0, 0, 0.4)) - obj.location).to_track_quat("-Z", "Y").to_euler()
    scene.collection.objects.link(obj)


def camera(fine):
    """It stands straight before the thing, a little higher, and shifts its lens so that the thing fills the picture."""
    eye = Vector((0, -FAR, 2.55))
    shown = [obj.matrix_world @ v.co for obj in bpy.data.objects if obj.type == "MESH" and obj.name != "ground" for v in obj.data.vertices]
    flat = [((p.x - eye.x) * FAR / (p.y - eye.y), (p.z - eye.z) * FAR / (p.y - eye.y)) for p in shown]
    left, right = min(x for x, _ in flat) - ROOM[0], max(x for x, _ in flat) + ROOM[1]
    low, high = min(z for _, z in flat) - ROOM[2], max(z for _, z in flat) + ROOM[3]
    size = [round((right - left) * fine / 2) * 2, round((high - low) * fine / 2) * 2]
    wide, tall = size[0] / fine, size[1] / fine
    data = bpy.data.cameras.new("camera")
    data.sensor_fit, data.sensor_width, data.lens = "HORIZONTAL", 1.0, FAR / wide
    data.shift_x, data.shift_y = (left + wide / 2) / wide, (low + tall / 2) / wide
    obj = bpy.data.objects.new("camera", data)
    obj.location, obj.rotation_euler = eye, (math.radians(90), 0, 0)
    bpy.context.scene.collection.objects.link(obj)
    bpy.context.scene.camera = obj
    return size


def shoot(name, samples, fine, scratch):
    """The parts of the light on the thing, how much of each the ground still gets, and what the screen throws on it."""
    paper.clear()
    lights()
    paper.RNG.seed(name)
    with group() as made:
        turned = ALL[name]()
    if not turned:
        move(made.objects, turn=AWAY)
    low = -9 if name in IN_THE_AIR else 0
    slab("ground", [(-6, -6), (6, -6), (6, 8), (-6, 8)], low - 0.02, low, paper.paper("#d8d4cc"))
    ground = bpy.data.objects["ground"]
    size = camera(fine)
    if name in IN_THE_AIR:
        bpy.data.objects["glass"].is_holdout = True  # a hole where it is seen: what it shows lies behind the picture
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU"
    scene.cycles.use_denoising = True
    scene.cycles.max_bounces, scene.cycles.diffuse_bounces, scene.cycles.sample_clamp_indirect = 8, 6, 6
    scene.render.threads_mode, scene.render.threads = "FIXED", THREADS
    scene.render.resolution_x, scene.render.resolution_y = size
    scene.render.image_settings.file_format, scene.render.image_settings.color_depth = "OPEN_EXR", "32"
    scene.render.image_settings.color_mode = "RGBA"
    scene.view_settings.view_transform = "Raw"

    def take(run, catcher, hidden=False):
        only(run)
        scene.render.film_transparent = True
        ground.is_shadow_catcher, ground.hide_render = catcher, hidden
        scene.cycles.samples = samples
        path = Path(f"{scratch}-{run}.exr")
        scene.render.filepath = str(path)
        bpy.ops.render.render(write_still=True)
        out = read(path, alpha=True)
        path.unlink()
        return out

    cover = take("sky", False, hidden=True)[..., 3]
    parts = {"cover": cover}
    for run in ("sky", "front"):
        both = take(run, True)
        parts[run], parts[f"{run} shade"] = both[..., :3], both[..., 3]
    parts["own"] = take("own", False)[..., :3]
    parts = {key: value.astype(np.float16) for key, value in parts.items()}
    if name in IN_THE_AIR:
        # where the glass lies in the picture: left, top, right and bottom, as parts of it
        screen = bpy.data.objects["glass"]
        seen = [world_to_camera_view(scene, scene.camera, screen.matrix_world @ v.co) for v in screen.data.vertices]
        parts["glass"] = np.array([min(p.x for p in seen), 1 - max(p.y for p in seen), max(p.x for p in seen), 1 - min(p.y for p in seen)])
    return parts


# ---------------------------------------------------------------- print

MOODS = {
    "night": {"sky": tint("#5f5fa6", 0.42), "front": tint("#8e98dc", 0.34), "own": 1.0},
    "day": {"sky": tint("#d9e2fb", 1.15), "front": tint("#fff1df", 0.95), "own": 0.95},
}


def picture(parts, mood, fine=FINE):
    """One finished picture with its transparency, 8 bits."""
    share = MOODS[mood]
    parts = {key: value.astype(np.float64) for key, value in parts.items()}
    cover = np.clip(parts["cover"], 0, 1)[..., None]
    light = parts["sky"] * share["sky"] + parts["front"] * share["front"] + parts["own"] * cover * share["own"]
    thing = film(light / np.maximum(cover, 1e-3) * 1.1)
    # the ground: as much darker as the thing stands in its light, and lit by the screen, where the page is dark
    weight = [np.mean(share[run]) for run in ("sky", "front")]
    shade = sum(w * np.clip(parts[f"{run} shade"], 0, 1) for w, run in zip(weight, ("sky", "front"))) / sum(weight)
    shade = np.clip((shade[..., None] - cover) / np.maximum(1 - cover, 1e-3), 0, 1) * (0.62 if mood == "day" else 0.8)
    glow = film(parts["own"] * share["own"] * 0.55 * 1.1) if mood == "night" else np.zeros_like(thing)
    strong = glow.max(axis=-1, keepdims=True)
    alpha = 1 - (1 - shade) * (1 - strong)
    colour = np.where(alpha > 1e-4, glow / np.maximum(alpha, 1e-4), 0)
    if mood == "day":
        colour = np.broadcast_to(np.array([0.24, 0.2, 0.3]), colour.shape)
    # it fades out in a round patch, so that nobody sees where the picture ends
    h, w = cover.shape[:2]
    y, x = np.mgrid[0:h, 0:w]
    foot = h - 1 - (ROOM[2] + 0.1) * fine
    away = np.hypot((x - (w - 1) / 2) / (w / 2), np.where(y > foot, (y - foot) / (h - 1 - foot), 0))
    k = np.clip((1 - away) / 0.5, 0, 1)
    alpha = alpha * (k * k * (3 - 2 * k))[..., None]
    whole = cover + alpha * (1 - cover)
    rgb = (thing * cover + colour * alpha * (1 - cover)) / np.maximum(whole, 1e-4)
    return (np.concatenate([np.clip(rgb, 0, 1), whole], axis=-1) * 255 + 0.5).astype(np.uint8)


def look(out, all_parts, fine=FINE):
    """A sheet to judge them by: night above day, each on its page's colour."""
    rows = []
    for mood, ground in (("night", "#100d19"), ("day", "#f6f4f8")):
        tiles = [Image.fromarray(picture(parts, mood, fine)) for parts in all_parts]
        sheet = Image.new("RGBA", (sum(t.width for t in tiles), max(t.height for t in tiles)), ground)
        x = 0
        for tile in tiles:
            sheet.alpha_composite(tile, (x, sheet.height - tile.height))
            x += tile.width
        rows.append(sheet)
    whole = Image.new("RGB", (max(r.width for r in rows), sum(r.height for r in rows)))
    y = 0
    for row in rows:
        whole.paste(row.convert("RGB"), (0, y))
        y += row.height
    whole.save(out)
    print(out)


def main():
    job, *rest = sys.argv[1:]
    where = Path(rest.pop(0)).expanduser()
    names = rest.pop(0) if rest and not rest[0].isdigit() else "all"
    names = list(ALL) if names == "all" else names.split(",")
    if job == "try":
        look(where, [shoot(name, 24, 160, where.with_suffix("")) for name in names], 160)
    elif job == "trace":
        where.mkdir(parents=True, exist_ok=True)
        for name in names:
            began = time.time()
            np.savez(where / f"{name}.npz", **shoot(name, int(rest[0]) if rest else 256, IN_THE_AIR.get(name, FINE), where / name))
            print(f"{name}: {time.time() - began:.0f} s", flush=True)
    elif job == "print":
        OUT.mkdir(parents=True, exist_ok=True)
        for name in names:
            parts = dict(np.load(where / f"{name}.npz"))
            pane = parts.pop("glass", None)
            if pane is not None:
                print(f"{name}: its glass is at {[round(float(v), 5) for v in pane]}")
            for mood in MOODS:
                path = (OUT if pane is None else Path(__file__).resolve().parent) / f"{name}-{mood}.avif"
                Image.fromarray(picture(parts, mood, FINE if pane is None else IN_THE_AIR[name])).save(path, quality=int(os.environ.get("QUALITY", "58")), speed=2, subsampling="4:2:0")
                print(f"{path.name}: {path.stat().st_size // 1024} KB")
        if rest:
            look(rest[0], [dict(np.load(where / f"{name}.npz")) for name in names])


if __name__ == "__main__":
    main()
