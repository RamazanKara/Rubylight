#!/usr/bin/env python3
"""Draws the buttons at the top of the README, as SVG.

    python docs/media/build_readme_buttons.py

GitHub shows an SVG as a picture, without web fonts, so every word is drawn with the outlines of the console's own
typeface. The icons are the console's too.

Outputs: docs/media/readme/, below README_OUT when it is set. Needs fontTools, and Pillow with Raqm for the kerning.
"""
import re
from functools import lru_cache
from html import escape

from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont
from PIL import ImageFont

from build_readme_media import HOST_OUT, OUT, REPO


@lru_cache(None)
def face():
    path = REPO / 'client/site/assets/Figtree-700.ttf'
    font = TTFont(path)
    return font.getGlyphSet(), font.getBestCmap(), ImageFont.truetype(str(path), 1000)


@lru_cache(None)
def outline(letter):
    glyphs, names, _ = face()
    pen = SVGPathPen(glyphs, ntos=lambda value: str(round(value)))
    glyphs[names[ord(letter)]].draw(TransformPen(pen, (1, 0, 0, -1, 0, 0)))
    return pen.getCommands()


@lru_cache(None)
def icon_path(name):
    source = (REPO / 'rust/web/src/components/Icon.svelte').read_text(encoding='utf-8')
    return re.search(rf"^\s+'?{name}'?: '([^']+)'", source, re.MULTILINE).group(1)


def button(name, words, icon, fill, line):
    """One look for both themes: it has to stand out on white and on near black."""
    size, height, ruler = 18, 48, face()[2]
    width = round(ruler.getlength(words) * size / 1000) + 74
    # Every letter is drawn once and then used again.
    letters = ''.join(f'<path id="b{ord(letter):x}" d="{outline(letter)}"/>' for letter in dict.fromkeys(words.replace(' ', '')))
    uses = ''.join(f'<use href="#b{ord(letter):x}" x="{round(ruler.getlength(words[:i + 1]) - ruler.getlength(letter))}"/>'
                   for i, letter in enumerate(words) if letter != ' ')
    target = HOST_OUT / f'button-{name}.svg'
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}" role="img" aria-labelledby="t d">\n'
        f'<title id="t">{escape(words)}</title>\n<desc id="d">{escape(words)}</desc>\n<defs>{letters}</defs>\n'
        f'<rect x="1" y="1" width="{width - 2}" height="{height - 2}" rx="12" fill="{fill}" stroke="{line}" stroke-width="2"/>\n'
        f'<path transform="translate(21 13) scale({22 / 24:g})" d="{icon_path(icon)}" fill="none" stroke="#ffffff" stroke-width="2" '
        'stroke-linecap="round" stroke-linejoin="round"/>\n'
        f'<g transform="translate(52 30.4) scale({size / 1000:g})" fill="#ffffff">{uses}</g>\n</svg>\n', encoding='utf-8', newline='\n')
    print(f'{target.relative_to(OUT)}  {width}x{height}  {target.stat().st_size / 1024:.0f} KB')


if __name__ == '__main__':
    button('windows', 'Download for Windows', 'download', '#bf163d', '#d93a5f')
    button('mac', 'Install on Mac', 'download', '#34313d', '#5a5665')
    button('linux', 'Install on Linux', 'download', '#34313d', '#5a5665')
    button('nightjar', 'Get the Nightjar app', 'devices', '#34313d', '#5a5665')
