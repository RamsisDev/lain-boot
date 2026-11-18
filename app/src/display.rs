//! GOP output: mode selection, nearest-neighbour integer scaling of the
//! 640x360 canvas and the animated CRT filter, all in one pass.
//!
//! Hot loop budget (2560x1440, k = 4): ~3.7 Mpx per frame, so the per-pixel
//! work is a table lookup + 3 integer multiplies. Everything that depends only
//! on the row (scanline mask, vertical vignette, rolling band, flicker, fade)
//! is folded into one `rowf[y]` per frame; everything that depends only on the
//! column (horizontal vignette) is in `colv[x]`; grain comes from a static
//! random table read at a random per-row offset.

use alloc::vec;
use alloc::vec::Vec;
use uefi::boot::{self, ScopedProtocol};
use uefi::proto::console::gop::{BltOp, BltPixel, BltRegion, GraphicsOutput};

use crate::open_shared;

/// Logical canvas size (SPEC: 640x360, 16:9).
pub const CW: usize = 640;
pub const CH: usize = 360;

/// Maximum integer scale (2560x1440). Higher k (4K = 6) costs ~2.3x the
/// per-frame work and risks dropping below 30 fps; a capped 4K screen gets
/// a centred 2560x1440 picture with black borders.
const MAX_K: usize = 4;

/// Canvas rows rendered per GOP blt call (keeps the output buffer cache-sized
/// while avoiding 360 firmware calls per frame).
const BAND_ROWS: usize = 8;
/// Length of the random grain table (power of two).
const NOISE_LEN: usize = 4096;
/// Grain amplitude, in 1/256 of brightness.
const NOISE_AMP: u32 = 12;

pub struct Display {
    gop: ScopedProtocol<GraphicsOutput>,
    /// Integer scale factor.
    pub k: usize,
    pub scr_w: usize,
    pub scr_h: usize,
    /// Top-left corner of the scaled canvas on screen.
    ox: usize,
    oy: usize,
    /// Visible output size (CW*k x CH*k, clipped to the screen).
    out_w: usize,
    out_h: usize,
    /// Output buffer for BAND_ROWS canvas rows (stride = CW*k).
    band: Vec<u32>,
    /// Horizontal vignette per output column (0..=256).
    colv: Vec<i32>,
    /// Vertical vignette * scanline mask per output row (0..=256), static.
    row_static: Vec<i32>,
    /// Per-frame row factor and per-frame grain offset.
    rowf: Vec<i32>,
    rowoff: Vec<u32>,
    /// Grain table, NOISE_LEN + CW*k entries so a row can slice it directly.
    noise: Vec<i32>,
    rng: u32,
}

