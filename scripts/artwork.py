#!/usr/bin/env python3
"""Draws the logo, the README banner and the social preview card into assets/.

    python3 scripts/artwork.py        (after scripts/screenshots.py)

The logo and wordmark are dot matrices, like the braille graphs in the app, so
they need no font. Needs Pillow; the banner's tagline uses a monospace font.
"""

import math
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter, ImageFont

from screenshots import ASSETS, font

BG = (15, 17, 26)
TEXT = (238, 241, 255)
DIM = (139, 147, 180)
BLUE, CYAN, GREEN = (122, 162, 247), (125, 207, 255), (158, 206, 106)
YELLOW, RED, PURPLE = (224, 175, 104), (247, 118, 142), (187, 154, 247)

# Colour by height, the way load is coloured in the app.
HEAT = [BLUE, BLUE, CYAN, GREEN, YELLOW, RED]
MARK = [2, 3, 2, 4, 5, 6]  # column heights of the logo's little graph

# Rows 0-1 are the ascender, 2-6 the x-height, 7-8 the descender.
GLYPHS = {
    "e": (2, [".###.", "#...#", "#####", "#....", ".####"]),
    "m": (2, ["####.", "#.#.#", "#.#.#", "#.#.#", "#.#.#"]),
    "t": (0, [".#...", ".#...", "####.", ".#...", ".#...", ".#...", "..###"]),
    "o": (2, [".###.", "#...#", "#...#", "#...#", ".###."]),
    "p": (2, ["####.", "#...#", "#...#", "#...#", "####.", "#....", "#...."]),
}


def mark_dots():
    """(column, row from the top, colour) of the logo."""
    return [(c, 5 - level, HEAT[level]) for c, height in enumerate(MARK) for level in range(height)]


def word_dots(word="emtop"):
    dots, x = [], 0
    for letter in word:
        top, rows = GLYPHS[letter]
        for r, row in enumerate(rows):
            for c, pixel in enumerate(row):
                if pixel == "#":
                    dots.append((x + c, top + r, TEXT if letter in "em" else CYAN))
        x += 6
    return dots, x - 1


def draw_dots(d, dots, x, y, pitch, radius):
    for column, row, color in dots:
        cx, cy = x + column * pitch, y + row * pitch
        d.ellipse([cx - radius, cy - radius, cx + radius, cy + radius], fill=color)


def logo_svg():
    pitch, radius, pad = 30, 12, 40
    size = 5 * pitch + 2 * pad
    circles = "\n".join(
        f'  <circle cx="{pad + c * pitch}" cy="{pad + r * pitch}" r="{radius}" fill="#%02x%02x%02x"/>' % color
        for c, r, color in mark_dots()
    )
    (ASSETS / "logo.svg").write_text(
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}" width="{size}" height="{size}">\n'
        f'  <rect width="{size}" height="{size}" rx="44" fill="#%02x%02x%02x"/>\n' % BG
        + circles
        + "\n</svg>\n"
    )


