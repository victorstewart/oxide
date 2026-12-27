"""Build static fallback faces with fontTools 4.69.1 from the bundled sources."""

from math import radians, tan
from pathlib import Path
from unicodedata import combining, normalize

from fontTools import subset
from fontTools.misc.transform import Transform
from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont
from fontTools.ttLib.scaleUpem import scale_upem
from fontTools.varLib.instancer import instantiateVariableFont

ASSETS = Path(__file__).resolve().parents[1] / "crates/ui-core/assets"


def outline(glyphs, name, pen, transform=Transform()):
    recording = DecomposingRecordingPen(glyphs)
    glyphs[name].draw(recording)
    recording.replay(TransformPen(pen, transform))


def italic_outline(font, original, code, pen):
    name = font.getBestCmap()[code]
    glyphs = font.getGlyphSet()
    # Shear about mid-height so that accents stay over the italic stem.
    slope = tan(radians(-original["post"].italicAngle))
    slant = Transform(yx=slope, dx=-slope * 330)
    text = normalize("NFD", chr(code))
    if len(text) == 1:
        outline(glyphs, name, pen, slant)
        return glyphs[name].width

    base, *marks = font["glyf"][name].components
    # The regular components already use dotless i and j under accents.
    letter = {"dotlessi": "ı", "uni0237": "j"}.get(base.glyphName, text[0])
    source = original.getBestCmap()[ord(letter)]
    if letter == "j":
        # Only the second contour is the stem of the original italic j.
        glyph = original["glyf"][source]
        assert glyph.numberOfContours == 2 and glyph.coordinates[0][1] > 600
        recording = DecomposingRecordingPen(original.getGlyphSet())
        original.getGlyphSet()[source].draw(recording)
        recording.value = recording.value[recording.value.index(("closePath", ())) + 1:]
        recording.replay(pen)
    else:
        outline(original.getGlyphSet(), source, pen)
    width = original["hmtx"][source][0]
    slant = slant.translate((width - glyphs[base.glyphName].width) / 2, 0)
    for mark in marks:
        accent, placement = mark.getComponentInfo()
        outline(glyphs, accent, pen, slant.transform(placement))
    return width


def build(style):
    original = TTFont(ASSETS / f"Asap-{style}.ttf")
    font = TTFont(ASSETS / "Asap-VF.ttf", recalcTimestamp=False)
    weight = 700 if style == "Bold" else 400
    instantiateVariableFont(font, {"wght": weight, "wdth": 100}, inplace=True)
    assert original["head"].unitsPerEm == 1000
    if font["head"].unitsPerEm != 1000:
        scale_upem(font, 1000)

    missing = font.getBestCmap().keys() - original.getBestCmap().keys()
    codes = {code for code in missing if not combining(chr(code))}
    assert len(missing) == 402 and len(codes) == 377
    # Flatten first so the subsetter discards components used only by composites.
    outlines = {}
    glyphs = font.getGlyphSet()
    for code in sorted(codes):
        name = font.getBestCmap()[code]
        pen = TTGlyphPen(None)
        if style == "Italic":
            width = italic_outline(font, original, code, pen)
        else:
            outline(glyphs, name, pen)
            width = glyphs[name].width
        outlines[name] = (pen.glyph(), width)
    for name, (glyph, width) in outlines.items():
        font["glyf"][name] = glyph
        glyph.recalcBounds(font["glyf"])
        font["hmtx"][name] = (width, glyph.xMin)

    options = subset.Options()
    options.hinting = False
    options.drop_tables += ["GDEF", "GPOS", "GSUB", "kern", "STAT"]
    options.name_IDs = [0, 1, 2, 3, 4, 5, 6, 13, 14]
    subsetter = subset.Subsetter(options=options)
    subsetter.populate(unicodes=codes)
    subsetter.subset(font)

    family = "Nametag Letters"
    postscript = f"NametagLetters-{style}"
    names = font["name"]
    copyright = names.getDebugName(0)
    if style == "Italic":
        copyright += "\n" + original["name"].getDebugName(0)
    for key, value in {
        0: copyright, 1: family, 2: style, 3: f"3.002;{postscript}",
        4: f"{family} {style}", 6: postscript,
    }.items():
        names.setName(value, key, 3, 1, 0x409)
    for table, attributes in {
        "hhea": ("ascent", "descent", "lineGap", "caretSlopeRise", "caretSlopeRun"),
        "OS/2": ("sTypoAscender", "sTypoDescender", "sTypoLineGap", "fsSelection"),
        "post": ("italicAngle",),
        "head": ("macStyle",),
    }.items():
        for attribute in attributes:
            setattr(font[table], attribute, getattr(original[table], attribute))

    path = ASSETS / f"ExtraLetters-{style}.ttf"
    font.save(path)
    result = TTFont(path)
    assert result.getBestCmap().keys() == codes
    assert all(not result["glyf"][g].isComposite() for g in result.getGlyphOrder())
    print(f"{path.name}: {len(codes)} characters, {path.stat().st_size} bytes")


if __name__ == "__main__":
    for style in ("Regular", "Bold", "Italic"):
        build(style)