impl Display {
    /// Pick the GOP mode (largest exact 640k x 360k with k <= MAX_K, else the
    /// current one) and precompute the CRT tables.
    pub fn new() -> uefi::Result<Self> {
        let handle = boot::get_handle_for_protocol::<GraphicsOutput>()?;
        let mut gop = open_shared::<GraphicsOutput>(handle)?;

        // Largest mode that is an exact integer multiple of the canvas, k <= MAX_K.
        let mut best: Option<(usize, uefi::proto::console::gop::Mode)> = None;
        for m in gop.modes() {
            let (w, h) = m.info().resolution();
            if w >= CW && w % CW == 0 && h % CH == 0 && w / CW == h / CH && w / CW <= MAX_K {
                let k = w / CW;
                if best.as_ref().is_none_or(|(bk, _)| k > *bk) {
                    best = Some((k, m));
                }
            }
        }
        if let Some((_, mode)) = best
            && mode.info().resolution() != gop.current_mode_info().resolution() {
                // If this fails we just stay in the current mode.
                let _ = gop.set_mode(&mode);
            }

        let (scr_w, scr_h) = gop.current_mode_info().resolution();
        // Fallback rule (no exact mode): biggest k that fits, capped, centred.
        let k = (scr_w / CW).min(scr_h / CH).clamp(1, MAX_K);
        let full_w = CW * k;
        let out_w = full_w.min(scr_w);
        let out_h = (CH * k).min(scr_h);
        let ox = (scr_w - out_w) / 2;
        let oy = (scr_h - out_h) / 2;

        let mut d = Display {
            gop,
            k,
            scr_w,
            scr_h,
            ox,
            oy,
            out_w,
            out_h,
            band: vec![0; full_w * k * BAND_ROWS],
            colv: vignette(full_w, 30, 40),
            row_static: Vec::new(),
            rowf: vec![0; out_h],
            rowoff: vec![0; out_h],
            noise: Vec::new(),
            rng: 0x2545_F491,
        };

        // Scanline mask: the last output row of every k-row group is darker
        // (alternate rows when k == 1). Combined with the vertical vignette.
        let period = if k == 1 { 2 } else { k };
        let dark: i32 = match k {
            1 => 205,
            2 => 180,
            _ => 160,
        };
        let vrow = vignette(out_h, 30, 40);
        d.row_static = (0..out_h)
            .map(|y| {
                let s = if y % period == period - 1 { dark } else { 256 };
                (s * vrow[y]) >> 8
            })
            .collect();

        // Static grain table, centred on 0.
        let mut noise = Vec::with_capacity(NOISE_LEN + full_w);
        for _ in 0..NOISE_LEN + full_w {
            let r = d.next_rand() % (2 * NOISE_AMP + 1);
            noise.push(r as i32 - NOISE_AMP as i32);
        }
        d.noise = noise;

        d.clear_screen();
        Ok(d)
    }

    /// Cheap xorshift32 PRNG.
    #[inline]
    fn next_rand(&mut self) -> u32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x
    }

    /// Fill the whole screen (including borders) with black.
    pub fn clear_screen(&mut self) {
        let (w, h) = (self.scr_w, self.scr_h);
        let _ = self.gop.blt(BltOp::VideoFill {
            color: BltPixel::new(0, 0, 0),
            dest: (0, 0),
            dims: (w, h),
        });
    }

    /// Recompute the per-row factors for this frame.
    /// `fade`: 0 (black) ..= 256 (full brightness). `t_ms`: animation time.
    fn update_rows(&mut self, fade: u32, t_ms: u64) {
        let h = self.out_h as i64;
        // Subtle per-frame brightness flicker: 248..=256.
        let flicker = 248 + (self.next_rand() % 9) as i32;
        // Bright band that rolls down slowly: one pass every 7 s, with the
        // band fully off-screen for a moment between passes.
        let bh = (h / 7).max(4);
        let cycle_ms: i64 = 7000;
        let total = h + 2 * bh;
        let pos = (t_ms as i64 % cycle_ms) * total / cycle_ms - bh;
        let fade = fade.min(256) as i32;

        for y in 0..self.out_h {
            let mut f = self.row_static[y];
            let d = (y as i64 - pos).abs();
            if d < bh {
                // Up to +14% brightness at the band centre (triangle profile).
                f = (f * (256 + (36 * (bh - d) / bh) as i32)) >> 8;
            }
            f = (f * flicker) >> 8;
            f = (f * fade) >> 8;
            self.rowf[y] = f;
            self.rowoff[y] = self.next_rand() & (NOISE_LEN as u32 - 1);
        }
    }

    /// Scale `canvas` (640x360 XRGB) to the screen with the CRT filter.
    pub fn present(&mut self, canvas: &[u32], fade: u32, t_ms: u64) {
        if canvas.len() < CW * CH {
            return;
        }
        if fade == 0 {
            // Pure black frame: one fill instead of a full render.
            let (ox, oy, w, h) = (self.ox, self.oy, self.out_w, self.out_h);
            let _ = self.gop.blt(BltOp::VideoFill {
                color: BltPixel::new(0, 0, 0),
                dest: (ox, oy),
                dims: (w, h),
            });
            return;
        }
        self.update_rows(fade, t_ms);

        let k = self.k;
        let full_w = CW * k;
        let mut cy0 = 0;
        while cy0 < CH {
            let cy1 = (cy0 + BAND_ROWS).min(CH);
            let mut rows = 0usize;
            for cy in cy0..cy1 {
                let src = &canvas[cy * CW..(cy + 1) * CW];
                for j in 0..k {
                    let y = cy * k + j;
                    if y >= self.out_h {
                        break;
                    }
                    let off = self.rowoff[y] as usize;
                    let dst = &mut self.band[rows * full_w..(rows + 1) * full_w];
                    render_row(
                        dst,
                        src,
                        k,
                        &self.colv,
                        &self.noise[off..off + full_w],
                        self.rowf[y],
                    );
                    rows += 1;
                }
            }
            if rows == 0 {
                break;
            }
            let buf = as_blt(&self.band[..rows * full_w]);
            let _ = self.gop.blt(BltOp::BufferToVideo {
                buffer: buf,
                src: BltRegion::SubRectangle { coords: (0, 0), px_stride: full_w },
                dest: (self.ox, self.oy + cy0 * k),
                dims: (self.out_w, rows),
            });
            cy0 = cy1;
        }
    }
}

