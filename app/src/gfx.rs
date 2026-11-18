//! Canvas (640x360 XRGB) drawing helpers: alpha-blended sprites, rectangles,
//! a tiny built-in 5x7 font for the fallback UI, and the TV power-off effect.

use crate::assets::Sprite;
use crate::display::{CH, CW};

/// Blend `src` (0xAARRGGBB, straight alpha) over `dst` (XRGB).
/// Integer maths: (s*a + d*(255-a)) / 255 per channel, done two channels at a
/// time (R and B share one u32 with 16-bit lanes).
#[inline(always)]
pub fn blend(dst: u32, src: u32) -> u32 {
    let a = src >> 24;
    if a == 255 {
        return src & 0xFF_FFFF;
    }
    if a == 0 {
        return dst;
    }
    let ia = 255 - a;
    let rb = (src & 0xFF00FF) * a + (dst & 0xFF00FF) * ia; // lanes <= 65025
    let g = (src & 0x00FF00) * a + (dst & 0x00FF00) * ia;
    // x/255 ~= (x + 1 + (x >> 8)) >> 8, exact for 0..=65025.
    let rb = ((rb + 0x010001 + ((rb >> 8) & 0xFF00FF)) >> 8) & 0xFF00FF;
    let g = ((g + 0x000100 + ((g >> 8) & 0x00FF00)) >> 8) & 0x00FF00;
    rb | g
}

/// Draw a sprite with alpha blending, clipped to the canvas.
pub fn draw_sprite(canvas: &mut [u32], s: &Sprite, x: i32, y: i32) {
    let (x0, y0) = (x.max(0), y.max(0));
    let x1 = (x + s.w as i32).min(CW as i32);
    let y1 = (y + s.h as i32).min(CH as i32);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    for cy in y0..y1 {
        let sy = (cy - y) as usize;
        let sx0 = (x0 - x) as usize;
        let n = (x1 - x0) as usize;
        let src = &s.px[sy * s.w + sx0..sy * s.w + sx0 + n];
        let dst = &mut canvas[cy as usize * CW + x0 as usize..][..n];
        for (d, &p) in dst.iter_mut().zip(src) {
            *d = blend(*d, p);
        }
    }
}

/// Copy an opaque image (e.g. the background) at (0,0), black elsewhere.
pub fn draw_opaque(canvas: &mut [u32], s: &Sprite) {
    if s.w == CW && s.h == CH {
        for (d, &p) in canvas.iter_mut().zip(s.px.iter()) {
            *d = p & 0xFF_FFFF;
        }
    } else {
        canvas.fill(0);
        let (w, h) = (s.w.min(CW), s.h.min(CH));
        for y in 0..h {
            for x in 0..w {
                canvas[y * CW + x] = s.px[y * s.w + x] & 0xFF_FFFF;
            }
        }
    }
}

/// Blend a solid rectangle (colour 0xAARRGGBB), clipped.
pub fn fill_rect(canvas: &mut [u32], x: i32, y: i32, w: i32, h: i32, color: u32) {
    let (x0, y0) = (x.max(0), y.max(0));
    let x1 = (x + w).min(CW as i32);
    let y1 = (y + h).min(CH as i32);
    for cy in y0..y1 {
        for cx in x0..x1 {
            let d = &mut canvas[cy as usize * CW + cx as usize];
            *d = blend(*d, color);
        }
    }
}

/// 1-pixel rectangle outline.
pub fn outline_rect(canvas: &mut [u32], x: i32, y: i32, w: i32, h: i32, t: i32, color: u32) {
    fill_rect(canvas, x, y, w, t, color);
    fill_rect(canvas, x, y + h - t, w, t, color);
    fill_rect(canvas, x, y, t, h, color);
    fill_rect(canvas, x + w - t, y, t, h, color);
}

