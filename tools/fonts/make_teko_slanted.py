#!/usr/bin/env python3
"""Creates "Teko Slanted" (lib/ui/font/TekoSlanted-SemiBold.ttf), a synthetic oblique of the
Teko font (SIL Open Font License 1.1, no reserved font name) at weight 600, for the slanted
texts of the Beat Saber like menu. Needs fontTools.

Usage: make_teko_slanted.py <Teko[wght].ttf> <output.ttf>
"""

import math
import sys

from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

SLANT_DEG = 12.0
FAMILY = "Teko Slanted"


def main():
    src, dst = sys.argv[1], sys.argv[2]
    font = instancer.instantiateVariableFont(TTFont(src), {"wght": 600})
    k = math.tan(math.radians(SLANT_DEG))

    glyf = font["glyf"]
    for name in font.getGlyphOrder():
        glyph = glyf[name]
        if glyph.isComposite():
            for comp in glyph.components:
                comp.x = round(comp.x + k * comp.y)
        elif glyph.numberOfContours > 0:
            coords = glyph.coordinates
            for i in range(len(coords)):
                x, y = coords[i]
                coords[i] = (round(x + k * y), y)
        if hasattr(glyph, "program"):
            glyph.program.fromBytecode(b"")

    for name in font.getGlyphOrder():
        glyf[name].recalcBounds(glyf)
        width, _ = font["hmtx"][name]
        font["hmtx"][name] = (width, getattr(glyf[name], "xMin", 0))

    # No hinting (the outlines changed).
    for tag in ("fpgm", "prep", "cvt ", "hdmx", "LTSH", "VDMX"):
        if tag in font:
            del font[tag]

    font["post"].italicAngle = -SLANT_DEG
    font["hhea"].caretSlopeRise = 1000
    font["hhea"].caretSlopeRun = round(1000 * k)
    # Marked as an upright regular face (weight 400): the font matching of the UI (Slint, which
    # asks for normal style and weight) then always takes it, the slant is in the outlines.
    font["head"].macStyle &= ~0x03
    os2 = font["OS/2"]
    os2.usWeightClass = 400
    os2.fsSelection = (os2.fsSelection & ~0x21) | 0x40  # Regular, not italic/bold.

    name_table = font["name"]
    for rec in list(name_table.names):
        if rec.nameID in (1, 16):
            name_table.setName(FAMILY, rec.nameID, rec.platformID, rec.platEncID, rec.langID)
        elif rec.nameID in (2, 17):
            name_table.setName("Regular", rec.nameID, rec.platformID, rec.platEncID, rec.langID)
        elif rec.nameID == 4:
            name_table.setName(FAMILY, rec.nameID, rec.platformID, rec.platEncID, rec.langID)
        elif rec.nameID == 6:
            name_table.setName("TekoSlanted-SemiBold", rec.nameID, rec.platformID, rec.platEncID, rec.langID)
        elif rec.nameID == 3:
            name_table.setName("TekoSlanted-SemiBold", rec.nameID, rec.platformID, rec.platEncID, rec.langID)
    # Remove names of the variable font (STAT/fvar instances).
    for tag in ("STAT",):
        if tag in font:
            del font[tag]

    font.save(dst)


if __name__ == "__main__":
    main()