/// One output row: nearest-neighbour (each canvas pixel -> k output pixels),
/// brightness factor f = rowf * (colv + grain) / 256, saturating per channel.
///
/// Channel maths uses SWAR in a u64: blue in bits 0..16, red in bits 32..48,
/// so both are multiplied at once; green gets its own multiply. f <= ~330, so
/// every lane stays below 2^17 and cannot spill into its neighbour.
#[inline(always)]
fn render_row(dst: &mut [u32], src: &[u32], k: usize, colv: &[i32], noise: &[i32], rf: i32) {
    let rf = rf as u32;
    for (((d, cv), nz), &s) in dst
        .chunks_exact_mut(k)
        .zip(colv.chunks_exact(k))
        .zip(noise.chunks_exact(k))
        .zip(src)
    {
        let s = s as u64;
        let rb = (s & 0xFF) | ((s & 0xFF_0000) << 16);
        let g = (s >> 8) & 0xFF;
        for i in 0..k {
            // colv >= ~120 and |grain| <= 12, so the sum is always positive.
            let f = ((rf * (cv[i] + nz[i]) as u32) >> 8) as u64;
            let mut v = (rb * f) >> 8;
            // Saturate lanes that went above 255 (bit 8 set) to 0xFF.
            v |= ((v >> 8) & 0x1_0000_0001) * 0xFF;
            let gg = ((g * f) >> 8).min(255);
            d[i] = ((v & 0xFF) | ((v >> 16) & 0xFF_0000) | (gg << 8)) as u32;
        }
    }
}

/// Integer vignette profile over `n` samples: 256 in the centre, falling off
/// with d^2 and d^4 terms (`a2`, `a4` in 1/256) towards both edges.
fn vignette(n: usize, a2: i64, a4: i64) -> Vec<i32> {
    let n1 = (n.max(2) - 1) as i64;
    (0..n as i64)
        .map(|i| {
            let d = 2 * i - n1; // -n1 ..= n1
            let d2 = d * d * 256 / (n1 * n1); // 0..=256
            (256 - (a2 * d2 + a4 * d2 * d2 / 256) / 256) as i32
        })
        .collect()
}

/// View an XRGB u32 buffer as GOP blt pixels (identical memory layout:
/// little-endian 0x00RRGGBB == [B, G, R, reserved]).
fn as_blt(px: &[u32]) -> &[BltPixel] {
    // SAFETY: BltPixel is repr(C) with four u8 fields (size 4, align 1), so
    // any u32 slice is a valid BltPixel slice of the same length.
    unsafe { core::slice::from_raw_parts(px.as_ptr().cast::<BltPixel>(), px.len()) }
}