/// Minimal 5x7 font: only what the fallback UI needs.
fn glyph(c: char) -> Option<[u8; 7]> {
    Some(match c {
        'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b10101, 0b01010],
        'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
        'D' => [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'X' => [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111],
        '3' => [0b11111, 0b00010, 0b00100, 0b00010, 0b00001, 0b10001, 0b01110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        _ => return None, // space / unknown: blank cell
    })
}

/// Width in canvas pixels of `text` at `scale`.
pub fn text_width(text: &str, scale: i32) -> i32 {
    let n = text.chars().count() as i32;
    if n == 0 { 0 } else { n * 6 * scale - scale }
}

/// Draw text with the built-in font.
pub fn draw_text(canvas: &mut [u32], text: &str, x: i32, y: i32, scale: i32, color: u32) {
    let mut cx = x;
    for c in text.chars() {
        if let Some(rows) = glyph(c) {
            for (ry, bits) in rows.iter().enumerate() {
                for rx in 0..5 {
                    if bits & (0x10 >> rx) != 0 {
                        fill_rect(canvas, cx + rx * scale, y + ry as i32 * scale, scale, scale, color);
                    }
                }
            }
        }
        cx += 6 * scale;
    }
}

/// Scale one channel-packed colour towards white by `w` (0..=256).
#[inline]
fn whiten(c: u32, w: u32) -> u32 {
    let ch = |s: u32| {
        let v = (c >> s) & 0xFF;
        (v + (((255 - v) * w) >> 8)).min(255) << s
    };
    ch(16) | ch(8) | ch(0)
}

/// Total duration of the TV power-off animation (SPEC: ~500 ms).
pub const TV_OFF_MS: u64 = 500;
const SQUASH_MS: u64 = 250;
const SHRINK_MS: u64 = 150;

/// Render the TV power-off frame at time `t` (ms) into `out`, from the last
/// menu image `src`:
///  0..250 ms   the picture squashes vertically into a bright horizontal line,
///  250..400 ms the line shrinks horizontally to a dot,
///  400..500 ms the dot fades to black.
pub fn tv_off_frame(out: &mut [u32], src: &[u32], t: u64) {
    out.fill(0);
    let cx = CW as i32 / 2;
    let cy = CH as i32 / 2;
    if t < SQUASH_MS {
        // p: 0..256 progress, ease-in so it accelerates like a real CRT.
        let p = (t * 256 / SQUASH_MS) as u32;
        let inv = 256 - p;
        let hh = ((CH as u32 * inv * inv) >> 16).max(2) as usize;
        let top = (CH - hh) / 2;
        let wh = p * 220 / 256; // increasingly washed out towards white
        for dy in 0..hh {
            let sy = dy * CH / hh;
            let srow = &src[sy * CW..(sy + 1) * CW];
            let drow = &mut out[(top + dy) * CW..(top + dy + 1) * CW];
            for (d, &s) in drow.iter_mut().zip(srow) {
                *d = whiten(s & 0xFF_FFFF, wh);
            }
        }
    } else if t < SQUASH_MS + SHRINK_MS {
        let q = ((t - SQUASH_MS) * 256 / SHRINK_MS) as u32;
        let inv = 256 - q;
        let half = ((CW as u32 / 2 * inv * inv) >> 16).max(2) as i32;
        fill_rect(out, cx - half, cy - 1, 2 * half, 2, 0xFFF4F8FF);
        // Soft glow above and below the line.
        fill_rect(out, cx - half, cy - 2, 2 * half, 1, 0x80B0C8FF);
        fill_rect(out, cx - half, cy + 1, 2 * half, 1, 0x80B0C8FF);
    } else if t < TV_OFF_MS {
        let r = ((t - SQUASH_MS - SHRINK_MS) * 256 / (TV_OFF_MS - SQUASH_MS - SHRINK_MS)) as u32;
        let a = 255 - (r * 255 / 256).min(255);
        fill_rect(out, cx - 2, cy - 1, 4, 2, a << 24 | 0xFFFFFF);
        fill_rect(out, cx - 3, cy - 2, 6, 4, (a / 3) << 24 | 0xB0C8FF);
    }
}
