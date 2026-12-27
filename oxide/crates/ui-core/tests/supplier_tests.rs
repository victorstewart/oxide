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

use std::collections::HashMap;

use oxide_renderer_api::{
   GlyphRun, ImageHandle, Insets, RectF, RectI, RenderEncoder, RuntimeImageUploader, Vertex,
};
use oxide_ui_core::bitmap_text::{BitmapTextAtlas, TextAlign};

const SIDE: usize = 1024;

#[derive(Default)]
struct Screen
{
   next: u32,
   colors: HashMap<u32, Vec<u8>>,
   released: Vec<u32>,
   draws: Vec<(u32, Vec<Vertex>)>,
   groups: Vec<(RectF, usize)>,
}

impl Screen
{
   fn begin(&mut self)
   {
      self.draws.clear();
      self.groups.clear();
   }

   fn atlas(&mut self) -> BitmapTextAtlas
   {
      let mut atlas = BitmapTextAtlas::new().with_sheet_limit(2);
      assert!(!atlas.publish(self));
      assert!(self.colors.is_empty(), "plain text needs no color textures");
      atlas
   }

   fn drawn_color(&self) -> (&[Vertex], &[u8])
   {
      let (handle, vertices) = self.draws.iter().find(|(id, _)| self.colors.contains_key(id)).unwrap();
      let column = (vertices[0].u * SIDE as f32).round() as usize;
      let row = (vertices[0].v * SIDE as f32).round() as usize;
      let start = (row * SIDE + column) * 4;
      (vertices, &self.colors[handle][start..start + 12])
   }

   fn letters(&self) -> Vec<Vertex>
   {
      self.draws.iter().filter(|(id, _)| !self.colors.contains_key(id))
         .flat_map(|(_, vertices)| vertices.iter().copied()).collect()
   }
}

impl RuntimeImageUploader for Screen
{
   fn create_a8(&mut self, _: u32, _: u32, _: &[u8], _: usize) -> ImageHandle
   {
      self.next += 1;
      ImageHandle(self.next)
   }

   fn update_a8(&mut self, _: ImageHandle, _: u32, _: u32, _: u32, _: u32, _: &[u8], _: usize) {}

   fn try_create_rgba8(&mut self, width: u32, height: u32, data: &[u8], stride: usize) -> Option<ImageHandle>
   {
      assert_eq!((width as usize, height as usize, stride), (SIDE, SIDE, SIDE * 4));
      assert_eq!(data.len(), SIDE * stride);
      self.next += 1;
      self.colors.insert(self.next, data.to_vec());
      Some(ImageHandle(self.next))
   }

   fn append_rgba8(&mut self, image: ImageHandle, x: u32, y: u32, w: u32, h: u32, data: &[u8], stride: usize)
   {
      let dest = self.colors.get_mut(&image.0).unwrap();
      for row in 0..h as usize
      {
         let start = ((y as usize + row) * SIDE + x as usize) * 4;
         let len = w as usize * 4;
         dest[start..start + len].copy_from_slice(&data[row * stride..row * stride + len]);
      }
   }

   fn release_rgba8(&mut self, image: ImageHandle)
   {
      assert!(!self.draws.iter().any(|(id, _)| *id == image.0), "the just-recorded frame reads this texture");
      assert!(self.colors.remove(&image.0).is_some(), "released twice");
      self.released.push(image.0);
   }
}

impl RenderEncoder for Screen
{
   fn set_viewport(&mut self, _: RectF) {}
   fn set_clip(&mut self, _: RectI) {}
   fn draw_solid(&mut self, _: &[Vertex], _: Color) {}
   fn draw_image(&mut self, _: ImageHandle, _: RectF, _: RectF) { panic!("expected a mesh"); }
   fn draw_rrect(&mut self, _: RectF, _: [f32; 4], _: Color) {}
   fn draw_nine_slice(&mut self, _: ImageHandle, _: RectF, _: Insets, _: f32) {}
   fn draw_backdrop(&mut self, _: RectF, _: f32, _: Color, _: f32) {}
   fn draw_spinner(&mut self, _: [f32; 2], _: f32, _: f32) {}
   fn draw_glyph_run(&mut self, _: &GlyphRun) { panic!("expected resolved vertices"); }

   fn draw_glyph_run_resolved(&mut self, run: &GlyphRun, vertices: &[Vertex], indices: &[u16])
   {
      assert!(!self.colors.contains_key(&run.atlas.0));
      assert_eq!(indices.len() * 2, vertices.len() * 3);
      self.draws.push((run.atlas.0, vertices.to_vec()));
   }

   fn draw_image_mesh(&mut self, image: ImageHandle, vertices: &[Vertex], indices: &[u16], alpha: f32)
   {
      assert!(self.colors.contains_key(&image.0));
      close(alpha, 0.5);
      assert_eq!(indices.len() * 2, vertices.len() * 3);
      assert!(vertices.iter().all(|v| v.rgba == u32::MAX), "text tint must not recolor emoji");
      self.draws.push((image.0, vertices.to_vec()));
   }