def backdrop(width, height, scale):
    """Dark ground with a faint dot grid and a soft glow."""
    image = Image.new("RGB", (width, height), BG)
    glow = Image.new("RGB", (width, height), BG)
    g = ImageDraw.Draw(glow)
    g.ellipse([-width * 0.15, -height * 0.7, width * 0.55, height * 0.75], fill=(30, 40, 78))
    g.ellipse([width * 0.62, height * 0.2, width * 1.2, height * 1.6], fill=(44, 30, 70))
    image = Image.blend(image, glow.filter(ImageFilter.GaussianBlur(height * 0.22)), 0.85)
    d = ImageDraw.Draw(image)
    step = 24 * scale
    for x in range(step // 2, width, step):
        for y in range(step // 2, height, step):
            d.ellipse([x, y, x + 2 * scale - 1, y + 2 * scale - 1], fill=(47, 53, 77))
    return image


def waveform(d, width, bottom, tallest, pitch, radius):
    """A braille-like area graph running along the foot of an image."""
    columns = width // pitch + 1
    for i in range(columns):
        t = i / columns
        level = (0.34 + 0.2 * math.sin(t * 13.0) + 0.13 * math.sin(t * 37.0 + 1.3)
                 + 0.33 * math.exp(-((t - 0.78) / 0.07) ** 2) + 0.22 * math.exp(-((t - 0.31) / 0.05) ** 2))
        dots = max(1, round(min(level, 1.0) * tallest))
        for k in range(dots):
            color = HEAT[min(int(k / tallest * len(HEAT)), len(HEAT) - 1)]
            fade = 0.35 + 0.65 * (k + 1) / dots
            shade = tuple(int(BG[n] + (color[n] - BG[n]) * fade) for n in range(3))
            cx, cy = i * pitch + pitch // 2, bottom - k * pitch
            d.ellipse([cx - radius, cy - radius, cx + radius, cy + radius], fill=shade)


def lockup(d, x, y, pitch):
    """Logo mark followed by the wordmark; returns the total width."""
    radius = pitch * 0.4
    draw_dots(d, mark_dots(), x, y + pitch * 1.5, pitch, radius)
    word, columns = word_dots()
    draw_dots(d, word, x + pitch * 8.5, y, pitch, radius)
    return pitch * (8.5 + columns - 1)


def chips(d, center, y, labels, face, scale):
    pad, gap = 16 * scale, 14 * scale
    widths = [d.textlength(text, font=face) + 2 * pad for text, _ in labels]
    x = center - (sum(widths) + gap * (len(labels) - 1)) / 2
    for (text, color), w in zip(labels, widths):
        d.rounded_rectangle([x, y, x + w, y + 34 * scale], 17 * scale,
                            fill=(27, 31, 46), outline=color, width=scale)
        d.text((x + w / 2, y + 17 * scale), text, font=face, fill=color, anchor="mm")
        x += w + gap


TAGLINE = "htop, nvtop, disks, network and sensors in one terminal"
CHIPS = [("Rust", RED), ("Linux", YELLOW), ("NVIDIA", GREEN), ("Mouse friendly", CYAN), ("HTTP API", PURPLE)]


def banner():
    s = 2
    width, height = 1280 * s, 400 * s
    image = backdrop(width, height, s)
    d = ImageDraw.Draw(image)
    waveform(d, width, height - 6 * s, 10, 11 * s, 3 * s)
    pitch = 17 * s
    total = pitch * (8.5 + word_dots()[1] - 1)
    lockup(d, (width - total) / 2, 52 * s, pitch)
    d.text((width / 2, 223 * s), TAGLINE, font=ImageFont.truetype(font("Regular"), 24 * s),
           fill=DIM, anchor="mm")
    chips(d, width / 2, 250 * s, CHIPS, ImageFont.truetype(font("Bold"), 15 * s), s)
    image.save(ASSETS / "banner.png", optimize=True)


def social():
    """1280x640, the size GitHub asks for under Settings > Social preview."""
    width, height = 1280, 640
    image = backdrop(width, height, 1).convert("RGBA")
    d = ImageDraw.Draw(image)
    pitch = 15
    total = pitch * (8.5 + word_dots()[1] - 1)
    lockup(d, (width - total) / 2, 46, pitch)
    d.text((width / 2, 192), TAGLINE, font=ImageFont.truetype(font("Regular"), 26), fill=DIM, anchor="mm")
    shot = Image.open(ASSETS / "overview.png").convert("RGBA")
    shot = shot.resize((940, round(940 * shot.height / shot.width)), Image.LANCZOS)
    image.alpha_composite(shot, ((width - shot.width) // 2, 212))
    image.convert("RGB").save(ASSETS / "social-preview.png", optimize=True)


if __name__ == "__main__":
    logo_svg()
    banner()
    social()
    print("wrote logo.svg, banner.png, social-preview.png")
