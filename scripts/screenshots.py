#!/usr/bin/env python3
"""Regenerates the screenshots and the demo GIF in assets/ from invented data.

    cargo build --release --features demo --target-dir target/demo
    python3 scripts/screenshots.py

Needs tmux, Pillow and a JetBrains Mono (or any monospace) TrueType font.
The demo build never shows anything from the machine it runs on.
"""

import os
import re
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter, ImageFont

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"
BINARY = ROOT / "target/demo/release/emtop"
SOCKET = f"emtop-shots-{os.getpid()}"
BACKGROUND = (15, 17, 26)


def font(style):
    family = os.environ.get("EMTOP_FONT", "JetBrainsMono Nerd Font Mono")
    path = subprocess.run(
        ["fc-match", "-f", "%{file}", f"{family}:style={style}"],
        capture_output=True, text=True, check=True,
    ).stdout
    return path


# --- terminal -------------------------------------------------------------

def tmux(*args):
    return subprocess.run(["tmux", "-L", SOCKET, *args], capture_output=True, text=True).stdout


class Terminal:
    def __init__(self, columns, rows, config, *flags):
        tmux("kill-server")
        time.sleep(0.3)
        command = " ".join([f"XDG_CONFIG_HOME={config}", "exec", str(BINARY), *flags])
        tmux("-f", "/dev/null", "new-session", "-d", "-x", str(columns), "-y", str(rows), "-s", "s", command)
        time.sleep(1.5)

    def capture(self):
        return tmux("capture-pane", "-e", "-N", "-p", "-t", "s")

    def text(self):
        return tmux("capture-pane", "-p", "-t", "s")

    def find(self, needle):
        for row, line in enumerate(self.text().split("\n")):
            column = line.find(needle)
            if column >= 0:
                return column + min(2, len(needle) - 1), row
        raise SystemExit(f"'{needle}' is not on screen")

    def click(self, column, row, button=0):
        sequence = f"\x1b[<{button};{column + 1};{row + 1}M\x1b[<{button};{column + 1};{row + 1}m"
        tmux("send-keys", "-t", "s", "-l", sequence)

    def key(self, name):
        tmux("send-keys", "-t", "s", name)

    def close(self):
        tmux("kill-server")


# --- rendering ------------------------------------------------------------

def parse(ansi):
    """Turns captured output into rows of (character, foreground, background, bold)."""
    state = {"fg": (192, 202, 245), "bg": BACKGROUND, "bold": False}
    rows = []
    for line in ansi.rstrip("\n").split("\n"):
        cells = []
        for token in re.split(r"(\x1b\[[0-9;:]*m)", line):
            match = re.match(r"\x1b\[([0-9;:]*)m", token)
            if not match:
                cells += [(c, state["fg"], state["bg"], state["bold"]) for c in token]
                continue
            codes = [int(c or 0) for c in re.split("[;:]", match.group(1))]
            i = 0
            while i < len(codes):
                code = codes[i]
                if code == 0:
                    state = {"fg": (192, 202, 245), "bg": BACKGROUND, "bold": False}
                elif code == 1:
                    state["bold"] = True
                elif code == 22:
                    state["bold"] = False
                elif code in (38, 48) and codes[i + 1] == 2:
                    state["fg" if code == 38 else "bg"] = tuple(codes[i + 2:i + 5])
                    i += 4
                elif code == 39:
                    state["fg"] = (192, 202, 245)
                elif code == 49:
                    state["bg"] = BACKGROUND
                i += 1
        rows.append(cells)
    return rows


