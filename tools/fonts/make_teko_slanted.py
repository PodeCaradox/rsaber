#!/usr/bin/env python3
"""Creates the Beat Saber like menu fonts of rsaber from the Teko font (SIL Open Font License 1.1,
no reserved font name, see lib/ui/font/OFL-Teko.txt). Needs fontTools.

Beat Saber's TextMeshPro font asset of the menu is "Teko-Medium SDF" (family Teko, style Medium),
texts are italic with the shear of the font asset (italicStyle 22: x += 0.22 * y).

- lib/ui/font/Teko-Medium.ttf: "Teko", static weight 500.
- lib/ui/font/TekoSlanted-Medium.ttf: "Teko Slanted", weight 500, sheared by 0.22.

Both are marked upright (not italic): the software renderer of Slint matches embedded fonts by
family and italic flag, texts with the default (non-italic) style would otherwise fall back to the
first font (Noto Sans). Variable fonts are rendered with their default instance (Light), so static
instances are needed.

Usage: make_teko_slanted.py <Teko[wght].ttf> <output dir>
"""

import os
import sys

from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

WEIGHT = 500
SHEAR = 0.22  # Beat Saber: TMP_FontAsset "Teko-Medium SDF", italicStyle 22.


def strip_variable(font):
    for tag in ("STAT", "fvar", "gvar", "avar", "HVAR", "MVAR"):
        if tag in font:
            del font[tag]


def set_names(font, family, full, ps_name):
    name_table = font["name"]
    for rec in list(name_table.names):
        if rec.nameID in (1, 16):
            name_table.setName(family, rec.nameID, rec.platformID, rec.platEncID, rec.langID)
        elif rec.nameID in (2, 17):
            name_table.setName("Regular", rec.nameID, rec.platformID, rec.platEncID, rec.langID)
        elif rec.nameID == 4:
            name_table.setName(full, rec.nameID, rec.platformID, rec.platEncID, rec.langID)
        elif rec.nameID in (3, 6):
            name_table.setName(ps_name, rec.nameID, rec.platformID, rec.platEncID, rec.langID)
    # Upright: Slint selects embedded fonts by family and italic flag.
    os2 = font["OS/2"]
    os2.fsSelection = (os2.fsSelection | 0x40) & ~0x201  # Regular, not italic/oblique.
    os2.usWeightClass = WEIGHT
    font["head"].macStyle &= ~0x03


def shear(font, k):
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


def main():
    src, out_dir = sys.argv[1], sys.argv[2]

    upright = instancer.instantiateVariableFont(TTFont(src), {"wght": WEIGHT})
    strip_variable(upright)
    set_names(upright, "Teko", "Teko Medium", "Teko-Medium")
    upright.save(os.path.join(out_dir, "Teko-Medium.ttf"))

    slanted = instancer.instantiateVariableFont(TTFont(src), {"wght": WEIGHT})
    strip_variable(slanted)
    shear(slanted, SHEAR)
    set_names(slanted, "Teko Slanted", "Teko Slanted Medium", "TekoSlanted-Medium")
    slanted.save(os.path.join(out_dir, "TekoSlanted-Medium.ttf"))


if __name__ == "__main__":
    main()
