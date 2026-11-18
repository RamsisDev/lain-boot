"""Minimal reader/renderer for GRUB PF2 bitmap fonts (1-bit glyphs).

PF2 layout: sections of [4-byte tag][u32 BE length][data]. CHIX holds 9-byte entries
(u32 codepoint, u8 flags, u32 absolute offset); each glyph at offset is
u16 w, u16 h, i16 xoff, i16 yoff, i16 advance (all BE) + w*h bits, MSB first, no row padding.
yoff is the distance from the baseline to the bottom of the bitmap (positive = up).
"""
import struct

import numpy as np


class PF2Font:
    def __init__(self, path):
        with open(path, "rb") as f:
            data = f.read()
        self.data = data
        self.props = {}
        self.index = {}
        pos = 0
        while pos + 8 <= len(data):
            tag = data[pos:pos + 4].decode("ascii", "replace")
            (length,) = struct.unpack(">I", data[pos + 4:pos + 8])
            pos += 8
            if tag == "DATA":
                break
            body = data[pos:pos + length]
            if tag == "CHIX":
                for i in range(0, len(body), 9):
                    cp, _flags, off = struct.unpack(">IBI", body[i:i + 9])
                    self.index[cp] = off
            elif tag in ("PTSZ", "MAXW", "MAXH", "ASCE", "DESC"):
                (self.props[tag],) = struct.unpack(">H", body[:2])
            else:
                self.props[tag] = body.rstrip(b"\0").decode("latin-1")
            pos += length
        self.ascent = self.props.get("ASCE", 0)
        self.descent = self.props.get("DESC", 0)
        self._cache = {}

    def glyph(self, ch):
        cp = ord(ch)
        if cp not in self.index:
            cp = ord("?")
        if cp in self._cache:
            return self._cache[cp]
        off = self.index[cp]
        w, h, xoff, yoff, adv = struct.unpack(">HHhhh", self.data[off:off + 10])
        nbytes = (w * h + 7) // 8
        bits = np.unpackbits(np.frombuffer(self.data, np.uint8, nbytes, off + 10))
        bmp = bits[: w * h].reshape(h, w).astype(bool) if w and h else np.zeros((h, w), bool)
        g = (bmp, xoff, yoff, adv)
        self._cache[cp] = g
        return g

    def text_width(self, text):
        return sum(self.glyph(c)[3] for c in text)

    def render_mask(self, text, spacing=0):
        """Return a bool mask (ascent+descent tall) and its width."""
        width = sum(self.glyph(c)[3] + spacing for c in text) - (spacing if text else 0)
        height = self.ascent + self.descent
        mask = np.zeros((height, max(width, 1)), bool)
        x = 0
        for c in text:
            bmp, xoff, yoff, adv = self.glyph(c)
            h, w = bmp.shape
            top = self.ascent - yoff - h
            x0 = x + xoff
            ys, xs = slice(max(top, 0), min(top + h, height)), slice(max(x0, 0), min(x0 + w, mask.shape[1]))
            sub = bmp[ys.start - top: ys.stop - top, xs.start - x0: xs.stop - x0]
            mask[ys, xs] |= sub
            x += adv + spacing
        return mask