class Renderer:
    def __init__(self, size):
        self.regular = ImageFont.truetype(font("Regular"), size)
        self.bold = ImageFont.truetype(font("Bold"), size)
        self.w = round(size * 0.6)
        self.h = round(size * 1.27)
        self.line = max(1, size // 14)

    def cell(self, d, x, y, char, fg, bold):
        w, h, line = self.w, self.h, self.line
        mx, my = x + w // 2, y + h // 2
        code = ord(char)
        if 0x2800 < code <= 0x28FF:
            bits = code - 0x2800
            dot = w * 0.36
            for bit, (cx, cy) in enumerate(
                [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2), (0, 3), (1, 3)]
            ):
                if bits >> bit & 1:
                    px = x + w * (0.27 + 0.48 * cx)
                    py = y + h * (0.13 + 0.248 * cy)
                    d.ellipse([px - dot / 2, py - dot / 2, px + dot / 2, py + dot / 2], fill=fg)
        elif 0x2589 <= code <= 0x258F or char == "█":
            d.rectangle([x, y + line, x + w * (0x2590 - code) / 8 - 1, y + h - line - 1], fill=fg)
        elif 0x2581 <= code <= 0x2587:
            d.rectangle([x, y + h - h * (code - 0x2580) / 8, x + w - 1, y + h - 1], fill=fg)
        elif char == "─":
            d.rectangle([x, my, x + w - 1, my + line - 1], fill=fg)
        elif char in "│┃":
            thick = line * (2 if char == "┃" else 1)
            d.rectangle([mx, y, mx + thick - 1, y + h - 1], fill=fg)
        elif char == "┈":
            for i in range(3):
                d.rectangle([x + i * w / 3 + 1, my, x + i * w / 3 + 2, my + line - 1], fill=fg)
        elif char in "╭╮╰╯":
            r = w // 2 - 1
            right, down = char in "╭╰", char in "╭╮"
            box_x = mx if right else mx - 2 * r
            box_y = my if down else my - 2 * r
            start = {"╭": 180, "╮": 270, "╯": 0, "╰": 90}[char]
            d.arc([box_x, box_y, box_x + 2 * r + line - 1, box_y + 2 * r + line - 1],
                  start, start + 90, fill=fg, width=line)
            d.rectangle([mx, my + r if down else y, mx + line - 1, y + h - 1 if down else my - r], fill=fg)
            if right:
                d.rectangle([mx + r, my, x + w - 1, my + line - 1], fill=fg)
            else:
                d.rectangle([x, my, mx - r, my + line - 1], fill=fg)
        elif char in "└├":
            d.rectangle([mx, y, mx + line - 1, y + h - 1 if char == "├" else my], fill=fg)
            d.rectangle([mx, my, x + w - 1, my + line - 1], fill=fg)
        elif char != " ":
            d.text((x, y + line), char, font=self.bold if bold else self.regular, fill=fg)

    def screen(self, ansi, columns):
        rows = parse(ansi)
        image = Image.new("RGB", (columns * self.w, len(rows) * self.h), BACKGROUND)
        d = ImageDraw.Draw(image)
        for y, row in enumerate(rows):
            for x, (_, _, bg, _) in enumerate(row):
                if bg != BACKGROUND:
                    d.rectangle([x * self.w, y * self.h, (x + 1) * self.w - 1, (y + 1) * self.h - 1], fill=bg)
            for x, (char, fg, _, bold) in enumerate(row):
                self.cell(d, x * self.w, y * self.h, char, fg, bold)
        return image


def window(screen, scale, title, shadow=True):
    """Puts a terminal picture into a window with a title bar."""
    pad, bar, radius = 12 * scale, 34 * scale, 12 * scale
    margin = 28 * scale if shadow else 0
    w, h = screen.width + 2 * pad, screen.height + bar + pad
    frame = Image.new("RGBA", (w, h), BACKGROUND + (255,))
    d = ImageDraw.Draw(frame)
    d.rectangle([0, 0, w, bar - 1], fill=(27, 31, 46, 255))
    for i, color in enumerate([(247, 118, 142), (224, 175, 104), (158, 206, 106)]):
        cx, cy, r = pad + 8 * scale + i * 20 * scale, bar // 2, 6 * scale
        d.ellipse([cx - r, cy - r, cx + r, cy + r], fill=color)
    face = ImageFont.truetype(font("Regular"), 13 * scale)
    d.text((w / 2, bar / 2), title, font=face, fill=(107, 115, 148), anchor="mm")
    frame.paste(screen, (pad, bar))
    mask = Image.new("L", (w, h), 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, w - 1, h - 1], radius, fill=255)
    d.rounded_rectangle([0, 0, w - 1, h - 1], radius, outline=(47, 53, 77), width=scale)
    canvas = Image.new("RGBA", (w + 2 * margin, h + 2 * margin), (0, 0, 0, 0))
    if shadow:
        dark = Image.new("RGBA", (w, h), (0, 0, 0, 150))
        canvas.paste(dark, (margin, margin + 8 * scale), mask)
        canvas = canvas.filter(ImageFilter.GaussianBlur(12 * scale))
    canvas.paste(frame, (margin, margin), mask)
    return canvas


# --- the shots ------------------------------------------------------------

