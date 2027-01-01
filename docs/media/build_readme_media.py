#!/usr/bin/env python3
"""Builds the pictures and short films in the README and the guides from real captures.

    python docs/media/build_readme_media.py <captures> [hero] [why] [steps] [screens] [friends] [couch] [work] [agent]
                                                       [mac] [deck] [console] [guides]

docs/media/README.md says how each capture is taken. <captures> then holds:

    console/stills/<name>.png              a page of the console, or a part of one
    console/browser/{guest,work}.png       the pages a browser gets
    console/decky/panel.png                the panel on a Steam Deck
    console/films/<film>/frames.txt, ...   the console in motion
    console/game/<name>/0000.png, ...      the website's racing game, frame by frame
    app/*.png, desktop/*.png               Nightjar's own screens, drawn by its tests
    couch/*.png, setup/*.png               the couch menu and the Windows installer, drawn by the host's tests

Everything shown is a demo: made-up answers, a sample library with original art, a game that exists only on the
website. Nothing here is a measurement.

Outputs: docs/media/readme/ and docs/media/showcase/, below README_OUT when it is set, for a trial that leaves the
repository's pictures alone. Needs Pillow.
"""
import io
import math
import os
import re
import sys
from concurrent.futures import ThreadPoolExecutor
from functools import lru_cache
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFilter, ImageFont

REPO = Path(__file__).resolve().parents[2]
OUT = Path(os.environ.get('README_OUT', REPO)).resolve()
HOST_OUT = OUT / 'docs/media/readme'
GUIDE_OUT = OUT / 'docs/media/showcase'

# Sizes below are CSS pixels, as GitHub lays them out: the README's column is 838 wide on a desktop and 294 on a small
# phone. The files hold twice that, so they stay sharp on a dense screen. Two of the small pictures and the space between
# them fill the column; its words stay readable where a narrow window or a phone makes them smaller.
DENSE = 2
WIDE, NARROW = 838, 294
TILE, PICTURE = (416, 360), (416, 268)


def px(value):
    return round(value * DENSE)


@lru_cache
def token(name):
    """A colour from the console's own design tokens, so what is drawn around a picture matches what is in it."""
    css = (REPO / 'rust/web/src/styles/tokens.css').read_text(encoding='utf-8')
    block = re.search(r"^:root\[data-theme='dark'\]\s*\{([^}]*)\}", css, re.MULTILINE).group(1)
    return re.search(rf'^\s*{name}:\s*(#[0-9a-f]{{6}});', block, re.MULTILINE).group(1)


@lru_cache
def font(size, weight):
    return ImageFont.truetype(str(REPO / f'client/site/assets/Figtree-{weight}.ttf'), px(size))


def shot(captures, name, width=None):
    """A capture, `width` CSS pixels wide."""
    picture = Image.open(captures / name).convert('RGB')
    return picture if width is None else resized(picture, px(width))


def card(captures, name, width, rows=(0, None)):
    """A card of the console, `width` wide, or only its `rows` (from, to) in its own pixels. It loses the hairline the page
    draws around it: where it stands here, it gets its own, at its round corner."""
    picture, line = shot(captures, f'console/stills/{name}.png'), 4
    top, bottom = (side * picture.width // 418 if side is not None else picture.height for side in rows)
    return resized(picture.crop((line, max(line, top), picture.width - line, min(picture.height - line, bottom))), px(width))


def resized(image, width):
    return image.resize((width, round(image.height * width / image.width)), Image.LANCZOS)


def fill(image, size, at=(0.5, 0.5)):
    """Fills `size` pixels with the image, cropped around `at`."""
    scale = max(size[0] / image.width, size[1] / image.height)
    image = image.resize((round(image.width * scale), round(image.height * scale)), Image.LANCZOS)
    left, top = round((image.width - size[0]) * at[0]), round((image.height - size[1]) * at[1])
    return image.crop((left, top, left + size[0], top + size[1]))


@lru_cache
def rounded(size, radius):
    """An antialiased rounded rectangle, as a mask."""
    mask = Image.new('L', (size[0] * 4, size[1] * 4), 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, size[0] * 4 - 1, size[1] * 4 - 1), radius=radius * 4, fill=255)
    return mask.resize(size, Image.LANCZOS)


