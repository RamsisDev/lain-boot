"""Regenerate lain-boot/assets/ from lain-boot/raw/ (see SPEC.md).

Inputs (download them first, see tools/fetch_raw.sh):
  raw/clip/intro.mp4        first 3 s of the YouTube intro
  raw/img/bg.jpg            Pinterest Lain image (menu background)
  raw/LainGrubTheme/        clone of uiriansan/LainGrubTheme (GPLv3): PF2 fonts + OS icons

Usage: .venv/Scripts/python -I tools/make_assets.py [--no-intro]
Also writes raw/intro_contact.png and raw/preview_menu.png (3x nearest preview).
"""
import os
import re
import struct
import subprocess
import sys
from collections import deque

import numpy as np
import qoi
from PIL import Image, ImageFilter

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from pf2 import PF2Font  # noqa: E402

ROOT = os.path.dirname(HERE)
RAW = os.path.join(ROOT, "raw")
OUT = os.path.join(ROOT, "assets")
THEME = os.path.join(RAW, "LainGrubTheme", "lain")

W, H = 640, 360
MAX_FPS = 30
MAX_BYTES = 25_000_000

# LainGrubTheme palette (theme.txt)
BEIGE = (0xE4, 0xCB, 0xB6)   # item_color / title
PINK = (0xD2, 0x73, 0x8A)    # selected_item_color / icons
GREY = (0xCC, 0xCC, 0xCC)    # countdown
BG = (0, 0, 0)               # desktop-color
POCKET_MIN = 800             # enclosed backdrop areas >= this (source px) are keyed too
SPECK_MAX = 60       # enclosed light pockets smaller than this (source px) are leftover backdrop specks

# Layout (canvas coordinates)
SUBJECT_H = 330              # height of the Lain cut-out
SUBJECT_CX = 172             # its horizontal centre
COL_X = 352                  # menu column (title, buttons, hints, countdown)
TITLE_Y = 72
BTN_W, BTN_H = 248, 44
BTN_Y = 108
BTN_GAP = 10
ICON = 32                    # theme icons are 64x64 -> exact 2x box downsample
HINT_Y = 220
COUNT_Y = 266


def font(name):
    return PF2Font(os.path.join(THEME, name))


# ---------------------------------------------------------------- helpers
def save_qoi(name, img):
    a = np.ascontiguousarray(np.asarray(img, dtype=np.uint8))
    data = qoi.encode(a)
    with open(os.path.join(OUT, name), "wb") as f:
        f.write(data)
    return len(data)


def paint(canvas, mask, x, y, color, alpha=255):
    """Alpha-composite a solid colour through a bool/uint8 mask onto an RGBA float canvas."""
    h, w = mask.shape
    m = mask.astype(np.float32)
    if mask.dtype != bool:
        m = m / 255.0
    m = m * (alpha / 255.0)
    region = canvas[y:y + h, x:x + w]
    src = np.array(color + (255,), np.float32)
    a = m[..., None]
    out_a = a[..., 0] + region[..., 3] / 255.0 * (1 - a[..., 0])
    rgb = (src[:3] * a + region[..., :3] * (region[..., 3:] / 255.0) * (1 - a))
    safe = np.where(out_a > 0, out_a, 1)[..., None]
    region[..., :3] = rgb / safe
    region[..., 3] = out_a * 255.0


def text(canvas, fnt, s, x, y, color, alpha=255, spacing=0):
    m = fnt.render_mask(s, spacing)
    paint(canvas, m, x, y, color, alpha)
    return m.shape[1]


def rect_mask(w, h, t=1):
    m = np.zeros((h, w), bool)
    m[:t, :] = m[-t:, :] = True
    m[:, :t] = m[:, -t:] = True
    return m


def icon_mask(name, size):
    """Theme icon (pink on alpha) -> crisp 1-bit mask at `size`."""
    im = Image.open(os.path.join(THEME, "icons", name)).convert("RGBA")
    a = np.asarray(im.getchannel("A").resize((size, size), Image.BOX))
    return a >= 128


def to_u8(canvas):
    return np.clip(canvas + 0.5, 0, 255).astype(np.uint8)


