use super::*;
use std::sync::OnceLock;

pub(super) static SUPPLIER: OnceLock<&'static dyn TextSupplier> = OnceLock::new();

/// A tightly packed mask or premultiplied RGBA image, positioned relative to the baseline.
pub struct RasterGlyph
{
   pub left: i32,
   pub top: i32,
   pub width: u16,
   pub height: u16,
   pub pixels: Vec<u8>,
}

pub trait TextSupplier: Send + Sync
{
   /// Visual order in points, with UTF-8 byte offsets into the original input.
   fn shape(&self, text: &str, face: FontFace, px: f32) -> Option<Vec<TextGlyph>>;
   fn rasterize(&self, font: usize, glyph: u16, px: f32, color: bool) -> Option<RasterGlyph>;
   fn line_breaks(&self, text: &str) -> Vec<usize>;
}

pub fn register_text_supplier(supplier: &'static dyn TextSupplier) -> bool
{
   SUPPLIER.set(supplier).is_ok()
}

pub fn bundled_font_bytes(face: FontFace, extra: bool) -> &'static [u8]
{
   match (face, extra)
   {
      (FontFace::Regular, false) => BUNDLED_FONT_REGULAR_BYTES,
      (FontFace::Bold, false) => BUNDLED_FONT_BOLD_BYTES,
      (FontFace::Italic, false) => BUNDLED_FONT_ITALIC_BYTES,
      (FontFace::Regular, true) => include_bytes!("../../assets/ExtraLetters-Regular.ttf"),
      (FontFace::Bold, true) => include_bytes!("../../assets/ExtraLetters-Bold.ttf"),
      (FontFace::Italic, true) => include_bytes!("../../assets/ExtraLetters-Italic.ttf"),
      (FontFace::Custom, _) => &[],
   }
}

pub(super) fn arrange(text: &str, face: FontFace, primary: &Font, px: f32, height: f32) -> Option<TextLine>
{
   let supplier = SUPPLIER.get()?;
   let mut glyphs = Vec::new();
   let mut width = 0.0_f32;
   let mut offset = 0;
   let mut y = 0.0;
   for row in text.split('\n')
   {
      let mut pen = 0.0;
      let mut source_x = 0.0;
      if !row.is_empty()
      {
         let run = supplier.shape(row, face, px)?;
         glyphs.reserve(run.len());
         for mut glyph in run
         {
            let ch = row.get(glyph.byte..)?.chars().next()?;
            let source_advance = glyph.advance;
            let font = match glyph.font
            {
               GlyphFont::Primary => Some(primary),
               GlyphFont::Extra => Some(BUNDLED_FONT_FACES.extra_font(face)),
               GlyphFont::System { .. } => None,
            };
            let advance = if ch == '\u{200b}' || ch.is_ascii_control()
            {
               glyph.glyph = 0;
               0.0
            }
            else if let Some(font) = font
            {
               if glyph.glyph >= font.glyph_count()
               {
                  return None;
               }
               font.metrics_indexed(glyph.glyph, px * SMOOTH_OVERSAMPLE).advance_width.ceil()
            }
            else
            {
               (source_advance * SMOOTH_OVERSAMPLE).ceil()
            };
            // Retain shaping offsets (e.g. marks), snapping only the advances.
            let adjustment = glyph.x - source_x;
            glyph.x = pen / SMOOTH_OVERSAMPLE + if adjustment.abs() < 0.001 { 0.0 } else { adjustment };
            glyph.y += y;
            glyph.advance = advance / SMOOTH_OVERSAMPLE;
            glyph.byte += offset;
            glyphs.push(glyph);
            pen += advance;
            source_x += source_advance;
         }
      }
      let end = pen / SMOOTH_OVERSAMPLE;
      width = width.max(end);
      offset += row.len();
      if offset < text.len()
      {
         glyphs.push(TextGlyph
         {
            font: GlyphFont::Primary, glyph: 0, x: end, y, advance: 0.0, byte: offset, rtl: false,
         });
         offset += 1;
         y += height / SMOOTH_OVERSAMPLE;
      }
   }
   let cursors = cursor::cursor_places(text, &glyphs, width);
   Some(TextLine { glyphs, width, cursors })
}

fn uses_word_breaks(ch: char) -> bool
{
   matches!(ch as u32,
      0x0e00..=0x0eff | 0x1000..=0x109f | 0x1780..=0x17ff | 0x19e0..=0x19ff |
      0x3000..=0x30ff | 0x31f0..=0x31ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff |
      0xa9e0..=0xa9ff | 0xaa60..=0xaa7f | 0xf900..=0xfaff | 0xff61..=0xff9f |
      0x1aff0..=0x1b16f | 0x20000..=0x323af)
}

/// Extra break opportunities for scripts where spaces alone do not delimit words.
/// The wrapper still validates these against the original grapheme boundaries.
pub fn line_breaks(text: &str) -> Vec<usize>
{
   let Some(supplier) = SUPPLIER.get() else { return Vec::new() };
   if text.is_ascii() || !text.chars().any(uses_word_breaks)
   {
      return Vec::new();
   }
   let mut breaks = supplier.line_breaks(text);
   breaks.retain(|&byte|
   {
      byte != 0 && byte < text.len() && text.is_char_boundary(byte)
         && (text[..byte].chars().next_back().is_some_and(uses_word_breaks)
            || text[byte..].chars().next().is_some_and(uses_word_breaks))
   });
   breaks
}
