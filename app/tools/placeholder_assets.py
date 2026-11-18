"""Generate PLACEHOLDER assets for testing lainboot.efi before the real ones exist.

Usage (from lain-boot/):
    .venv/Scripts/python -I app/tools/placeholder_assets.py [out_dir]

Default output: app/placeholder-assets/ (never lain-boot/assets/).
Formats follow SPEC.md: standard QOI images, intro.bin = LAINVID1 container.
"""
import os
import struct
import sys

import numpy as np
import qoi
from PIL import Image, ImageDraw, ImageFont

W, H = 640, 360
HERE = os.path.dirname(os.path.abspath(__file__))
OUT = sys.argv[1] if len(sys.argv) > 1 else os.path.join(HERE, "..", "placeholder-assets")


def font(size):
    try:
        return ImageFont.load_default(size=size)
    except TypeError:  # very old Pillow
        return ImageFont.load_default()


def save_qoi(name, img):
    arr = np.ascontiguousarray(np.asarray(img))
    qoi.write(os.path.join(OUT, name), arr)


def intro_frames(fps=25, seconds=3):
    """Simple animated test pattern: expanding rings + moving bar + frame number."""
    n = fps * seconds
    yy, xx = np.mgrid[0:H, 0:W]
    dist = np.hypot(xx - W / 2, yy - H / 2)
    frames = []
    for i in range(n):
        t = i / n
        rings = ((dist - t * 400) % 60 < 6)
        img = np.zeros((H, W, 3), np.uint8)
        img[..., 0] = 20
        img[..., 2] = 40
        img[rings] = (200, 120, 255)
        bar_y = int(t * (H - 20))
        img[bar_y:bar_y + 20, :, 1] = 200
        pil = Image.fromarray(img)
        d = ImageDraw.Draw(pil)
        d.text((20, 20), f"PLACEHOLDER INTRO {i + 1}/{n}", fill=(255, 255, 255), font=font(24))
        frames.append(qoi.encode(np.asarray(pil)))
    return fps, frames


def write_intro():
    fps, frames = intro_frames()
    with open(os.path.join(OUT, "intro.bin"), "wb") as f:
        f.write(b"LAINVID1" + struct.pack("<4H", W, H, fps, len(frames)))
        for fr in frames:
            f.write(struct.pack("<I", len(fr)))
            f.write(fr)


def write_bg():
    img = Image.new("RGB", (W, H))
    px = np.zeros((H, W, 3), np.uint8)
    px[..., 0] = np.linspace(10, 40, H)[:, None]
    px[..., 2] = np.linspace(20, 70, H)[:, None]
    px[::24, :] = (70, 60, 100)
    img = Image.fromarray(px)
    d = ImageDraw.Draw(img)
    d.text((24, 24), "lain-boot placeholder bg", fill=(220, 200, 255), font=font(20))
    save_qoi("bg.qoi", img)


def write_button(name, label, selected):
    bw, bh = 248, 44
    img = Image.new("RGBA", (bw, bh), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    fill = (230, 220, 255, 200) if selected else (40, 30, 60, 140)
    text = (20, 10, 40, 255) if selected else (220, 210, 255, 255)
    d.rounded_rectangle((0, 0, bw - 1, bh - 1), radius=8, fill=fill, outline=(255, 255, 255, 255), width=2)
    d.text((bw // 2, bh // 2), label, fill=text, font=font(24), anchor="mm")
    save_qoi(name, img)


def write_counts():
    cw, ch = 140, 22
    for n in range(11):
        img = Image.new("RGBA", (cw, ch), (0, 0, 0, 0))
        d = ImageDraw.Draw(img)
        d.text((cw // 2, ch // 2), f"windows en {n}", fill=(230, 230, 255, 255), font=font(18), anchor="mm")
        save_qoi(f"count_{n}.qoi", img)


def main():
    os.makedirs(OUT, exist_ok=True)
    write_intro()
    write_bg()
    write_button("btn_windows.qoi", "WINDOWS", False)
    write_button("btn_windows_sel.qoi", "WINDOWS", True)
    write_button("btn_nixos.qoi", "NIXOS", False)
    write_button("btn_nixos_sel.qoi", "NIXOS", True)
    write_counts()
    with open(os.path.join(OUT, "layout.txt"), "w", newline="\n") as f:
        f.write("# placeholder layout: key x y\nwindows 196 130\nnixos 196 186\ncount 250 290\n")
    print("placeholder assets written to", os.path.abspath(OUT))


if __name__ == "__main__":
    main()
