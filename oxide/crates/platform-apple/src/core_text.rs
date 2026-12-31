//! Core Text shapes a whole line. Only glyphs from system fonts need a native bitmap.

use std::ffi::c_void;
use std::ptr::{addr_of, null};
use std::sync::{Mutex, OnceLock};

use oxide_ui_core::bitmap_text::{
   bundled_font_bytes, register_text_supplier, FontFace, GlyphFont, RasterGlyph, TextGlyph, TextSupplier,
};

type Ref = *const c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct Range
{
   start: isize,
   len: isize,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point
{
   x: f64,
   y: f64,
}

#[repr(C)]
struct Rect
{
   origin: Point,
   size: Point,
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C"
{
   static kCFTypeArrayCallBacks: u8;
   static kCFTypeDictionaryKeyCallBacks: u8;
   static kCFTypeDictionaryValueCallBacks: u8;
   fn CFRelease(value: Ref);
   fn CFRetain(value: Ref) -> Ref;
   fn CFEqual(a: Ref, b: Ref) -> u8;
   fn CFArrayCreate(alloc: Ref, values: *const Ref, count: isize, callbacks: Ref) -> Ref;
   fn CFArrayGetCount(array: Ref) -> isize;
   fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
   fn CFNumberCreate(alloc: Ref, kind: isize, value: Ref) -> Ref;
   fn CFDataCreate(alloc: Ref, bytes: *const u8, count: isize) -> Ref;
   fn CFDictionaryCreate(alloc: Ref, keys: *const Ref, values: *const Ref, count: isize, key_ops: Ref, value_ops: Ref) -> Ref;
   fn CFDictionaryGetValue(dict: Ref, key: Ref) -> Ref;
   fn CFStringCreateWithBytes(alloc: Ref, bytes: *const u8, count: isize, encoding: u32, external: u8) -> Ref;
   fn CFAttributedStringCreate(alloc: Ref, string: Ref, attributes: Ref) -> Ref;
   fn CFStringTokenizerCreate(alloc: Ref, string: Ref, range: Range, options: usize, locale: Ref) -> Ref;
   fn CFStringTokenizerAdvanceToNextToken(tokenizer: Ref) -> usize;
   fn CFStringTokenizerGetCurrentTokenRange(tokenizer: Ref) -> Range;
}

#[link(name = "CoreText", kind = "framework")]
extern "C"
{
   static kCTFontCascadeListAttribute: Ref;
   static kCTFontAttributeName: Ref;
   static kCTKernAttributeName: Ref;
   static kCTLigatureAttributeName: Ref;
   fn CTFontManagerCreateFontDescriptorFromData(data: Ref) -> Ref;
   fn CTFontDescriptorCreateCopyWithAttributes(descriptor: Ref, attributes: Ref) -> Ref;
   fn CTFontCreateWithFontDescriptor(descriptor: Ref, size: f64, matrix: Ref) -> Ref;
   fn CTFontCreateCopyWithAttributes(font: Ref, size: f64, matrix: Ref, attributes: Ref) -> Ref;
   fn CTFontCopyPostScriptName(font: Ref) -> Ref;
   fn CTFontGetSymbolicTraits(font: Ref) -> u32;
   fn CTFontGetBoundingRectsForGlyphs(font: Ref, orientation: u32, glyphs: *const u16, bounds: *mut Rect, count: isize) -> Rect;
   fn CTFontDrawGlyphs(font: Ref, glyphs: *const u16, positions: *const Point, count: usize, context: Ref);
   fn CTLineCreateWithAttributedString(string: Ref) -> Ref;
   fn CTLineGetGlyphRuns(line: Ref) -> Ref;
   fn CTLineGetGlyphCount(line: Ref) -> isize;
   fn CTRunGetAttributes(run: Ref) -> Ref;
   fn CTRunGetStatus(run: Ref) -> u32;
   fn CTRunGetGlyphCount(run: Ref) -> isize;
   fn CTRunGetGlyphs(run: Ref, range: Range, glyphs: *mut u16);
   fn CTRunGetPositions(run: Ref, range: Range, positions: *mut Point);
   fn CTRunGetAdvances(run: Ref, range: Range, advances: *mut Point);
   fn CTRunGetStringIndices(run: Ref, range: Range, indices: *mut isize);
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C"
{
   fn CGColorSpaceCreateDeviceRGB() -> Ref;
   fn CGBitmapContextCreate(bytes: *mut u8, width: usize, height: usize, bits: usize, stride: usize, space: Ref, info: u32) -> Ref;
}

struct Owned(Ref);

impl Owned
{
   unsafe fn new(value: Ref) -> Option<Self>
   {
      if value.is_null() { None } else { Some(Self(value)) }
   }
}

impl Drop for Owned
{
   fn drop(&mut self)
   {
      unsafe { CFRelease(self.0) };
   }
}

unsafe fn dictionary<const N: usize>(keys: [Ref; N], values: [Ref; N]) -> Option<Owned>
{
   Owned::new(CFDictionaryCreate(
      null(),
      keys.as_ptr(),
      values.as_ptr(),
      N as isize,
      addr_of!(kCFTypeDictionaryKeyCallBacks).cast(),
      addr_of!(kCFTypeDictionaryValueCallBacks).cast(),
   ))
}

unsafe fn string_and_offsets(text: &str) -> Option<(Owned, Vec<usize>)>
{
   const UTF8: u32 = 0x0800_0100;
   let string = Owned::new(CFStringCreateWithBytes(null(), text.as_ptr(), text.len() as isize, UTF8, 0))?;
   let mut offsets = Vec::with_capacity(text.len() + 1);
   for (byte, ch) in text.char_indices()
   {
      offsets.push(byte);
      if ch.len_utf16() == 2
      {
         offsets.push(byte);
      }
   }
   offsets.push(text.len());
   Some((string, offsets))
}

struct Face
{
   descriptor: Owned,
   primary_name: Owned,
   extra_name: Owned,
}

// Only immutable descriptors, fonts and strings cross threads. Lines and runs stay local.
unsafe impl Send for Face {}
unsafe impl Sync for Face {}

impl Face
{
   fn get(face: FontFace) -> Option<&'static Self>
   {
      static REGULAR: OnceLock<Option<Face>> = OnceLock::new();
      static BOLD: OnceLock<Option<Face>> = OnceLock::new();
      static ITALIC: OnceLock<Option<Face>> = OnceLock::new();
      let slot = match face
      {
         FontFace::Regular => &REGULAR,
         FontFace::Bold => &BOLD,
         FontFace::Italic => &ITALIC,
         FontFace::Custom => return None,
      };
      slot.get_or_init(|| unsafe { Self::create(face) }).as_ref()
   }

   unsafe fn create(face: FontFace) -> Option<Self>
   {
      unsafe fn load(bytes: &[u8]) -> Option<(Owned, Owned)>
      {
         let data = Owned::new(CFDataCreate(null(), bytes.as_ptr(), bytes.len() as isize))?;
         let descriptor = Owned::new(CTFontManagerCreateFontDescriptorFromData(data.0))?;
         let font = Owned::new(CTFontCreateWithFontDescriptor(descriptor.0, 12.0, null()))?;
         let name = Owned::new(CTFontCopyPostScriptName(font.0))?;
         Some((descriptor, name))
      }
      let (primary, primary_name) = load(bundled_font_bytes(face, false))?;
      let (extra, extra_name) = load(bundled_font_bytes(face, true))?;
      let cascade = Owned::new(CFArrayCreate(null(), &extra.0, 1, addr_of!(kCFTypeArrayCallBacks).cast()))?;
      let attributes = dictionary([kCTFontCascadeListAttribute], [cascade.0])?;
      let descriptor = Owned::new(CTFontDescriptorCreateCopyWithAttributes(primary.0, attributes.0))?;
      Some(Self { descriptor, primary_name, extra_name })
   }

   unsafe fn identify(&self, font: Ref) -> Option<GlyphFont>
   {
      let name = Owned::new(CTFontCopyPostScriptName(font))?;
      if CFEqual(name.0, self.primary_name.0) != 0
      {
         return Some(GlyphFont::Primary);
      }
      if CFEqual(name.0, self.extra_name.0) != 0
      {
         return Some(GlyphFont::Extra);
      }
      const COLOR_GLYPHS: u32 = 1 << 13;
      let color = CTFontGetSymbolicTraits(font) & COLOR_GLYPHS != 0;
      let mut fonts = SYSTEM_FONTS.lock().ok()?;
      let id = match fonts.iter().position(|entry| CFEqual(entry.name.0, name.0) != 0)
      {
         Some(index) => index,
         None =>
         {
            let index = fonts.len();
            fonts.push(SystemFont { name, font: Owned::new(CFRetain(font))? });
            index
         }
      };
      Some(GlyphFont::System { id, color })
   }
}

struct SystemFont
{
   name: Owned,
   font: Owned,
}

unsafe impl Send for SystemFont {}

// One entry per distinct system face, independent of text and size. IDs stay
// valid as long as any line or atlas can refer to them.
static SYSTEM_FONTS: Mutex<Vec<SystemFont>> = Mutex::new(Vec::new());

struct CoreText;

impl TextSupplier for CoreText
{
   fn shape(&self, text: &str, face: FontFace, px: f32) -> Option<Vec<TextGlyph>>
   {
      if !px.is_finite() || px <= 0.0
      {
         return None;
      }
      let face = Face::get(face)?;
      unsafe
      {
         let (string, offsets) = string_and_offsets(text)?;
         let font = Owned::new(CTFontCreateWithFontDescriptor(face.descriptor.0, px.into(), null()))?;
         // Match the bundled path's individual advances. Core Text keeps mandatory ligatures.
         const FLOAT32: isize = 5;
         const INT32: isize = 3;
         let kern = Owned::new(CFNumberCreate(null(), FLOAT32, (&0_f32 as *const f32).cast()))?;
         let ligatures = Owned::new(CFNumberCreate(null(), INT32, (&0_i32 as *const i32).cast()))?;
         let attributes = dictionary(
            [kCTFontAttributeName, kCTKernAttributeName, kCTLigatureAttributeName],
            [font.0, kern.0, ligatures.0],
         )?;
         let attributed = Owned::new(CFAttributedStringCreate(null(), string.0, attributes.0))?;
         let line = Owned::new(CTLineCreateWithAttributedString(attributed.0))?;
         let runs = CTLineGetGlyphRuns(line.0);
         if runs.is_null()
         {
            return None;
         }
         let mut output = Vec::with_capacity(CTLineGetGlyphCount(line.0).try_into().ok()?);
         for index in 0..CFArrayGetCount(runs)
         {
            let run = CFArrayGetValueAtIndex(runs, index);
            if run.is_null()
            {
               return None;
            }
            let attrs = CTRunGetAttributes(run);
            if attrs.is_null()
            {
               return None;
            }
            let actual = CFDictionaryGetValue(attrs, kCTFontAttributeName);
            if actual.is_null()
            {
               return None;
            }
            let font = face.identify(actual)?;
            let rtl = CTRunGetStatus(run) & 1 != 0;
            let count = CTRunGetGlyphCount(run);
            const BATCH: usize = 64;
            let mut glyphs = [0; BATCH];
            let mut positions = [Point::default(); BATCH];
            let mut advances = [Point::default(); BATCH];
            let mut indices = [0; BATCH];
            for start in (0..count).step_by(BATCH)
            {
               let len = (count - start).min(BATCH as isize);
               let range = Range { start, len };
               CTRunGetGlyphs(run, range, glyphs.as_mut_ptr());
               CTRunGetPositions(run, range, positions.as_mut_ptr());
               CTRunGetAdvances(run, range, advances.as_mut_ptr());
               CTRunGetStringIndices(run, range, indices.as_mut_ptr());
               for i in 0..len as usize
               {
                  output.push(TextGlyph {
                     font,
                     glyph: glyphs[i],
                     x: positions[i].x as f32,
                     y: -positions[i].y as f32,
                     advance: advances[i].x as f32,
                     byte: *offsets.get(indices[i] as usize)?,
                     rtl,
                  });
               }
            }
         }
         Some(output)
      }
   }

   fn line_breaks(&self, text: &str) -> Vec<usize>
   {
      const LINE_BREAK: usize = 3;
      let mut breaks = Vec::new();
      unsafe
      {
         let Some((string, offsets)) = string_and_offsets(text) else { return breaks };
         let range = Range { start: 0, len: (offsets.len() - 1) as isize };
         let Some(tokens) = Owned::new(CFStringTokenizerCreate(null(), string.0, range, LINE_BREAK, null())) else { return breaks };
         while CFStringTokenizerAdvanceToNextToken(tokens.0) != 0
         {
            let token = CFStringTokenizerGetCurrentTokenRange(tokens.0);
            if let Some(&byte) = offsets.get(token.start.saturating_add(token.len) as usize)
            {
               breaks.push(byte);
            }
         }
      }
      breaks
   }

   fn rasterize(&self, font: usize, glyph: u16, px: f32, color: bool) -> Option<RasterGlyph>
   {
      if !px.is_finite() || px <= 0.0
      {
         return None;
      }
      unsafe
      {
         let base =
         {
            let fonts = SYSTEM_FONTS.lock().ok()?;
            Owned::new(CFRetain(fonts.get(font)?.font.0))?
         };
         let font = Owned::new(CTFontCreateCopyWithAttributes(base.0, px.into(), null(), null()))?;
         const HORIZONTAL: u32 = 1;
         let bounds = CTFontGetBoundingRectsForGlyphs(font.0, HORIZONTAL, &glyph, std::ptr::null_mut(), 1);
         let left = bounds.origin.x.floor();
         let bottom = bounds.origin.y.floor();
         let right = (bounds.origin.x + bounds.size.x).ceil();
         let top = (bounds.origin.y + bounds.size.y).ceil();
         let width = (right - left) as usize;
         let height = (top - bottom) as usize;
         if width == 0 || height == 0
         {
            // Runs can contain spacing glyphs and invisible joins without ink.
            return Some(RasterGlyph { left: 0, top: 0, width: 0, height: 0, pixels: Vec::new() });
         }
         if width > 1022 || height > 1022
         {
            return None;
         }

         const ALPHA_ONLY: u32 = 7;
         const PREMULTIPLIED_LAST: u32 = 1;
         const BYTE_ORDER_32_BIG: u32 = 4 << 12;
         let space = if color { Some(Owned::new(CGColorSpaceCreateDeviceRGB())?) } else { None };
         let info = if color { PREMULTIPLIED_LAST | BYTE_ORDER_32_BIG } else { ALPHA_ONLY };
         let stride = width * if color { 4 } else { 1 };
         let mut pixels = vec![0; stride * height];
         let context = Owned::new(CGBitmapContextCreate(
            pixels.as_mut_ptr(),
            width,
            height,
            8,
            stride,
            space.as_ref().map_or(null(), |space| space.0),
            info,
         ))?;
         let origin = Point { x: -left, y: -bottom };
         CTFontDrawGlyphs(font.0, &glyph, &origin, 1, context.0);
         drop(context);
         Some(RasterGlyph {
            left: left as i32,
            top: -top as i32,
            width: width as u16,
            height: height as u16,
            pixels,
         })
      }
   }
}

/// Install the Apple fallback before creating the first text atlas.
pub fn register_core_text()
{
   let _ = register_text_supplier(&CoreText);
}

#[cfg(test)]
mod tests
{
   use super::*;

   #[test]
   fn native_runs_keep_bundled_faces_and_rasterize_fallbacks()
   {
      let text = "Ağ😀א";
      for face in [FontFace::Regular, FontFace::Bold, FontFace::Italic]
      {
         let line = CoreText.shape(text, face, 16.0).unwrap();
         assert!(line.iter().any(|g| g.byte == 0 && matches!(g.font, GlyphFont::Primary)));
         assert!(line.iter().any(|g| g.byte == 1 && matches!(g.font, GlyphFont::Extra)));
         for (byte, color) in [(3, true), (7, false)]
         {
            let glyph = line.iter().find(|g| g.byte == byte && g.advance > 0.0).unwrap();
            assert_eq!(glyph.rtl, !color);
            let GlyphFont::System { id, color: actual } = glyph.font else { panic!("expected a system font") };
            assert_eq!(actual, color);
            let image = CoreText.rasterize(id, glyph.glyph, 48.0, color).unwrap();
            assert_eq!(image.pixels.len(), image.width as usize * image.height as usize * if color { 4 } else { 1 });
            assert!(image.pixels.iter().any(|&sample| sample != 0));
            if color
            {
               assert!(image.pixels.chunks_exact(4).any(|rgba| rgba[0] > rgba[2] && rgba[0] <= rgba[3]));
            }
         }
      }
   }

   #[test]
   fn multi_scalar_emoji_shape_as_a_single_color_glyph()
   {
      for text in ["👨‍👩‍👧", "🇩🇪", "👍🏽", "1️⃣"]
      {
         let line = CoreText.shape(text, FontFace::Regular, 16.0).unwrap();
         let mut visible = line.iter().filter(|glyph| glyph.advance > 0.0);
         let first = visible.next().unwrap();
         assert!(matches!(first.font, GlyphFont::System { color: true, .. }), "{text}");
         assert!(visible.next().is_none(), "{text}");
      }
   }

   #[test]
   fn line_break_offsets_follow_utf8_boundaries()
   {
      let text = "😀你好世界";
      let breaks = CoreText.line_breaks(text);
      assert!(breaks.contains(&"😀你".len()));
      assert!(breaks.iter().all(|&byte| text.is_char_boundary(byte)));
   }

   #[test]
   fn mixed_text_resolves_and_keeps_embedded_word_spacing()
   {
      use oxide_ui_core::bitmap_text::{text_line, TextStyle};
      register_core_text();
      for face in [FontFace::Regular, FontFace::Bold, FontFace::Italic]
      {
         let style = TextStyle { px: 15.3, face, color: oxide_ui_core::prelude::renderer_api::Color::rgba(1.0, 1.0, 1.0, 1.0) };
         let text = "Word 👨‍👩‍👧 🇩🇪 👍🏽 1️⃣ Привет مرحبا שלום abc สวัสดี 你好 नमस्ते Word";
         let line = text_line(text, style).unwrap();
         let plain = text_line("Word", style).unwrap();
         let mut colors = 0;
         let mut masks = 0;
         for glyph in &line.glyphs
         {
            assert!(text.is_char_boundary(glyph.byte));
            if let GlyphFont::System { id, color } = glyph.font
            {
               let raster = CoreText.rasterize(id, glyph.glyph, 45.9, color).unwrap();
               if raster.pixels.is_empty()
               {
                  assert!(glyph.advance == 0.0 || text[glyph.byte..].starts_with(' '));
                  continue;
               }
               assert_ne!(glyph.glyph, 0, "{face:?} {glyph:?}");
               assert!(raster.pixels.iter().any(|&sample| sample != 0), "{face:?} {glyph:?}");
               if color { colors += 1; }
               else { masks += 1; }
            }
         }
         assert_eq!(colors, 4);
         assert!(masks >= 12);
         for start in [0, line.glyphs.len() - 4]
         {
            for (expected, actual) in plain.glyphs.iter().zip(&line.glyphs[start..])
            {
               assert_eq!(actual.font, GlyphFont::Primary);
               assert_eq!(actual.glyph, expected.glyph);
               assert_eq!(actual.advance, expected.advance);
               assert!((actual.x - line.glyphs[start].x - expected.x).abs() < 0.001);
            }
         }
      }
   }
}