   fn group_text_line(&mut self, bounds: RectF, draws: usize)
   {
      self.groups.push((bounds, draws));
   }
}

#[test]
fn supplied_letters_use_the_a8_sheet_in_visual_order()
{
   let style = style();
   let mut screen = Screen::default();
   let mut atlas = screen.atlas();
   assert!(atlas.draw_text(&mut screen, "אב", 0.0, 0.0, style, 3.0));
   assert!(!atlas.publish(&mut screen));
   assert!(screen.colors.is_empty());
   let letters = screen.letters();
   assert_eq!(letters.len(), 8);
   let (pixels, width, height) = atlas.image();
   for (index, ch) in "בא".chars().enumerate()
   {
      let vertex = letters[index * 4];
      let x = (vertex.u * width as f32).round() as usize;
      let y = (vertex.v * height as f32).round() as usize;
      assert_eq!(pixels[y * width as usize + x], ch as u8);
      close(vertex.x, index as f32 * 8.0);
   }
}

#[test]
fn first_color_glyph_defers_the_whole_line_once_then_preserves_letters_and_alpha()
{
   let style = style();
   let mut screen = Screen::default();
   let mut atlas = screen.atlas();
   assert!(atlas.draw_text(&mut screen, "Word", 0.0, 0.0, style, 3.0));
   assert!(!atlas.publish(&mut screen));
   let reference = screen.letters();
   assert_eq!(reference.len(), 16);
   assert!(screen.colors.is_empty());
   screen.begin();
   let text = "Word🙂Word";
   assert!(!atlas.draw_text(&mut screen, text, 0.0, 0.0, style, 3.0));
   assert!(screen.draws.is_empty() && screen.groups.is_empty());
   assert!(atlas.publish(&mut screen));
   screen.begin();
   assert!(atlas.draw_text(&mut screen, text, 0.0, 0.0, style, 3.0));
   assert!(!atlas.publish(&mut screen));
   let [(bounds, count)] = screen.groups[..] else { panic!("expected one group") };
   assert!(count >= 2);
   assert_eq!(count, screen.draws.len());
   for vertex in screen.draws.iter().flat_map(|(_, vertices)| vertices)
   {
      assert!((bounds.x - 0.001..=bounds.x + bounds.w + 0.001).contains(&vertex.x));
      assert!((bounds.y - 0.001..=bounds.y + bounds.h + 0.001).contains(&vertex.y));
   }
   let (mesh, pixels) = screen.drawn_color();
   assert_eq!(mesh.len(), 4);
   close(mesh[0].x, text_width("Word", style));
   close(mesh[3].x - mesh[0].x, 3.0);
   close(mesh[3].y - mesh[0].y, 2.0);
   assert_eq!(&pixels[..8], &[255, 0, 0, 128, 0, 0, 0, 0]);
   let letters = screen.letters();
   assert_eq!(letters.len(), reference.len() * 2);
   for (word, dx) in letters.chunks_exact(reference.len()).zip([0.0, text_width("Word", style) + 12.0])
   {
      for (actual, expected) in word.iter().zip(&reference)
      {
         close(actual.x, expected.x + dx);
         close(actual.y, expected.y);
         assert_eq!((actual.u, actual.v), (expected.u, expected.v));
      }
   }
}

#[test]
fn recycled_color_pages_keep_drawn_textures_alive_and_revisit_evicted_glyphs()
{
   let style = style();
   let mut screen = Screen::default();
   let mut atlas = screen.atlas();
   for text in ["🚀", "🚁", "🚂", "🚃", "🚄", "🚅", "🚀"]
   {
      let mut shown = false;
      for _ in 0..3
      {
         screen.begin();
         let drawn = atlas.draw_text(&mut screen, text, 0.0, 0.0, style, 3.0);
         let again = atlas.publish(&mut screen);
         assert_eq!(again, !drawn);
         assert!(screen.colors.len() <= 3, "two pages and a retiring texture");
         if drawn
         {
            let (_, pixels) = screen.drawn_color();
            assert_eq!(pixels[8], text.chars().next().unwrap() as u8);
            shown = true;
            break;
         }
      }
      assert!(shown, "failed to show {text}");
   }
   assert!(!screen.released.is_empty(), "must exercise replacement");
}

