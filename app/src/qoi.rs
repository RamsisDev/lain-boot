//! Tiny, defensive QOI decoder (https://qoiformat.org/qoi-specification.pdf).
//!
//! Pixels are produced as `u32` in `0xAARRGGBB` order: the low 24 bits are the
//! XRGB layout GOP blt expects, the top byte carries alpha for sprites.
//! Corrupt input never panics: every read is bounds-checked and a truncated
//! stream simply leaves the remaining pixels at the last decoded colour.

use alloc::vec::Vec;

/// Refuse absurd headers (protects the allocator from garbage files).
const MAX_PIXELS: usize = 4096 * 4096;

#[derive(Debug, Clone, Copy)]
pub struct Header {
    pub width: usize,
    pub height: usize,
}

/// Parse and validate the 14-byte header.
pub fn header(data: &[u8]) -> Option<Header> {
    if data.len() < 14 + 8 || &data[0..4] != b"qoif" {
        return None;
    }
    let width = u32::from_be_bytes([data[4], data[5], data[6], data[7]]) as usize;
    let height = u32::from_be_bytes([data[8], data[9], data[10], data[11]]) as usize;
    let channels = data[12];
    if width == 0 || height == 0 || width.checked_mul(height)? > MAX_PIXELS {
        return None;
    }
    if channels != 3 && channels != 4 {
        return None;
    }
    Some(Header { width, height })
}

/// Decode a whole image into a freshly allocated buffer.
pub fn decode(data: &[u8]) -> Option<(Header, Vec<u32>)> {
    let h = header(data)?;
    let mut out = Vec::new();
    out.try_reserve_exact(h.width * h.height).ok()?;
    out.resize(h.width * h.height, 0);
    decode_into(data, &mut out)?;
    Some((h, out))
}

/// Decode into an existing buffer of exactly `width * height` pixels
/// (used by the intro so no allocation happens per frame).
pub fn decode_into(data: &[u8], out: &mut [u32]) -> Option<Header> {
    let h = header(data)?;
    if out.len() != h.width * h.height {
        return None;
    }

    // Running state, all channels as separate bytes.
    let (mut r, mut g, mut b, mut a) = (0u8, 0u8, 0u8, 255u8);
    let mut index = [0u32; 64]; // packed 0xAARRGGBB, zero-initialised as per spec
    let mut pos = 14usize;
    // The last 8 bytes are the end marker; never read chunk data from them.
    let end = data.len() - 8;
    let mut px = 0usize;
    let total = out.len();

    #[inline(always)]
    fn pack(r: u8, g: u8, b: u8, a: u8) -> u32 {
        (a as u32) << 24 | (r as u32) << 16 | (g as u32) << 8 | b as u32
    }
    #[inline(always)]
    fn hash(r: u8, g: u8, b: u8, a: u8) -> usize {
        (r as usize * 3 + g as usize * 5 + b as usize * 7 + a as usize * 11) % 64
    }

    while px < total {
        if pos >= end {
            // Truncated stream: fill the rest with the current colour.
            let c = pack(r, g, b, a);
            out[px..].fill(c);
            break;
        }
        let b1 = data[pos];
        pos += 1;
        match b1 {
            0xFE => {
                // QOI_OP_RGB
                if pos + 3 > data.len() {
                    return None;
                }
                r = data[pos];
                g = data[pos + 1];
                b = data[pos + 2];
                pos += 3;
            }
            0xFF => {
                // QOI_OP_RGBA
                if pos + 4 > data.len() {
                    return None;
                }
                r = data[pos];
                g = data[pos + 1];
                b = data[pos + 2];
                a = data[pos + 3];
                pos += 4;
            }
            _ => match b1 >> 6 {
                0 => {
                    // QOI_OP_INDEX
                    let c = index[(b1 & 0x3F) as usize];
                    a = (c >> 24) as u8;
                    r = (c >> 16) as u8;
                    g = (c >> 8) as u8;
                    b = c as u8;
                }
                1 => {
                    // QOI_OP_DIFF
                    r = r.wrapping_add(((b1 >> 4) & 3).wrapping_sub(2));
                    g = g.wrapping_add(((b1 >> 2) & 3).wrapping_sub(2));
                    b = b.wrapping_add((b1 & 3).wrapping_sub(2));
                }
                2 => {
                    // QOI_OP_LUMA
                    let b2 = *data.get(pos)?;
                    pos += 1;
                    let vg = (b1 & 0x3F).wrapping_sub(32);
                    r = r.wrapping_add(vg.wrapping_sub(8).wrapping_add(b2 >> 4));
                    g = g.wrapping_add(vg);
                    b = b.wrapping_add(vg.wrapping_sub(8).wrapping_add(b2 & 0x0F));
                }
                _ => {
                    // QOI_OP_RUN (1..=62 repeats of the previous pixel)
                    let run = ((b1 & 0x3F) as usize + 1).min(total - px);
                    let c = pack(r, g, b, a);
                    index[hash(r, g, b, a)] = c; // same as the reference decoder
                    out[px..px + run].fill(c);
                    px += run;
                    continue;
                }
            },
        }
        let c = pack(r, g, b, a);
        index[hash(r, g, b, a)] = c;
        out[px] = c;
        px += 1;
    }
    Some(h)
}