def still(renderer, terminal, columns, name, title):
    image = window(renderer.screen(terminal.capture(), columns), 2, title)
    image.save(ASSETS / name, optimize=True)
    print("wrote", name, image.size)


def stills(config):
    renderer = Renderer(30)

    terminal = Terminal(132, 52, config, "--interval", "250")
    time.sleep(3)
    still(renderer, terminal, 132, "overview.png", "emtop — devbox")
    terminal.close()

    terminal = Terminal(108, 42, config, "--interval", "250")
    for tab, name, pause in [("2 CPU", "cpu.png", 2), ("3 GPU", "gpu.png", 2)]:
        terminal.click(*terminal.find(tab))
        time.sleep(pause)
        still(renderer, terminal, 108, name, f"emtop — {tab[2:]}")
    terminal.click(*terminal.find("8 Processes"))
    time.sleep(0.5)
    terminal.key("F5")
    time.sleep(1)
    terminal.click(*terminal.find("python train"))
    time.sleep(0.5)
    still(renderer, terminal, 108, "processes.png", "emtop — process tree")
    terminal.key("F9")
    time.sleep(0.8)
    still(renderer, terminal, 108, "signal.png", "emtop — send a signal")
    terminal.close()


def pointer(image, x, y, pressed):
    d = ImageDraw.Draw(image, "RGBA")
    if pressed:
        d.ellipse([x - 14, y - 14, x + 14, y + 14], fill=(125, 207, 255, 90),
                  outline=(125, 207, 255, 220), width=2)
    arrow = [(0, 0), (0, 17), (4, 13), (7, 20), (10, 19), (7, 12), (13, 12)]
    d.polygon([(x + a, y + b) for a, b in arrow], fill=(255, 255, 255, 255), outline=(20, 20, 30, 255))


def animation(config):
    columns, rows = 112, 40
    renderer = Renderer(15)
    terminal = Terminal(columns, rows, config, "--interval", "500")
    frames, durations = [], []
    mouse = [columns * 0.6, rows * 0.6]
    step = 0.1

    def grab(pressed=False, hold=step):
        shot = window(renderer.screen(terminal.capture(), columns), 1, "emtop — devbox", shadow=False)
        pointer(shot, 12 + mouse[0] * renderer.w, 34 + mouse[1] * renderer.h, pressed)
        frames.append(shot)
        durations.append(int(hold * 1000))

    def watch(seconds):
        for _ in range(int(seconds / 0.25)):
            time.sleep(0.25)
            grab(hold=0.25)

    def click(needle, button=0):
        column, row = terminal.find(needle)
        start = list(mouse)
        for i in range(1, 7):
            ease = 1 - (1 - i / 6) ** 3
            mouse[0] = start[0] + (column + 0.5 - start[0]) * ease
            mouse[1] = start[1] + (row + 0.5 - start[1]) * ease
            grab(hold=0.05)
        terminal.click(column, row, button)
        time.sleep(0.15)
        grab(pressed=True, hold=0.2)

    watch(2.5)
    click("2 CPU")
    watch(1.5)
    click("P2 ")
    watch(2)
    click("3 GPU")
    watch(2.5)
    click("8 Processes")
    watch(1)
    click("MEM%")
    watch(1.2)
    click("F5")
    watch(1.5)
    click("python train", button=2)
    watch(2)
    click("esc")
    watch(0.5)
    click("1 Overview")
    watch(2)
    terminal.close()

    # One palette for all frames keeps colours from shimmering.
    sheet = Image.new("RGB", (frames[0].width, frames[0].height * 4))
    for i, index in enumerate([0, len(frames) // 3, len(frames) * 2 // 3, len(frames) - 1]):
        sheet.paste(frames[index], (0, i * frames[0].height))
    palette = sheet.quantize(colors=255)
    converted = [f.convert("RGB").quantize(palette=palette, dither=Image.Dither.NONE) for f in frames]
    converted[0].save(ASSETS / "demo.gif", save_all=True, append_images=converted[1:],
                      duration=durations, loop=0, optimize=True, disposal=1)
    print("wrote demo.gif", frames[0].size, len(frames), "frames",
          (ASSETS / "demo.gif").stat().st_size // 1024, "KB")


if __name__ == "__main__":
    if not BINARY.exists():
        sys.exit(f"{BINARY} is missing; build it first (see the top of this file)")
    ASSETS.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory() as config:
        stills(config)
        animation(config)