@lru_cache
def edge(size, radius, line, colour):
    """A hairline along that shape, to lay over a picture."""
    inner = Image.new('L', size, 0)
    inner.paste(rounded((size[0] - 2 * line, size[1] - 2 * line), radius - line), (line, line))
    ring = Image.new('RGBA', size, colour)
    clear = ring.getpixel((0, 0))[3]
    ring.putalpha(ImageChops.subtract(rounded(size, radius), inner).point(lambda level: level * clear // 255))
    return ring


def shadow(canvas, at, size, radius, *, drop=10, blur=16, strength=0.6):
    """A soft shadow for what is about to stand at `at`. All in pixels of the file, but the shadow's own measures."""
    shade = Image.new('L', canvas.size, 0)
    shade.paste(rounded(size, radius), (at[0], at[1] + px(drop)))
    shade = shade.filter(ImageFilter.GaussianBlur(px(blur))).point(lambda value: round(value * strength))
    canvas.paste(Image.new('RGB', canvas.size, '#000000'), (0, 0), shade)


def lay(canvas, ring, at):
    """Something half clear, on a picture or on a layer that is clear itself."""
    if canvas.mode == 'RGBA':
        canvas.alpha_composite(ring, at)
    else:
        canvas.paste(ring, at, ring)


def put(canvas, picture, at, radius, *, line='#ffffff26', shade=True):
    """A picture with round corners and a hairline, standing in the canvas at `at` (CSS pixels)."""
    at = tuple(px(value) for value in at)
    if shade:
        shadow(canvas, at, picture.size, px(radius))
    canvas.paste(picture, at, rounded(picture.size, px(radius)))
    lay(canvas, edge(picture.size, px(radius), 2, line), at)


def device(canvas, box, radius, bezel, *, foot=None, base=None):
    """An empty screen for `box` (left, top, width, height in CSS pixels), its frame around it. Returns where its picture goes."""
    left, top, width, height = box
    outer = (px(width + 2 * bezel), px(height + 2 * bezel))
    at = (px(left - bezel), px(top - bezel))
    draw = ImageDraw.Draw(canvas)
    if foot:
        # A TV's foot and its neck.
        middle, under = left + width / 2, top + height + bezel
        draw.rectangle([px(middle - 17), px(under - 2), px(middle + 17), px(under + 11)], fill='#1b1a20')
        draw.rounded_rectangle([px(middle - foot / 2), px(under + 9), px(middle + foot / 2), px(under + 14)], radius=px(2.5), fill='#2a2930')
    shadow(canvas, at, outer, px(radius + bezel))
    if base:
        # A laptop's lower half, seen from the front.
        below = top + height + bezel - 1
        draw.rounded_rectangle([px(left - bezel - base), px(below), px(left + width + bezel + base), px(below + 11)], radius=px(5), fill='#3a3941')
        draw.rectangle([px(left - bezel - base), px(below), px(left + width + bezel + base), px(below + 4)], fill='#4b4a54')
        draw.rounded_rectangle([px(left + width / 2 - 34), px(below), px(left + width / 2 + 34), px(below + 4)], radius=px(2), fill='#2c2b32')
    canvas.paste(Image.new('RGB', outer, '#050507'), at, rounded(outer, px(radius + bezel)))
    lay(canvas, edge(outer, px(radius + bezel), 2, '#ffffff38'), at)
    return (px(left), px(top)), (px(width), px(height)), rounded((px(width), px(height)), px(radius))


def on(canvas, place, picture, at=(0.5, 0.5)):
    """Shows `picture` on the screen `device` returned."""
    where, size, mask = place
    canvas.paste(picture if picture.size == size else fill(picture, size, at), where, mask)


def stage(captures, size, name='still-friends', dark=0.62):
    """What a wide picture stands on: the game itself, out of focus."""
    size = tuple(px(value) for value in size)
    ground = fill(shot(captures, f'console/game/{name}/0000.png'), size).filter(ImageFilter.GaussianBlur(px(30)))
    return Image.blend(ground, Image.new('RGB', size, token('--bg')), dark)


def words(canvas, at, text, size, weight, colour, anchor='ls'):
    ImageDraw.Draw(canvas).text((px(at[0]), px(at[1])), text, font=font(size, weight), fill=colour, anchor=anchor)


def label(canvas, at, text, *, size=13, anchor='left'):
    """A small label over a picture. `at` is its upper corner."""
    width = font(size, 700).getlength(text) / DENSE + 20
    left = at[0] - (width if anchor == 'right' else width / 2 if anchor == 'middle' else 0)
    box = (px(width), px(size + 13))
    ground = canvas.crop((px(left), px(at[1]), px(left) + box[0], px(at[1]) + box[1])).filter(ImageFilter.GaussianBlur(px(5)))
    canvas.paste(Image.blend(ground, Image.new('RGB', box, '#0b0a0e'), 0.66), (px(left), px(at[1])), rounded(box, box[1] // 2))
    words(canvas, (left + width / 2, at[1] + (size + 13) / 2), text, size, 700, '#f6f5f8', 'mm')


MAX_LOSSLESS_BYTES = 60_000


def save(image, target, radius=14, line=None):
    """A finished picture, its corners round and clear. Without loss where that stays small, which keeps small words sharpest."""
    image = image.convert('RGBA')
    if radius:
        ring = edge(image.size, px(radius), 2, line or '#ffffff22')
        image.alpha_composite(ring)
        image.putalpha(rounded(image.size, px(radius)))
    target.parent.mkdir(parents=True, exist_ok=True)
    image.save(target, 'WEBP', lossless=True, quality=90, method=6)
    if target.stat().st_size > MAX_LOSSLESS_BYTES:
        image.save(target, 'WEBP', quality=88, method=6)
    print(f'{target.relative_to(OUT)}  {image.width}x{image.height}  {target.stat().st_size // 1024} KB', flush=True)


def coded(picture, quality):
    """What an animated WebP holds of one picture: the still file without its header."""
    file = io.BytesIO()
    picture.save(file, 'WEBP', quality=quality, method=6, exact=True)
    data, at, kept = file.getvalue(), 12, b''
    while at < len(data):
        end = at + 8 + int.from_bytes(data[at + 4:at + 8], 'little')
        end += end % 2
        if data[at:at + 4] in (b'ALPH', b'VP8 ', b'VP8L'):
            kept += data[at:end]
        at = end
    return kept


BLOCK = 16  # What WebP codes at a time, so what a film replaces at a time.


def changed(now, shown, least):
    """One pixel for every block, white where the film is more than `least` levels away from what is on the screen."""
    red, green, blue = ImageChops.difference(now, shown).split()
    most = ImageChops.lighter(ImageChops.lighter(red, green), blue)
    return most.point(lambda level: 255 if level > least else 0).reduce(BLOCK).point(lambda level: 255 if level else 0)


def film(frames, target, fps, quality, dense=1.5, radius=14, still=None, least=3):
    """An animated WebP, which GitHub plays in the README itself, with the pictures' round corners. It has `dense` pixels for a
    CSS pixel: a film is large, and what moves needs fewer. The first picture is coded best, for the parts that stay.
    The one at `still` seconds is kept as a picture of its own, for whoever asks for less motion.

    Put together here from the blocks that changed by more than `least` levels: 0 for a game, where a block that stays shows as
    a square in a sky that moves. The encoder's own animation passes over every step of a few levels, so a fade never gets to
    its end and leaves dark marks behind.
    """
    shown, steps, size = None, [], None
    with ThreadPoolExecutor(6) as pool:
        for at, now in enumerate(frames):
            if still is not None and at == round(still * fps):
                save(now, target.with_name(f'{target.stem}-still.webp'))
            if size is None:
                size = tuple(round(side * dense / DENSE / 2) * 2 for side in now.size)
                shape = rounded(size, round(radius * dense))
                line = edge(size, round(radius * dense), 2, '#ffffff22')
                inside = shape.point(lambda level: 255 if level == 255 else 0)
            now = now.resize(size, Image.LANCZOS) if now.size != size else now.copy()
            now.paste(line, (0, 0), line)
            moved = changed(now, shown, least) if shown else Image.new('L', [-(-side // BLOCK) for side in size], 255)
            if not moved.getbbox():
                steps[-1][2] += 1
                continue
            # The blocks beside the changed ones are coded too, though not shown: against an empty one, an edge would smear.
            beside = moved.filter(ImageFilter.MaxFilter(3))
            moved, beside = (grid.resize((grid.width * BLOCK, grid.height * BLOCK), Image.NEAREST).crop((0, 0, *size))
                             for grid in (moved, beside))
            part = Image.composite(now, Image.new('RGB', size), beside)
            part.putalpha(ImageChops.darker(moved, inside if shown else shape))
            box = moved.getbbox()
            steps.append([box, pool.submit(coded, part.crop(box), quality if shown else 82), 1])
            shown = Image.composite(now, shown, moved) if shown else now

    def three(value):
        return value.to_bytes(3, 'little')

    def chunk(name, body):
        return name + len(body).to_bytes(4, 'little') + body + b'\0' * (len(body) % 2)

    whole = chunk(b'VP8X', b'\x12\0\0\0' + three(size[0] - 1) + three(size[1] - 1)) + chunk(b'ANIM', bytes(6))
    frame = 0
    for (left, top, right, bottom), picture, held in steps:
        began, ended = (round(at * 1000 / fps) for at in (frame, frame + held))
        frame += held
        whole += chunk(b'ANMF', three(left // 2) + three(top // 2) + three(right - left - 1) + three(bottom - top - 1)
                       + three(ended - began) + b'\0' + picture.result())
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_bytes(chunk(b'RIFF', b'WEBP' + whole))
    print(f'{target.relative_to(OUT)}  {size[0]}x{size[1]}  {frame / fps:.1f} s  {target.stat().st_size // 1024} KB', flush=True)


def eased(at):
    """From 0 to 1, slow at both ends."""
    at = min(1, max(0, at))
    return at * at * (3 - 2 * at)


# --- The small pictures: a picture, a name and a line, which GitHub sets two in a row on a desktop and one on a phone ---


def tile(title, line, number=None):
    """An empty one with its words. The picture goes into its upper part."""
    canvas = Image.new('RGB', tuple(px(value) for value in TILE), token('--bg'))
    left, base = 22, PICTURE[1] + 36
    if number:
        box = (px(28), px(28))
        canvas.paste(token('--accent'), (px(left), px(base - 23)), rounded(box, px(14)))
        words(canvas, (left + 14, base - 9), str(number), 16, 700, '#ffffff', 'mm')
    words(canvas, (left + (38 if number else 0), base), title, 25, 700, token('--ink'))
    assert font(18, 400).getlength(line) <= px(TILE[0] - 2 * left), f'too long: {line}'
    words(canvas, (left, base + 31), line, 18, 400, token('--ink-2'))
    return canvas


def why(captures):
    """The reasons: one real picture each."""
    size = tuple(px(value) for value in PICTURE)

    def latency(canvas):
        # The card fills its part of the tile, and its words start where the tile's own do.
        canvas.paste(token('--panel'), (0, 0, *size))
        canvas.paste(card(captures, 'near-time', 399), (px(8.5), px(0.5)))

    def away(canvas):
        picture = stage(captures, PICTURE, 'still-couch', 0.5)
        on(picture, handheld(picture, (106, 26, 204, 127.5)), shot(captures, 'console/game/still-friends/0000.png'))
        # Its last three lines: reachable, the router, the devices.
        status = card(captures, 'near-internet', 376, (99, 198))
        put(picture, status, (20, PICTURE[1] - 18 - status.height / DENSE), 15, line='#ffffff30')
        canvas.paste(picture, (0, 0))

    def clips(canvas):
        picture = fill(shot(captures, 'console/game/still-clip/0000.png'), size, (0.5, 1))
        # Down to its buttons, so the car stays in sight.
        ready = card(captures, 'near-replay', 376, (0, 138))
        put(picture, ready, (20, PICTURE[1] - 20 - ready.height / DENSE), 16, line='#ffffff30')
        canvas.paste(picture, (0, 0))

    def games(canvas):
        # The covers stand on the page itself, not on a card, with room between the last names and the tile's own words.
        canvas.paste(shot(captures, 'console/stills/near-games.png', 350), (px(33), px(13)))

    for name, title, line, draw in (
            ('latency', 'Every millisecond counts', 'See where a frame spends its time, live.', latency),
            ('away', 'Play away from home', 'No VPN app to install, no ports to forward.', away),
            ('clips', 'Keep the best moments', 'The last two minutes, ready to save.', clips),
            ('games', 'Your games are already there', 'From Steam, Epic, GOG, Xbox and more.', games)):
        canvas = tile(title, line)
        draw(canvas)
        save(canvas, HOST_OUT / f'why-{name}.webp')
    warp(captures)
    turning(captures)


def warp(captures):
    """Frame Warp on the game: on the left the picture as it arrives, on the right the same one turned with the hand since."""
    ground = tile('The picture follows your hand', 'Turn, and Frame Warp shows it right away.')
    frames = sorted((captures / 'console/game/warp').glob('*.png'))
    size, fps = tuple(px(value) for value in PICTURE), 30

    def made():
        for at, file in enumerate(frames):
            now = Image.open(file).convert('RGB')
            canvas = ground.copy()
            # Drawn larger than it is shown: a turned picture fills its edges, and they are not what this is about.
            left, top = ((now.width - size[0]) // 2, (now.height - size[1]) // 2)
            canvas.paste(now.crop((left, top, left + size[0], top + size[1])), (0, 0))
            label(canvas, (14, 14), 'As it arrives')
            label(canvas, (PICTURE[0] - 14, 14), 'With Frame Warp', anchor='right')
            label(canvas, (14, PICTURE[1] - 36), 'Slow motion', size=11)
            stick(canvas, (PICTURE[0] / 2, PICTURE[1] - 36), math.sin(2 * math.pi * at / len(frames)))
            yield canvas

    film(made(), HOST_OUT / 'why-warp.webp', fps, 30, still=0.4, least=0)


def stick(canvas, at, way):
    """A controller's stick and how far it is pushed to the left or the right."""
    big = Image.new('RGBA', (px(60) * 4, px(60) * 4), (0, 0, 0, 0))
    draw, middle = ImageDraw.Draw(big), px(30) * 4
    draw.ellipse([middle - px(23) * 4, middle - px(23) * 4, middle + px(23) * 4, middle + px(23) * 4], fill='#0b0a0ea8', outline='#ffffff66', width=px(1.2) * 4)
    knob = middle + round(px(11) * 4 * way)
    draw.ellipse([knob - px(12) * 4, middle - px(12) * 4, knob + px(12) * 4, middle + px(12) * 4], fill='#f6f5f8')
    small = big.resize((px(60), px(60)), Image.LANCZOS)
    canvas.paste(small, (px(at[0] - 30), px(at[1] - 30)), small)


def turning(captures):
    """A phone that turns, and the display that follows its shape: 20:9, then 9:20."""
    ground = tile('Fits your screen exactly', 'Your shape, your refresh rate, up to 500 fps.')
    size, fps = tuple(px(value) for value in PICTURE), 30
    back = stage(captures, PICTURE, 'still-couch', 0.55)
    wide, tall = (sorted((captures / f'console/game/{name}').glob('*.png')) for name in ('wide', 'tall'))
    hold, turn = 1.15, 0.55
    long = 2 * (hold + turn)
    count = round(long * fps)

    def phone(at, angle, blend):
        """The phone at that angle (0 lies, 90 stands), its picture from lying to standing."""
        # As large as its picture has room for while it turns.
        side = min(318, 236 / (math.sin(math.radians(angle)) + 0.45 * math.cos(math.radians(angle))))
        box = (px(side), px(side * 0.45))
        lying = fill(Image.open(wide[at]).convert('RGB'), box)
        if blend > 0:
            standing = fill(Image.open(tall[at]).convert('RGB'), (box[1], box[0])).rotate(-90, expand=True)
            lying = Image.blend(lying, standing, blend)
        bezel, radius = px(5), px(side * 0.062)
        body = Image.new('RGBA', (box[0] + 2 * bezel, box[1] + 2 * bezel), (0, 0, 0, 0))
        body.paste('#050507', (0, 0), rounded(body.size, radius + bezel))
        body.paste(lying, (bezel, bezel), rounded(box, radius))
        body.alpha_composite(edge(body.size, radius + bezel, 2, '#ffffff50'))
        return body.rotate(angle, expand=True, resample=Image.BICUBIC)

    def made():
        for at in range(count):
            time = at / fps
            if time < hold:
                angle = 0
            elif time < hold + turn:
                angle = 90 * eased((time - hold) / turn)
            elif time < 2 * hold + turn:
                angle = 90
            else:
                angle = 90 * (1 - eased((time - 2 * hold - turn) / turn))
            canvas = ground.copy()
            picture = back.copy()
            # The display changes its shape once the phone has turned.
            shape = eased((time - hold - turn * 0.72) / 0.2) if time < 2 * hold + turn else 1 - eased((time - 2 * hold - turn * 1.72) / 0.2)
            body = phone(at, angle, shape)
            where = ((size[0] - body.width) // 2, (size[1] - body.height) // 2)
            shade = Image.new('L', size, 0)
            shade.paste(body.getchannel('A'), (where[0], where[1] + px(8)))
            picture.paste('#000000', (0, 0), shade.filter(ImageFilter.GaussianBlur(px(12))).point(lambda value: value * 6 // 10))
            picture.paste(body, where, body)
            canvas.paste(picture, (0, 0))
            yield canvas

    film(made(), HOST_OUT / 'why-display.webp', fps, 38, still=0.3, least=0)


# --- The first picture ---

# Where "Continue here" is on Nightjar's page, in parts of it.
BUTTONS = {'tv': (0.05, 0.393, 0.239, 0.488), 'phone': (0.031, 0.578, 0.262, 0.72)}


def lit(page, box, by):
    """Nightjar's page with its button under a finger."""
    if by <= 0:
        return page
    left, top, right, bottom = (round(side * page.size[i % 2]) for i, side in enumerate(box))
    page, size = page.copy(), (right - left, bottom - top)
    light = Image.blend(page.crop((left, top, right, bottom)), Image.new('RGB', size, '#ffffff'), 0.34 * by)
    page.paste(light, (left, top), rounded(size, size[1] // 4))
    return page


def hero(captures):
    """The game goes where you go: it plays on the TV, moves to the phone in your hand, and back to the TV.

    Each screen shows Nightjar's own page while the other one plays, and the console's card says where the game is.
    """
    def play(size, tv, foot, phone, radius, card, height, target, dense):
        ground = stage(captures, size, 'still-couch', 0.5)
        tv_place = device(ground, tv, 3, 5, foot=foot)
        # What stands in front of the TV, on a layer of its own.
        front = Image.new('RGBA', ground.size, (0, 0, 0, 0))
        places = {'tv': tv_place, 'phone': device(front, phone, radius, 5)}
        cards = {}
        for name, still in (('phone', 'near-live'), ('tv', 'near-live-tv')):
            picture = shot(captures, f'console/stills/{still}.png', card[2])
            cards[name] = picture.crop((0, 0, picture.width, px(height))) if height else picture
        put(front, cards['tv'], card[:2], 15, line='#ffffff30')
        pages = {name: fill(shot(captures, f'app/{name}-move-night.png'), places[name][1]) for name in places}
        games = {name: sorted((captures / f'console/game/{name}').glob('*.png')) for name in places}
        fps, turn, cross, press = 30, 2.6, 0.3, 0.18

        def at(time):
            # 0 while the TV plays, 1 while the phone does.
            there = eased((time - turn + cross) / cross) if time < turn + cross else 1 - eased((time - 2 * turn + cross) / cross)
            canvas = ground.copy()
            for name, share, when in (('tv', 1 - there, 2 * turn - cross), ('phone', there, turn - cross)):
                picture = lit(pages[name], BUTTONS[name], 1 - abs(time - when + 0.05) / press)
                if share > 0:
                    # The film ends right before the picture it begins with.
                    drive = Image.open(games[name][(round(time * fps) + 12) % round(2 * turn * fps)]).convert('RGB')
                    picture = Image.blend(picture, fill(drive, places[name][1]), share)
                if name == 'phone':
                    canvas.paste(front, (0, 0), front)
                on(canvas, places[name], picture)
            put(canvas, Image.blend(cards['tv'], cards['phone'], there), card[:2], 15, line='#ffffff30', shade=False)
            return canvas

        film((at(step / fps) for step in range(round(2 * turn * fps))), HOST_OUT / f'{target}.webp', fps, 34, dense, still=1, least=0)

    play((WIDE, 470), (115, 22, 608, 342), 150, (26, 302, 310, 139.5), 20, (556, 178, 256), None, 'hero', 1.4)
    play((NARROW, 428), (8, 10, 278, 156.4), None, (18, 134, 196, 88.2), 13, (18, 232, 258), 181, 'hero-phone', 1.5)


# --- The start, step by step ---


def steps(captures):
    def step(target, number, title, text, draw):
        canvas = tile(title, text, number)
        picture = stage(captures, PICTURE, 'still-couch', 0.5)
        draw(picture)
        canvas.paste(picture, (0, 0))
        save(canvas, HOST_OUT / f'step-{target}.webp')

    def installed(picture):
        window = shot(captures, 'setup/setup-finish-dark.png', 376)
        put(picture, window, (20, (PICTURE[1] - window.height / DENSE) / 2), 8)

    def library(picture):
        on(picture, device(picture, (35, 18, 346, 216.25), 5, 6, base=14), shot(captures, 'desktop/home-idle-night.png'))

    def pin(picture):
        asked = card(captures, 'near-pin', 376)
        put(picture, asked, (20, (PICTURE[1] - asked.height / DENSE) / 2), 16, line='#ffffff30')

    step('install', 1, 'Install', 'One installer on your PC. Free, no account.', installed)
    step('play', 3, 'Play', 'Pick a game on any of your screens.', library)
    step('moonlight', None, 'Already on Moonlight?', 'It works too: type the PIN it shows you.', pin)
    scan(captures)


def scan(captures):
    """Nightjar's own scanner on the phone in front of the console's code, and what both show once it is read."""
    ground = tile('Scan the code', 'Open Nightjar and point it at your screen.', 2)
    ground.paste(stage(captures, PICTURE, 'still-couch', 0.5), (0, 0))
    code = shot(captures, 'console/stills/near-code.png')
    cards = []
    # The code without its link, and the device without the buttons the phone would hide.
    for name, height in (('near-code', 352), ('near-paired', 138)):
        part, picture = card(captures, name, 294, (0, height)), ground.copy()
        put(picture, part, (16, (PICTURE[1] - part.height / DENSE) / 2), 14, line='#ffffff30')
        cards.append(picture)
    screen = (292, 12, 112, 242.7)
    phone = Image.new('RGBA', ground.size, (0, 0, 0, 0))
    place = device(phone, screen, 14, 4)
    small = (360, 780)  # The app's page, a quarter of what it was drawn at.
    pages = {name: shot(captures, f'app/{name}.png').resize(small, Image.LANCZOS) for name in ('scan-black', 'scan-white', 'scan-lit-black', 'scan-lit-white')}
    home = shot(captures, 'app/phone-idle-night.png').resize(small, Image.LANCZOS)
    # The white field with the code, in the middle of the scanner's corners.
    field = code.convert('L').point(lambda level: 255 if level > 240 else 0).getbbox()
    middle, aim = ((field[0] + field[2]) / 2, (field[1] + field[3]) / 2), (180, 385.6)

    def seen(time, lit):
        """The scanner's page: what its camera sees shines through where black and white differ."""
        calm = 1 - eased(time / 1.1)
        scale = 232 / (field[2] - field[0]) * (1 - 0.16 * calm)
        turn = math.radians(2.4 - 7 * calm)
        across, down = aim[0] + 30 * calm * math.cos(time * 4), aim[1] + 46 * calm * math.sin(time * 3 + 1)
        cos, sin = math.cos(turn) / scale, math.sin(turn) / scale
        camera = code.transform(small, Image.AFFINE, (cos, sin, middle[0] - cos * across - sin * down, -sin, cos, middle[1] + sin * across - cos * down),
                                Image.BICUBIC, fillcolor=token('--panel'))
        black, white = (pages[f'scan-{"lit-" if lit else ""}{shade}'] for shade in ('black', 'white'))
        return ImageChops.add(black, ImageChops.multiply(camera, ImageChops.subtract(white, black)))

    fps, read, done, whole, cross = 30, 1.2, 1.6, 4.2, 0.3

    def made():
        for at in range(round(whole * fps)):
            time = at / fps
            paired = eased((time - done) / cross) if time < whole - cross else 1 - eased((time - whole + cross) / cross)
            canvas = Image.blend(cards[0], cards[1], paired)
            canvas.paste(phone, (0, 0), phone)
            page = seen(time if time < whole - cross else 0, read <= time < whole - cross)
            on(canvas, place, Image.blend(page, home, paired))
            yield canvas

    film(made(), HOST_OUT / 'step-scan.webp', fps, 46, still=1.4)


# --- What people ask for: one wide picture each, and one made for a phone ---


def browser(canvas, box, picture, address):
    """A browser's window, without the looks of any one browser."""
    left, top, width, height = box
    bar = 30
    window = Image.new('RGB', (px(width), px(height + bar)), '#1b1a20')
    draw = ImageDraw.Draw(window)
    for at in range(3):
        draw.ellipse([px(12 + at * 14), px(11), px(20 + at * 14), px(19)], fill='#4b4a54')
    draw.rounded_rectangle([px(66), px(6), px(width - 14), px(24)], radius=px(9), fill='#2c2b33')
    words(window, (78, 15.5), address, 10.5, 400, '#cac7cf', 'lm')
    window.paste(fill(picture, (px(width), px(height))), (0, px(bar)))
    put(canvas, window, (left, top), 11, line='#ffffff38')


def handheld(canvas, box):
    """A handheld's body around its screen: a stick, buttons and a pad on each side."""
    left, top, width, height = box
    grip = height * 0.3
    body = (px(width + 2 * grip), px(height + 22))
    at = (px(left - grip), px(top - 11))
    shadow(canvas, at, body, px(height * 0.17))
    canvas.paste(Image.new('RGB', body, '#17161b'), at, rounded(body, px(height * 0.17)))
    lay(canvas, edge(body, px(height * 0.17), 2, '#ffffff30'), at)
    draw = ImageDraw.Draw(canvas)
    for side in (left - grip / 2 - 1, left + width + grip / 2 + 1):
        ring, pad = height * 0.082, height * 0.085
        draw.ellipse([px(side - ring), px(top + height * 0.2 - ring), px(side + ring), px(top + height * 0.2 + ring)], fill='#2a2930', outline='#45434d', width=px(1))
        draw.rounded_rectangle([px(side - pad), px(top + height * 0.5 - pad), px(side + pad), px(top + height * 0.5 + pad)], radius=px(3), fill='#222127')
    return device(canvas, box, 3, 2)


def wide(captures, name, sizes, draw, still='still-couch', dark=0.5):
    """The same picture for a desktop and for a phone, which gets `-phone` in its name."""
    for suffix, size in zip(('', '-phone'), sizes):
        canvas = stage(captures, size, still, dark)
        draw(canvas, bool(suffix))
        save(canvas, HOST_OUT / f'{name}{suffix}.webp')


def screens(captures):
    """Nightjar on the screens it runs on, each in its own layout."""
    def draw(canvas, phone):
        def show(place, name):
            on(canvas, place, shot(captures, name), (0.5, 0))

        show(device(canvas, (8, 10, 278, 156.4) if phone else (196, 16, 446, 250.9), 3, 5, foot=None if phone else 120), 'app/tv-home-night.png')
        show(device(canvas, (14, 196, 186, 116.25) if phone else (36, 190, 312, 195), 4, 5, base=6 if phone else 12), 'desktop/home-idle-night.png')
        if not phone:
            show(device(canvas, (560, 132, 162, 179.7), 9, 4), 'app/fold-home-night.png')
        show(device(canvas, (208, 142, 74, 160.3) if phone else (710, 184, 102, 221), 10 if phone else 13, 4), 'app/phone-idle-night.png')
        if not phone:
            show(handheld(canvas, (408, 274, 212, 132.5)), 'desktop/deck-home-night.png')

    wide(captures, 'screens', ((WIDE, 430), (NARROW, 336)), draw)


def friends(captures):
    """A friend's browser with the game in it, and the link that brought them there."""
    def draw(canvas, phone):
        browser(canvas, (8, 10, 278, 173.75) if phone else (24, 24, 648, 405), shot(captures, 'console/browser/guest.png'), 'gaming-pc.example.net')
        link = card(captures, 'near-invite', 262 if phone else 300)
        put(canvas, link, (16, 198) if phone else (WIDE - 24 - 300, 484 - 24 - link.height / DENSE), 21, line='#ffffff38')

    wide(captures, 'friends', ((WIDE, 484), (NARROW, 422)), draw)


def couch_menu(captures):
    """The menu out of the host's own picture of it. It has the panel's colour, and a hairline of two pixels."""
    screen = shot(captures, 'couch/3840x2160-en-full.png')
    other = ImageChops.difference(screen, Image.new('RGB', screen.size, token('--panel'))).convert('L')
    left, top, right, bottom = other.point(lambda level: 0 if level else 255).getbbox()
    menu = screen.crop((left - 2, top - 2, right + 2, bottom + 2)).convert('RGBA')
    menu.putalpha(rounded(menu.size, 40))
    return menu


def couch(captures):
    """The couch menu over the running game, as the host draws it for a TV."""
    menu = couch_menu(captures)
    for suffix, size, room in (('', (WIDE, 524), 16), ('-phone', (NARROW, 368), 10)):
        box = tuple(px(value) for value in size)
        canvas = fill(shot(captures, 'console/game/still-couch/0000.png'), box, (0.5, 0.6))
        part = resized(menu, round(menu.width * (box[1] - 2 * px(room)) / menu.height))
        at = ((box[0] - part.width) // 2, px(room))
        canvas.paste(part, at, part)
        save(canvas, HOST_OUT / f'couch{suffix}.webp')


def work(captures):
    """The game on the PC's own screen, and the same PC's second desktop in a browser on a laptop."""
    def draw(canvas, phone):
        on(canvas, device(canvas, (8, 10, 278, 156.4) if phone else (28, 20, 520, 292.5), 3, 5, foot=None if phone else 130), shot(captures, 'console/game/still-desk/0000.png'))
        on(canvas, device(canvas, (20, 146, 254, 142.9) if phone else (330, 150, 466, 262), 4, 6, base=8 if phone else 16), shot(captures, 'console/browser/work.png'))

    wide(captures, 'work', ((WIDE, 444), (NARROW, 316)), draw)


def mac(captures):
    """The console on a Mac, and the TV its game plays on."""
    def draw(canvas, phone):
        on(canvas, device(canvas, (8, 10, 278, 156.4) if phone else (428, 20, 382, 214.9), 3, 5, foot=None if phone else 110), shot(captures, 'console/game/still-desk/0000.png'))
        on(canvas, device(canvas, (20, 146, 254, 158.75) if phone else (38, 70, 520, 325), 5, 6, base=8 if phone else 18), shot(captures, 'console/stills/mac-home.png'), (0.5, 0))

    wide(captures, 'mac', ((WIDE, 430), (NARROW, 332)), draw)


def deck(captures):
    """The optional Decky Loader panel where a Steam Deck shows it: over the game, at the right edge."""
    panel = shot(captures, 'console/decky/panel.png')
    # Down to the gap above its last part: the rest is a scroll away.
    panel = panel.crop((0, 0, panel.width, round(panel.width * 627 / 400)))
    for suffix, size, width in (('', (WIDE, 524), 334), ('-phone', (NARROW, 360), 230)):
        box = tuple(px(value) for value in size)
        part = panel.resize((round(panel.width * box[1] / panel.height), box[1]), Image.LANCZOS)
        left = box[0] - part.width
        canvas = Image.new('RGB', box)
        canvas.paste(fill(shot(captures, 'console/game/still-deck/0000.png'), box, (0.5, 0.5)), (0, 0))
        shadow(canvas, (left, 0), part.size, 0, drop=0, blur=14, strength=0.8)
        canvas.paste(part, (left, 0))
        save(canvas, HOST_OUT / f'deck{suffix}.webp')


# --- The console in motion ---


def recorded(captures, name, fps, crop=None):
    """The pictures of a recorded film, `fps` a second, or the part of them between `crop` (CSS pixels from the top)."""
    folder = captures / f'console/films/{name}'
    lines = (folder / 'frames.txt').read_text(encoding='utf-8').splitlines()
    shots, time = [], 0
    for file, seconds in zip(lines[:-1:2], lines[1::2]):
        shots.append((time, folder / file.split("'")[1]))
        time += float(seconds.split()[1])
    at, last, picture = 0, None, None
    for step in range(round(time * fps)):
        while at + 1 < len(shots) and shots[at + 1][0] <= step / fps + 1e-6:
            at += 1
        if shots[at][1] != last:
            last, picture = shots[at][1], Image.open(shots[at][1]).convert('RGB')
            if crop:
                scale = picture.width / crop[0]
                picture = picture.crop((0, round(crop[1] * scale), picture.width, round(crop[2] * scale)))
        yield picture


def played(captures, name, target, width, fps, quality, dense, still, crop=None):
    """A recorded film in the README's width, and the picture it stands on for whoever asks for less motion."""
    sized = (resized(picture, px(width)) for picture in recorded(captures, name, fps, crop))
    film(sized, HOST_OUT / f'{target}.webp', fps, quality, dense, still=still)


def agent(captures):
    played(captures, 'agent', 'assistant', WIDE, 20, 60, 1.5, 4.2, (760, 64, 450))
    played(captures, 'agent-phone', 'assistant-phone', NARROW, 20, 60, 2, 2.4, (390, 64, 576))


def console(captures):
    played(captures, 'tour', 'console', WIDE, 15, 42, 1.4, 0)
    played(captures, 'tour-phone', 'console-phone', NARROW, 15, 42, 1.7, 0)


# --- The guides' pictures: one part of a page, with a line around it ---


def guides(captures):
    for name, target, width in (('source-rate', 'console-source-rate.webp', 1190), ('coop-ready', 'coop-ready.png', 1440), ('coop-home', 'coop-home.png', 1440)):
        picture = resized(shot(captures, f'console/stills/guide-{name}.png'), width)
        ImageDraw.Draw(picture).rectangle((0, 0, picture.width - 1, picture.height - 1), outline=token('--line'), width=1)
        file = GUIDE_OUT / target
        file.parent.mkdir(parents=True, exist_ok=True)
        picture.save(file, **({'quality': 92, 'method': 6} if file.suffix == '.webp' else {'optimize': True}))
        print(f'{file.relative_to(OUT)}  {picture.width}x{picture.height}  {file.stat().st_size // 1024} KB', flush=True)


PARTS = {'hero': hero, 'why': why, 'steps': steps, 'screens': screens, 'friends': friends, 'couch': couch, 'work': work, 'agent': agent,
         'mac': mac, 'deck': deck, 'console': console, 'guides': guides}


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    captures = Path(sys.argv[1])
    for part in sys.argv[2:] or PARTS:
        PARTS[part](captures)


if __name__ == '__main__':
    main()