#[test]
fn adding_another_emoji_appends_straight_alpha_pixels_to_the_same_texture()
{
   let style = style();
   let mut screen = Screen::default();
   let mut atlas = screen.atlas();
   assert!(!atlas.draw_text(&mut screen, "🙂", 0.0, 0.0, style, 3.0));
   assert!(atlas.publish(&mut screen));
   assert!(atlas.draw_text(&mut screen, "🙂", 0.0, 0.0, style, 3.0));
   assert!(!atlas.publish(&mut screen));
   let handle = screen.draws[0].0;
   let saved = screen.drawn_color().1.to_vec();
   screen.begin();
   assert!(atlas.draw_text(&mut screen, "🙃", 0.0, 0.0, style, 3.0));
   assert!(!atlas.publish(&mut screen));
   assert_eq!(screen.draws[0].0, handle);
   let (_, pixels) = screen.drawn_color();
   assert_eq!(&pixels[..8], &[255, 0, 0, 128, 0, 0, 0, 0]);
   assert_ne!(pixels, saved.as_slice());
   screen.begin();
   assert!(atlas.draw_text(&mut screen, "🙂", 0.0, 0.0, style, 3.0));
   assert_eq!(screen.drawn_color().1, saved.as_slice());
}

#[test]
fn platform_breaks_supplement_only_unspaced_scripts()
{
   use oxide_ui_core::bitmap_text::line_breaks;
   let _ = style();
   for word in ["Latin", "Łódź", "Привет", "שלום", "👨‍👩‍👧"]
   {
      assert!(line_breaks(word).is_empty());
   }
   for word in ["ไทย", "ລາວ", "ខ្មែរ", "မြန်မာ", "中文", "日本語"]
   {
      let text = format!("AB{word}{word}CD");
      let breaks = line_breaks(&text);
      assert!(breaks.contains(&(2 + word.len())), "{word}");
      assert!(!breaks.contains(&1) && !breaks.contains(&(text.len() - 1)));
   }
}

#[test]
fn drawn_advance_matches_measurement_and_visual_cursor_extent()
{
   let style = style();
   let mut screen = Screen::default();
   let mut atlas = screen.atlas();
   for text in ["Word", "Café", "אב", "XאבY", "🙂", FAMILY]
   {
      let line = text_line(text, style).unwrap();
      let width = text_width(text, style);
      close(width, text_width_pixel_snapped(text, style));
      close(width, line.width);
      close(line.cursor_x(text.len()), width);
      screen.begin();
      if !atlas.draw_text(&mut screen, text, 0.0, 0.0, style, 3.0)
      {
         assert!(atlas.publish(&mut screen));
         screen.begin();
         assert!(atlas.draw_text(&mut screen, text, 0.0, 0.0, style, 3.0));
      }
      assert!(!atlas.publish(&mut screen));
      let first = screen.draws[0].1[0].x;
      assert_eq!(screen.draws.iter().map(|(_, vertices)| vertices.len()).sum::<usize>(), line.glyphs.len() * 4);
      screen.begin();
      let rect = RectF::new(0.0, 0.0, 200.0, 40.0);
      assert!(atlas.draw_text_aligned(&mut screen, text, rect, TextAlign::Right, style, 3.0));
      close(rect.w - (screen.draws[0].1[0].x - first), width);
      assert!(!atlas.publish(&mut screen));
   }
}

#[test]
fn typing_stops_at_clusters_and_mixed_selections_can_be_disjoint()
{
   let style = style();
   for cluster in [FAMILY, "🇩🇪", "👍🏽", "1️⃣", "é"]
   {
      let line = text_line(cluster, style).unwrap();
      assert!(line.width > 0.0);
      close(line.cursor_x(0), 0.0);
      close(line.cursor_x(cluster.len()), line.width);
      for step in 0..=20
      {
         let byte = line.nearest_byte(line.width * step as f32 / 20.0);
         assert!(byte == 0 || byte == cluster.len(), "split {cluster} at {byte}");
      }
      let boxes = line.boxes(0..cluster.len());
      assert_eq!(boxes.len(), 1);
      close(boxes[0].start, 0.0);
      close(boxes[0].end, line.width);
   }
   let line = text_line("XאבY", style).unwrap();
   let prefix = text_width("X", style);
   close(line.cursor_x(3), prefix + 8.0);
   assert_eq!(line.nearest_byte(prefix + 8.0), 3);
   let mut boxes = line.boxes(0..3);
   boxes.sort_by(|a, b| a.start.total_cmp(&b.start));
   assert_eq!(boxes.len(), 2);
   close(boxes[0].start, 0.0);
   close(boxes[0].end, prefix);
   close(boxes[1].start, prefix + 8.0);
   close(boxes[1].end, prefix + 16.0);
}

#[test]
fn selection_drags_cross_logical_prefixes_in_both_directions()
{
   use oxide_ui_core::text_fields::{single_line_text_selection_index_for_x, TextSelectionDragAnchor};
   let style = style();
   for (text, prefix, index) in [("אב", 0.0, 0), ("XאבY", text_width("X", style), 1)]
   {
      for (distance, before) in [(4.0, index), (12.0, index + 1)]
      {
         for (anchor, expected) in [(TextSelectionDragAnchor::Start, before), (TextSelectionDragAnchor::End, before + 1)]
         {
            let actual = single_line_text_selection_index_for_x(0.0, text, style, prefix + distance, anchor);
            assert_eq!(actual, expected, "{text} {distance}");
         }
      }
   }
}
