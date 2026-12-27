use std::sync::{Arc, OnceLock};

use fontdue::{Font, FontSettings};
use oxide_renderer_api::Color;
use oxide_ui_core::bitmap_text::{
   bundled_font_bytes, register_text_supplier, text_line, text_width, text_width_pixel_snapped,
   FontFace, GlyphFont, RasterGlyph, TextGlyph, TextStyle, TextSupplier,
};
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

const A8: usize = 100;
const RGBA: usize = 101;
const FAMILY: &str = "👨‍👩‍👧";
const OVERSAMPLE: f32 = 3.0;

struct Supplier;

fn style() -> TextStyle
{
   static REGISTERED: OnceLock<()> = OnceLock::new();
   REGISTERED.get_or_init(|| assert!(register_text_supplier(&Supplier)));
   TextStyle::new(16.0, Color::rgba(0.0, 1.0, 0.0, 0.5))
}

fn close(actual: f32, expected: f32)
{
   assert!((actual - expected).abs() < 0.001, "{actual} != {expected}");
}

impl TextSupplier for Supplier
{
   fn shape(&self, text: &str, face: FontFace, px: f32) -> Option<Vec<TextGlyph>>
   {
      assert!(!matches!(text, "Word" | "Café" | "Łódź" | "Café"), "covered line reached the supplier");
      let load = |extra| Font::from_bytes(bundled_font_bytes(face, extra), FontSettings::default()).unwrap();
      let primary = load(false);
      let extra = load(true);
      let mut glyphs = Vec::new();
      for (byte, cluster) in text.grapheme_indices(true)
      {
         let ch = cluster.nfc().next()?;
         let rtl = ('א'..='ת').contains(&ch);
         let color = ch as u32 >= 0x1f000 || cluster.ends_with('\u{20e3}');
         let (font, glyph, advance) = if color || rtl
         {
            let id = if color { RGBA } else { A8 };
            (GlyphFont::System { id, color }, ch as u16, if color { 12.0 } else { 8.0 })
         }
         else
         {
            let (font, source) = if primary.lookup_glyph_index(ch) != 0
            {
               (GlyphFont::Primary, &primary)
            }
            else
            {
               (GlyphFont::Extra, &extra)
            };
            let glyph = source.lookup_glyph_index(ch);
            assert_ne!(glyph, 0, "unsupported fixture character {ch}");
            let width = source.metrics_indexed(glyph, px * OVERSAMPLE).advance_width;
            (font, glyph, width.ceil() / OVERSAMPLE)
         };
         glyphs.push(TextGlyph { font, glyph, x: 0.0, y: 0.0, advance, byte, rtl });
      }
      let mut start = 0;
      let mut pen = 0.0;
      while start < glyphs.len()
      {
         let rtl = glyphs[start].rtl;
         let mut end = start + 1;
         while end < glyphs.len() && glyphs[end].rtl == rtl
         {
            end += 1;
         }
         if rtl
         {
            glyphs[start..end].reverse();
         }
         for glyph in &mut glyphs[start..end]
         {
            glyph.x = pen;
            pen += glyph.advance;
         }
         start = end;
      }
      Some(glyphs)
   }

   fn rasterize(&self, font: usize, glyph: u16, px: f32, color: bool) -> Option<RasterGlyph>
   {
      close(px, 16.0 * OVERSAMPLE);
      assert_eq!(font, if color { RGBA } else { A8 });
      // Each rocket occupies a page by itself, to exercise recycling with a few draws.
      let large = ('🚀' as u32 as u16 ..= '🚅' as u32 as u16).contains(&glyph);
      let (width, height) = if large { (600_u16, 600_u16) } else { (9, 6) };
      let area = usize::from(width) * usize::from(height);
      let pixels = if color
      {
         let mut rgba = [128, 0, 0, 128].repeat(area);
         rgba[4..8].copy_from_slice(&[0, 0, 0, 0]);
         rgba[8..12].copy_from_slice(&[glyph as u8, 0, 0, 255]);
         rgba
      }
      else
      {
         vec![glyph as u8; area]
      };
      Some(RasterGlyph { left: 0, top: 6, width, height, pixels })
   }

   fn line_breaks(&self, text: &str) -> Vec<usize>
   {
      text.grapheme_indices(true).skip(1).map(|(byte, _)| byte).collect()
   }
}

#[test]
fn covered_lines_bypass_the_supplier_and_fallback_runs_keep_source_bytes()
{
   let style = style();
   assert!(!register_text_supplier(&Supplier));
   for text in ["Word", "Café", "Łódź", "Café"]
   {
      let line = text_line(text, style).unwrap();
      assert!(line.width > 0.0);
      assert!(line.glyphs.iter().all(|g| matches!(g.font, GlyphFont::Primary | GlyphFont::Extra)));
   }
   let text = "Xאב🙂";
   let line = text_line(text, style).unwrap();
   assert_eq!(line.glyphs.iter().map(|g| (g.byte, g.rtl)).collect::<Vec<_>>(),
      [(0, false), (3, true), (1, true), (5, false)]);
   assert!(matches!(line.glyphs[0].font, GlyphFont::Primary));
   assert!(matches!(line.glyphs[1].font, GlyphFont::System { id: A8, color: false }));
   assert!(matches!(line.glyphs[3].font, GlyphFont::System { id: RGBA, color: true }));
   close(line.width, text_width("X", style) + 28.0);
   close(line.width, text_width_pixel_snapped(text, style));
   assert!(Arc::ptr_eq(&line, &text_line(text, style).unwrap()));
   assert_eq!(text_line(FAMILY, style).unwrap().glyphs.len(), 1);
}