# ---------------------------------------------------------------- intro
def build_intro():
    import imageio_ffmpeg

    ff = imageio_ffmpeg.get_ffmpeg_exe()
    src = os.path.join(RAW, "clip", "intro.mp4")
    probe = subprocess.run([ff, "-i", src], capture_output=True, text=True).stderr
    fps_src = float(re.search(r"([\d.]+) fps", probe).group(1))
    fps = min(int(round(fps_src)), MAX_FPS)
    # the source is 4:3 pillarboxed inside 16:9: find the black bars so we can fill 16:9
    sw, sh = (int(v) for v in re.search(r" Video: .*?(\d{2,5})x(\d{2,5})", probe).groups())
    full = subprocess.run([ff, "-v", "error", "-i", src, "-t", "3", "-f", "rawvideo",
                           "-pix_fmt", "gray", "-"], capture_output=True, check=True).stdout
    peak = np.frombuffer(full, np.uint8).reshape(-1, sh, sw).max(axis=0)
    cols = np.nonzero(peak.max(axis=0) > 24)[0]
    rows = np.nonzero(peak.max(axis=1) > 24)[0]
    cx0, cx1, cy0, cy1 = cols[0] + 2, cols[-1] - 1, rows[0] + 2, rows[-1] - 1  # 2px inset
    crop_src = f"crop={cx1 - cx0}:{cy1 - cy0}:{cx0}:{cy0}"
    while True:
        vf = (f"{crop_src},fps={fps},scale={W}:{H}:force_original_aspect_ratio=increase:flags=lanczos,"
              f"crop={W}:{H}")
        raw = subprocess.run([ff, "-v", "error", "-i", src, "-t", "3", "-vf", vf,
                              "-f", "rawvideo", "-pix_fmt", "rgb24", "-"],
                             capture_output=True, check=True).stdout
        frames = np.frombuffer(raw, np.uint8).reshape(-1, H, W, 3)
        blobs = [qoi.encode(np.ascontiguousarray(f)) for f in frames]
        total = 16 + sum(4 + len(b) for b in blobs)
        if total < MAX_BYTES or fps <= 12:
            break
        fps -= 2  # lower fps before resolution
    with open(os.path.join(OUT, "intro.bin"), "wb") as f:
        f.write(b"LAINVID1" + struct.pack("<HHHH", W, H, fps, len(blobs)))
        for b in blobs:
            f.write(struct.pack("<I", len(b)))
            f.write(b)
    # contact sheet: every 6th frame, half size
    picks = frames[::6]
    cols = 4
    rows = (len(picks) + cols - 1) // cols
    sheet = Image.new("RGB", (cols * W // 2, rows * H // 2))
    for i, fr in enumerate(picks):
        sheet.paste(Image.fromarray(fr).resize((W // 2, H // 2)), ((i % cols) * W // 2, (i // cols) * H // 2))
    sheet.save(os.path.join(RAW, "intro_contact.png"))
    print(f"intro.bin: {fps} fps (source {fps_src}), {len(blobs)} frames, {total} bytes, src {crop_src}")
    if total >= MAX_BYTES:
        raise SystemExit("intro.bin is over the size target")


# ---------------------------------------------------------------- background
def bayer(n):
    m = np.array([[0]])
    while m.shape[0] < n:
        m = np.block([[4 * m, 4 * m + 2], [4 * m + 3, 4 * m + 1]])
    return (m + 0.5) / m.size


def cutout():
    """Key out the flat light backdrop of the Pinterest image (flood fill from the border)."""
    im = Image.open(os.path.join(RAW, "img", "bg.jpg")).convert("RGB")
    a = np.asarray(im).astype(np.int16)
    backdrop = np.median(np.concatenate([a[0], a[-1], a[:, 0], a[:, -1]]), axis=0)
    near = np.abs(a - backdrop).max(axis=2) <= 40
    # flood fill from the border through "near backdrop" pixels
    bg = np.zeros(near.shape, bool)
    bg[0, :] = near[0, :]; bg[-1, :] = near[-1, :]; bg[:, 0] = near[:, 0]; bg[:, -1] = near[:, -1]
    while True:
        grown = bg.copy()
        grown[1:] |= bg[:-1]; grown[:-1] |= bg[1:]; grown[:, 1:] |= bg[:, :-1]; grown[:, :-1] |= bg[:, 1:]
        grown &= near
        if (grown == bg).all():
            break
        bg = grown
    # enclosed pockets of backdrop (e.g. between hair strand and neck); big ones only,
    # so the eye whites survive
    seen = bg.copy()
    hgt, wid = near.shape
    for y0, x0 in zip(*np.nonzero(near & ~seen)):
        if seen[y0, x0]:
            continue
        comp, queue = [], deque([(y0, x0)])
        seen[y0, x0] = True
        while queue:
            y, x = queue.popleft()
            comp.append((y, x))
            for ny, nx in ((y + 1, x), (y - 1, x), (y, x + 1), (y, x - 1)):
                if 0 <= ny < hgt and 0 <= nx < wid and near[ny, nx] and not seen[ny, nx]:
                    seen[ny, nx] = True
                    queue.append((ny, nx))
        # pockets that are tiny (stray backdrop specks at the hair edge) or big are backdrop;
        # mid-sized ones are the eye whites and stay
        if len(comp) >= POCKET_MIN or len(comp) < SPECK_MAX:
            ys, xs = zip(*comp)
            bg[list(ys), list(xs)] = True
    # eat the light JPEG halo just outside the silhouette
    light = a.min(axis=2) > 150
    for _ in range(2):
        ring = np.zeros_like(bg)
        ring[1:] |= bg[:-1]; ring[:-1] |= bg[1:]; ring[:, 1:] |= bg[:, :-1]; ring[:, :-1] |= bg[:, 1:]
        bg |= ring & light
    fg = ~bg
    # ignore thin glitch streaks: use rows/cols with a decent amount of subject
    rows = np.nonzero(fg.sum(1) > 20)[0]
    cols = np.nonzero(fg.sum(0) > 20)[0]
    y0, y1, x0, x1 = rows[0], rows[-1] + 1, cols[0], cols[-1] + 1
    rgba = np.dstack([a.astype(np.uint8), (fg * 255).astype(np.uint8)])
    return Image.fromarray(rgba[y0:y1, x0:x1], "RGBA")


def build_bg(fonts):
    canvas = np.zeros((H, W, 4), np.float32)
    canvas[..., :3] = BG
    canvas[..., 3] = 255

    sub = cutout()
    scale = SUBJECT_H / sub.height
    sw, sh = round(sub.width * scale), SUBJECT_H
    # premultiplied resize so the keyed edge does not drag in backdrop colour
    s = np.asarray(sub).astype(np.float32)
    s[..., :3] *= s[..., 3:] / 255.0
    rs = [np.asarray(Image.fromarray(s[..., c]).resize((sw, sh), Image.LANCZOS)) for c in range(4)]
    rs = np.clip(np.dstack(rs), 0, 255)
    alpha = rs[..., 3] / 255.0
    sx, sy = SUBJECT_CX - sw // 2, (H - sh) // 2 + 6

    # dithered pink halo around the silhouette (like the dotted glow of the theme banner)
    sil = np.zeros((H, W), np.float32)
    sil[sy:sy + sh, sx:sx + sw] = alpha
    sil_img = Image.fromarray((sil * 255).astype(np.uint8))
    glow = np.asarray(sil_img.filter(ImageFilter.GaussianBlur(7))).astype(np.float32) / 255.0
    glow = np.clip(glow * 1.6, 0, 1) * (1 - sil)
    thr = np.tile(bayer(4), (H // 4 + 1, W // 4 + 1))[:H, :W]
    dots = (glow * 0.55 > thr).astype(np.float32)
    paint(canvas, (dots * 255).astype(np.uint8), 0, 0, PINK, 110)

    region = canvas[sy:sy + sh, sx:sx + sw]
    region[..., :3] = rs[..., :3] + region[..., :3] * (1 - alpha[..., None])

    tiny = fonts["t12"]
    text(canvas, fonts["b20"], "Elige un sistema", COL_X, TITLE_Y, BEIGE)
    # key hints
    for row, items in enumerate(((("↑↓", "mover"), ("enter", "arrancar")),
                                 (("g", "generaciones de nixos"),))):
        x, y = COL_X, HINT_Y + row * 16
        for key, label in items:
            x += text(canvas, fonts["t14"], key, x, y, PINK) + 8
            x += text(canvas, fonts["t14"], label, x, y, BEIGE) + 20
    # wired decoration
    text(canvas, tiny, "present day, present time.", COL_X, 330, PINK, 150)
    text(canvas, tiny, "LAYER:01  //  WIRED", W - 12 - tiny.text_width("LAYER:01  //  WIRED"), 12, PINK, 120)
    # thin separator above the countdown
    canvas[COUNT_Y - 9, COL_X:COL_X + BTN_W, :3] = np.array(PINK) * 0.45 + canvas[COUNT_Y - 9, COL_X:COL_X + BTN_W, :3] * 0.55
    return to_u8(canvas)[..., :3]


# ---------------------------------------------------------------- sprites
def build_button(fonts, label, icon, selected):
    c = np.zeros((BTN_H, BTN_W, 4), np.float32)
    if selected:
        fill = np.ones((BTN_H, BTN_W), bool)
        paint(c, fill, 0, 0, PINK, 46)
        paint(c, rect_mask(BTN_W, BTN_H, 2), 0, 0, PINK)
        col = PINK
        fnt = fonts["b20"]
    else:
        paint(c, np.ones((BTN_H, BTN_W), bool), 0, 0, (0, 0, 0), 110)
        paint(c, rect_mask(BTN_W, BTN_H, 1), 0, 0, BEIGE, 70)
        col = BEIGE
        fnt = fonts["r20"]
    im = icon_mask(icon, ICON)
    paint(c, im, 12, (BTN_H - ICON) // 2, PINK if selected else BEIGE)
    m = fnt.render_mask(label)
    paint(c, m, 12 + ICON + 12, (BTN_H - m.shape[0]) // 2 + 1, col)
    if selected:
        arrow = fonts["b20"].render_mask("‹")
        paint(c, arrow, BTN_W - 14 - arrow.shape[1], (BTN_H - arrow.shape[0]) // 2, PINK)
    return to_u8(c)


def build_counts(fonts):
    fnt = fonts["r17"]
    labels = [f"windows en {n}" for n in range(11)]
    w = max(fnt.text_width(s) for s in labels) + 2
    h = fnt.ascent + fnt.descent
    out = []
    for s in labels:
        c = np.zeros((h, w, 4), np.float32)
        text(c, fnt, s, 0, 0, GREY)
        out.append(to_u8(c))
    return out


# ---------------------------------------------------------------- main
def main():
    os.makedirs(OUT, exist_ok=True)
    if "--no-intro" not in sys.argv:
        build_intro()
    fonts = {
        "b20": font("ubuntu_bold_20.pf2"),
        "r20": font("ubuntu_regular_20.pf2"),
        "r17": font("ubuntu_regular_17.pf2"),
        "t12": font("terminus_regular_12.pf2"),
        "t14": font("terminus_regular_14.pf2"),
        "t16": font("terminus_regular_16.pf2"),
    }
    bg = build_bg(fonts)
    save_qoi("bg.qoi", bg)
    btns = {}
    for key, label, icon in (("windows", "Windows", "windows.png"), ("nixos", "NixOS", "nixos.png")):
        for sel in (False, True):
            img = build_button(fonts, label, icon, sel)
            btns[(key, sel)] = img
            save_qoi(f"btn_{key}{'_sel' if sel else ''}.qoi", img)
    counts = build_counts(fonts)
    for n, img in enumerate(counts):
        save_qoi(f"count_{n}.qoi", img)
    layout = {"windows": (COL_X, BTN_Y), "nixos": (COL_X, BTN_Y + BTN_H + BTN_GAP), "count": (COL_X, COUNT_Y)}
    with open(os.path.join(OUT, "layout.txt"), "w", newline="\n") as f:
        f.write("# lain-boot menu layout: key x y (top-left on the 640x360 canvas)\n")
        for k, (x, y) in layout.items():
            f.write(f"{k} {x} {y}\n")

    # preview: bg + Windows selected + count_10, 3x nearest
    prev = Image.fromarray(bg).convert("RGBA")
    for (key, sel), pos in (((("windows", True)), layout["windows"]), ((("nixos", False)), layout["nixos"])):
        prev.alpha_composite(Image.fromarray(btns[(key, sel)], "RGBA"), pos)
    prev.alpha_composite(Image.fromarray(counts[10], "RGBA"), layout["count"])
    prev.convert("RGB").resize((W * 3, H * 3), Image.NEAREST).save(os.path.join(RAW, "preview_menu.png"))
    for name in sorted(os.listdir(OUT)):
        print(f"{name:22s} {os.path.getsize(os.path.join(OUT, name)):>10d}")


if __name__ == "__main__":
    main()
