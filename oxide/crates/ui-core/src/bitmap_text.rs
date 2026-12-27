//! Deterministic atlas text for UI overlays and fallback labels.
//!
//! Rendering is explicitly context-owned: callers upload the A8 sheets and text
//! emits `GlyphRun` commands. The old per-alpha-run solid renderer is retained
//! only by tests as a reference.

use crate::elements::{publish_atlas_pages, ImageUploader, TextGpuPage};

use fontdue::{Font, FontSettings};
use once_cell::sync::{Lazy, OnceCell};
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};
use unicode_segmentation::UnicodeSegmentation;
use oxide_renderer_api::{
    Color, GlyphRun, ImageHandle, IndexSpan, RectF, RenderEncoder, RuntimeImageUploader, Vertex,
    VertexSpan,
};
use std::fs;
use std::sync::Mutex;

const SMOOTH_MIN_PX: f32 = 4.0;
const SMOOTH_OVERSAMPLE: f32 = 3.0;
const SMOOTH_TEXT_WIDTH_CACHE_MAX: usize = 4096;
const BITMAP_TEXT_ATLAS_WIDTH: u32 = 1024;
const BITMAP_TEXT_ATLAS_HEIGHT: u32 = 1024;
/// A sheet with less free height than this is followed by a fresh one ahead of need.
const SPARE_SHEET_ROWS: u32 = 256;
const BUNDLED_FONT_REGULAR_BYTES: &[u8] = include_bytes!("../assets/Asap-Regular.ttf");
const BUNDLED_FONT_BOLD_BYTES: &[u8] = include_bytes!("../assets/Asap-Bold.ttf");
const BUNDLED_FONT_ITALIC_BYTES: &[u8] = include_bytes!("../assets/Asap-Italic.ttf");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontFace {
    Regular,
    Bold,
    Italic,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct TextWidthKey {
    face: FontFace,
    px_tenths: u16,
    pixel_snapped: bool,
}

/// Smooth widths grouped by style so a hit borrows the text instead of allocating a key.
#[derive(Default)]
struct SmoothTextWidthCache {
    styles: oxide_text::FastHashMap<TextWidthKey, oxide_text::FastHashMap<String, f32>>,
    len: usize,
}

impl SmoothTextWidthCache {
    fn get(&self, key: TextWidthKey, text: &str) -> Option<f32> {
        self.styles.get(&key)?.get(text).copied()
    }

    fn insert(&mut self, key: TextWidthKey, text: &str, width: f32) {
        if self.len >= SMOOTH_TEXT_WIDTH_CACHE_MAX {
            self.styles.clear();
            self.len = 0;
        }
        if self.styles.entry(key).or_default().insert(text.to_owned(), width).is_none() {
            self.len += 1;
        }
    }
}

fn raster_px_tenths(px: f32) -> Option<u16> {
    (px.is_finite() && px > 0.0).then(|| (px * 10.0).round().clamp(1.0, u16::MAX as f32) as u16)
}

impl TextWidthKey {
    fn new(style: TextStyle, pixel_snapped: bool) -> Option<Self> {
        let px_tenths = raster_px_tenths(style.px)?;
        Some(Self { face: style.face, px_tenths, pixel_snapped })
    }
}

struct BundledFontFaces {
    regular: Option<Font>,
    bold: Option<Font>,
    italic: Option<Font>,
   extra: [OnceCell<Font>; 3],
}

impl BundledFontFaces {
    fn new() -> Self {
        let (regular, bold, italic) = load_host_fonts();
        Self { regular, bold, italic, extra: Default::default() }
    }

    fn font_for_face(&self, face: FontFace) -> Option<&Font> {
        match face {
            FontFace::Regular => self.regular.as_ref(),
            FontFace::Bold => self.bold.as_ref().or(self.regular.as_ref()),
            FontFace::Italic => self.italic.as_ref().or(self.regular.as_ref()),
            FontFace::Custom => None,
        }
    }

   fn lookup<'a>(&'a self, primary: &'a Font, face: FontFace, ch: char) -> (usize, &'a Font, u16)
   {
      if face != FontFace::Custom && !ch.is_ascii() && is_combining_mark(ch)
      {
         return (face as usize, primary, 0);
      }
      let index = primary.lookup_glyph_index(ch);
      if index != 0 || face == FontFace::Custom || ch.is_ascii_control()
      {
         return (face as usize, primary, index);
      }
      let font = self.extra[face as usize].get_or_init(||
      {
         let bytes: &[u8] = match face
         {
            FontFace::Regular => include_bytes!("../assets/ExtraLetters-Regular.ttf"),
            FontFace::Bold => include_bytes!("../assets/ExtraLetters-Bold.ttf"),
            FontFace::Italic => include_bytes!("../assets/ExtraLetters-Italic.ttf"),
            FontFace::Custom => unreachable!(),
         };
         load_bundled_font(bytes).expect("valid bundled extra letters")
      });
      let index = font.lookup_glyph_index(ch);
      if index == 0
      {
         return (face as usize, primary, 0);
      }
      (FontFace::Custom as usize + 1 + face as usize, font, index)
   }
}

/// Keep byte positions in the input even when a decomposed letter becomes a single glyph.
/// A cluster that still has marks must remain identifiable as requiring external shaping.
fn letter_indices(text: &str) -> impl Iterator<Item = (usize, char)> + '_
{
   let compose = !text.is_ascii() && text.chars().any(is_combining_mark);
   let mut cluster_end = 0;
   let mut composed_cluster = false;
   text.char_indices().filter_map(move |(index, ch)|
   {
      if !compose
      {
         return Some((index, ch));
      }
      if index < cluster_end
      {
         return (!composed_cluster).then_some((index, ch));
      }
      let cluster = text[index..].graphemes(true).next()?;
      cluster_end = index + cluster.len();
      composed_cluster = false;
      if cluster.len() > ch.len_utf8() && cluster.chars().any(is_combining_mark)
      {
         let mut composed = cluster.nfc();
         let first = composed.next()?;
         if composed.next().is_none()
         {
            composed_cluster = true;
            return Some((index, first));
         }
      }
      Some((index, ch))
   })
}

struct AtlasFontFaces {
   bundled: &'static BundledFontFaces,
   custom: Option<Box<Font>>,
}

impl AtlasFontFaces
{
   fn font_for_face(&self, face: FontFace) -> Option<&Font>
   {
      match face
      {
         FontFace::Custom => self.custom.as_deref(),
         _ => self.bundled.font_for_face(face),
      }
   }
}

static BUNDLED_FONT_FACES: Lazy<BundledFontFaces> = Lazy::new(BundledFontFaces::new);
static SMOOTH_TEXT_WIDTHS: Lazy<Mutex<SmoothTextWidthCache>> =
    Lazy::new(|| Mutex::new(SmoothTextWidthCache::default()));

fn load_host_fonts() -> (Option<Font>, Option<Font>, Option<Font>) {
    let regular = load_bundled_font(BUNDLED_FONT_REGULAR_BYTES)
        .or_else(|| load_font_from_env("OXIDE_UI_TEXT_FONT_REGULAR_PATH"))
        .or_else(|| load_font_from_env("OXIDE_UI_TEXT_FONT_PATH"))
        .or_else(load_system_font);
    let bold = load_bundled_font(BUNDLED_FONT_BOLD_BYTES)
        .or_else(|| load_font_from_env("OXIDE_UI_TEXT_FONT_BOLD_PATH"))
        .or_else(|| load_font_from_env("OXIDE_UI_TEXT_FONT_PATH"))
        .or_else(load_system_font);
    let italic = load_bundled_font(BUNDLED_FONT_ITALIC_BYTES)
        .or_else(|| load_font_from_env("OXIDE_UI_TEXT_FONT_ITALIC_PATH"))
        .or_else(|| load_font_from_env("OXIDE_UI_TEXT_FONT_PATH"))
        .or_else(load_system_font);
    (regular, bold, italic)
}

fn load_bundled_font(bytes: &[u8]) -> Option<Font> {
    Font::from_bytes(bytes, FontSettings::default()).ok()
}

fn load_font_from_env(key: &str) -> Option<Font> {
    let path = std::env::var(key)
        .ok()
        .map(|path| path.trim().to_owned())
        .filter(|path| !path.is_empty())?;
    load_font_from_path(path.as_str())
}

fn load_system_font() -> Option<Font> {
    let candidates = [
        "/System/Library/Fonts/SFNS.ttf",
        "/System/Library/Fonts/SFNSRounded.ttf",
        "/System/Library/Fonts/NewYork.ttf",
        "/System/Library/Fonts/Geneva.ttf",
        "/System/Library/Fonts/Monaco.ttf",
    ];
    for path in candidates {
        if let Some(font) = load_font_from_path(path) {
            return Some(font);
        }
    }
    None
}

fn load_font_from_path(path: &str) -> Option<Font> {
    let bytes = fs::read(path).ok()?;
    Font::from_bytes(bytes, FontSettings::default()).ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    pub px: f32,
    pub color: Color,
    pub face: FontFace,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextSpan<'a> {
    pub text: &'a str,
    pub style: TextStyle,
    pub y_offset: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BitmapTextAtlasDirtyRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// The quads of one line that lie on one sheet.
#[derive(Default)]
struct SheetQuads
{
   sheet: u32,
   vertices: Vec<Vertex>,
   indices: Vec<u16>,
}

pub struct BitmapTextAtlas {
    sheets: oxide_text::PagedAtlas,
    gpu_sheets: Vec<TextGpuPage>,
    /// Textures of emptied sheets. The frame just drawn may still use them.
    replaced: Vec<ImageHandle>,
    retired_scratch: Vec<(ImageHandle, u32)>,
    /// A line was left out since the last `publish`, and whether because no sheet had room.
    missed: bool,
    starved: bool,
    retries: usize,
    revision: u64,
    smooth: AtlasFontFaces,
    scratch: Vec<SheetQuads>,
}

/// Uploads sheets, and keeps the texture of an emptied one until the next `publish`.
struct SheetUploads<'a>
{
   uploader: &'a mut dyn RuntimeImageUploader,
   replaced: &'a mut Vec<ImageHandle>,
}

impl ImageUploader for SheetUploads<'_>
{
   fn create_a8(&mut self, w: u32, h: u32, data: &[u8], row_bytes: usize) -> ImageHandle
   {
      self.uploader.create_a8(w, h, data, row_bytes)
   }

   fn update_a8(&mut self, handle: ImageHandle, x: u32, y: u32, w: u32, h: u32, data: &[u8], row_bytes: usize)
   {
      self.uploader.update_a8(handle, x, y, w, h, data, row_bytes);
   }

   fn append_a8(&mut self, handle: ImageHandle, x: u32, y: u32, w: u32, h: u32, data: &[u8], row_bytes: usize)
   {
      self.uploader.append_a8(handle, x, y, w, h, data, row_bytes);
   }

   fn release_a8(&mut self, handle: ImageHandle)
   {
      self.replaced.push(handle);
   }
}

impl<'a> TextSpan<'a> {
    #[must_use]
    pub fn new(text: &'a str, style: TextStyle) -> Self {
        Self { text, style, y_offset: 0.0 }
    }

    #[must_use]
    pub fn with_y_offset(mut self, y_offset: f32) -> Self {
        self.y_offset = y_offset;
        self
    }
}

impl TextStyle {
    #[must_use]
    pub fn new(px: f32, color: Color) -> Self {
        Self { px, color, face: FontFace::Regular }
    }

    #[must_use]
    pub fn with_face(mut self, face: FontFace) -> Self {
        self.face = face;
        self
    }

    #[must_use]
    pub fn bold(self) -> Self {
        self.with_face(FontFace::Bold)
    }

    #[must_use]
    pub fn italic(self) -> Self {
        self.with_face(FontFace::Italic)
    }

    #[must_use]
    pub fn regular(self) -> Self {
        self.with_face(FontFace::Regular)
    }

   #[must_use]
   pub fn custom(self) -> Self
   {
      self.with_face(FontFace::Custom)
   }
}

impl Default for BitmapTextAtlas {
    fn default() -> Self {
        Self::new()
    }
}

impl BitmapTextAtlas {
    #[must_use]
    pub fn new() -> Self {
        Self::new_with_custom_font(None)
    }

   #[must_use]
   pub fn new_with_custom_font_bytes(custom_font_bytes: &[u8]) -> Self
   {
      Self::try_new_with_custom_font_bytes(custom_font_bytes)
         .expect("valid custom bitmap text font")
   }

   pub fn try_new_with_custom_font_bytes(custom_font_bytes: &[u8]) -> Result<Self, &'static str>
   {
      let custom = Font::from_bytes(custom_font_bytes, FontSettings::default())?;
      Ok(Self::new_with_custom_font(Some(Box::new(custom))))
   }

   fn new_with_custom_font(custom: Option<Box<Font>>) -> Self
   {
      Self {
         sheets: oxide_text::PagedAtlas::new(BITMAP_TEXT_ATLAS_WIDTH, BITMAP_TEXT_ATLAS_HEIGHT, 1),
         gpu_sheets: Vec::new(),
         replaced: Vec::new(),
         retired_scratch: Vec::new(),
         missed: false,
         starved: false,
         retries: 0,
         revision: 0,
         smooth: AtlasFontFaces { bundled: Lazy::force(&BUNDLED_FONT_FACES), custom },
         scratch: Vec::new(),
      }
   }

   /// Lets the atlas grow to `limit` sheets and replace full ones. Its owner calls
   /// `publish` after every frame instead of uploading `image` itself.
   #[must_use]
   pub fn with_sheet_limit(mut self, limit: usize) -> Self
   {
      self.sheets = oxide_text::PagedAtlas::new(BITMAP_TEXT_ATLAS_WIDTH, BITMAP_TEXT_ATLAS_HEIGHT, limit);
      self.gpu_sheets.clear();
      self
   }

   /// Brings the sheets' textures up to date, after a frame was drawn and before it is
   /// submitted. Returns whether a line was left out that the next frame can draw.
   pub fn publish(&mut self, uploader: &mut dyn RuntimeImageUploader) -> bool
   {
      for handle in self.replaced.drain(..)
      {
         uploader.release_a8(handle);
      }
      let mut uploads = SheetUploads { uploader, replaced: &mut self.replaced };
      if self.starved
      {
         // Forced eviction can clear a pinned sheet. Upload the glyphs this frame
         // already drew from it before replacing its texture for the next frame.
         publish_atlas_pages(&mut self.sheets, &mut self.gpu_sheets, &mut self.retired_scratch, &mut uploads, true);
         self.sheets.evict_coldest_page();
      }
      else if self.sheets.max_pages() > 1
      {
         self.sheets.reserve_rows(SPARE_SHEET_ROWS);
      }
      publish_atlas_pages(&mut self.sheets, &mut self.gpu_sheets, &mut self.retired_scratch, &mut uploads, true);
      self.sheets.begin_frame();
      // Text that needs more than all sheets together must not draw frames forever.
      self.retries = if self.missed { self.retries + 1 } else { 0 };
      let again = self.missed && self.retries <= self.sheets.max_pages();
      self.missed = false;
      self.starved = false;
      again
   }

    /// The first sheet, for owners that keep a single one.
    #[must_use]
    pub fn image(&self) -> (&[u8], u32, u32) {
        self.sheets.page_image(0).map_or((&[], 0, 0), |(_, _, data, width, height, _)| (data, width, height))
    }

    #[must_use]
    pub fn dirty_rect(&self) -> Option<BitmapTextAtlasDirtyRect> {
        let (.., dirty) = self.sheets.page_image(0)?;
        dirty.map(|rect| BitmapTextAtlasDirtyRect { x: rect.x, y: rect.y, w: rect.w, h: rect.h })
    }

    pub fn clear_dirty(&mut self) {
        self.sheets.clear_dirty();
    }

   /// Discard cached glyph rasters while retaining fonts, storage, and the image handle.
   /// Call only between frames: existing glyph UVs become invalid, and the full
   /// atlas must be uploaded after recording replacement text and before drawing it.
   pub fn clear_rasters(&mut self)
   {
      self.sheets.reset();
      if let Some(handle) = self.handle().filter(|_| self.sheets.max_pages() == 1)
      {
         self.set_handle(handle);
      }
      self.revision = self.revision.wrapping_add(1);
   }

    #[must_use]
    pub fn handle(&self) -> Option<ImageHandle> {
        self.gpu_sheets.first().map(|sheet| sheet.handle)
    }

    pub fn set_handle(&mut self, handle: ImageHandle) {
        let Some((id, generation, ..)) = self.sheets.page_image(0) else {
            return;
        };
        self.gpu_sheets.retain(|sheet| sheet.id != id);
        self.gpu_sheets.insert(0, TextGpuPage { id, generation, handle, pristine: false });
    }

    #[must_use]
    pub fn atlas_revision(&self) -> u64 {
        self.revision
    }

    pub fn draw_text(
        &mut self,
        encoder: &mut dyn RenderEncoder,
        text: &str,
        x: f32,
        y: f32,
        style: TextStyle,
        _device_scale: f32,
    ) -> bool {
        self.draw_text_scaled(encoder, text, x, y, style, 1.0)
    }

    /// Draws the glyphs of `style` shrunk or grown by `scale` from `x`, `y`, so that text
    /// that changes size smoothly needs no glyphs of its own at every size.
    pub fn draw_text_scaled(
        &mut self,
        encoder: &mut dyn RenderEncoder,
        text: &str,
        x: f32,
        y: f32,
        style: TextStyle,
        scale: f32,
    ) -> bool {
        if text.is_empty() || style.px <= 0.0 || style.color.a <= 0.0 || scale <= 0.0 {
            return true;
        }
        if style.px < SMOOTH_MIN_PX {
            return false;
        }
        if self.gpu_sheets.is_empty() {
            self.missed = true;
            return false;
        }
        let Some(font) = self.smooth.font_for_face(style.face) else {
            return false;
        };
        let scaled_px = style.px * SMOOTH_OVERSAMPLE;
        let Some(px_tenths) = raster_px_tenths(scaled_px) else {
            return false;
        };
      // Match fontdue's positive-Y-down layout, keeping the original baseline across faces.
      let line = font.horizontal_line_metrics(scaled_px);
      let mut baseline = (y * SMOOTH_OVERSAMPLE).round() + line.map_or(0.0, |m| m.ascent.ceil());
      let mut pen = 0.0_f32;
      let mut used = 0;
      for (_, ch) in letter_indices(text)
      {
         if ch == '\n'
         {
            pen = 0.0;
            baseline += line.map_or(0.0, |m| m.new_line_size.ceil());
            continue;
         }
         if ch.is_ascii_control()
         {
            continue;
         }
         let (face, font, glyph_index) = self.smooth.bundled.lookup(font, style.face, ch);
         let metrics = font.metrics_indexed(glyph_index, scaled_px);
         let left = (x * SMOOTH_OVERSAMPLE).round() + (pen + metrics.bounds.xmin).floor();
         let top = baseline + (-metrics.bounds.height - metrics.bounds.ymin).floor();
         pen += metrics.advance_width.ceil();
            let slot = self.sheets.slot(face, glyph_index, px_tenths).or_else(|| {
                let (metrics, bitmap) = font.rasterize_indexed(glyph_index, scaled_px);
                self.revision = self.revision.wrapping_add(u64::from(metrics.width != 0));
                self.sheets.insert_slot(face, glyph_index, px_tenths, metrics.width as u16, metrics.height as u16, &bitmap)
            });
            let Some(slot) = slot else {
                self.missed = true;
                self.starved = true;
                return false;
            };
            if slot.w == 0 || slot.h == 0 {
                continue;
            }
            let quads = sheet_quads(&mut self.scratch, &mut used, slot.page);
            if !quads.push(slot, [left, top], [x, y], scale) {
                return false;
            }
        }
        self.emit(encoder, used, style.color)
    }

   /// Draws the collected quads, or none of them if a sheet has no texture yet.
   fn emit(&mut self, encoder: &mut dyn RenderEncoder, used: usize, color: Color) -> bool
   {
      let lines = &self.scratch[.. used];
      if lines.iter().any(|quads| self.sheet_texture(quads.sheet).is_none())
      {
         self.missed = true;
         return false;
      }
      if used > 1
      {
         encoder.group_text_line(quads_bounds(lines), used);
      }
      for quads in lines
      {
         let run = GlyphRun {
            atlas: self.sheet_texture(quads.sheet).unwrap_or(ImageHandle(0)),
            atlas_revision: self.revision,
            vb: VertexSpan { offset: 0, len: quads.vertices.len() as u32 },
            ib: IndexSpan { offset: 0, len: quads.indices.len() as u32 },
            sdf: false,
            color,
         };
         encoder.draw_glyph_run_resolved(&run, &quads.vertices, &quads.indices);
      }
      true
   }

   /// The texture that holds what the sheet holds now, not what it held before it was emptied.
   fn sheet_texture(&self, sheet: u32) -> Option<ImageHandle>
   {
      let generation = (0 .. self.sheets.page_count())
         .filter_map(|index| self.sheets.page_image(index))
         .find_map(|(id, generation, ..)| (id == sheet).then_some(generation))?;
      self.gpu_sheets.iter()
         .find(|gpu| gpu.id == sheet && gpu.generation == generation)
         .map(|gpu| gpu.handle)
   }

   /// `draw_text_aligned` for text at `scale` times the size of `style`.
   pub fn draw_text_aligned_scaled(&mut self, encoder: &mut dyn RenderEncoder, text: &str, rect: RectF, align: TextAlign, style: TextStyle, scale: f32) -> bool
   {
      let x = aligned_x(rect, align, || self.measure_text(text, style) * scale);
      self.draw_text_scaled(encoder, text, x, rect.y, style, scale)
   }

    pub fn draw_text_aligned(
        &mut self,
        encoder: &mut dyn RenderEncoder,
        text: &str,
        rect: RectF,
        align: TextAlign,
        style: TextStyle,
        device_scale: f32,
    ) -> bool {
        let x = aligned_x(rect, align, || self.measure_text(text, style));
        self.draw_text(encoder, text, x, rect.y, style, device_scale)
    }

    pub fn draw_text_spans(
        &mut self,
        encoder: &mut dyn RenderEncoder,
        spans: &[TextSpan<'_>],
        x: f32,
        y: f32,
        device_scale: f32,
    ) -> bool {
        let mut cursor = x;
        for span in spans {
            if span.text.is_empty() {
                continue;
            }
            if !self.draw_text(
                encoder,
                span.text,
                cursor,
                y + span.y_offset,
                span.style,
                device_scale,
            ) {
                return false;
            }
            cursor += self.measure_text(span.text, span.style);
        }
        true
    }

    pub fn draw_text_spans_aligned(
        &mut self,
        encoder: &mut dyn RenderEncoder,
        spans: &[TextSpan<'_>],
        rect: RectF,
        align: TextAlign,
        device_scale: f32,
    ) -> bool {
        let x = aligned_x(rect, align, || spans.iter()
            .filter(|span| !span.text.is_empty())
            .map(|span| self.measure_text(span.text, span.style))
            .sum());
        self.draw_text_spans(encoder, spans, x, rect.y, device_scale)
    }

    pub fn draw_multiline(
        &mut self,
        encoder: &mut dyn RenderEncoder,
        lines: &[String],
        rect: RectF,
        align: TextAlign,
        style: TextStyle,
        device_scale: f32,
    ) -> bool {
        let height = self.line_height(style);
        let mut cursor_y = rect.y;
        for line in lines {
            if cursor_y + height > rect.y + rect.h {
                break;
            }
            if !self.draw_text_aligned(
                encoder,
                line,
                RectF::new(rect.x, cursor_y, rect.w, height),
                align,
                style,
                device_scale,
            ) {
                return false;
            }
            cursor_y += height;
        }
        true
    }

    #[must_use]
    pub fn line_height(&self, style: TextStyle) -> f32 {
        if style.px >= SMOOTH_MIN_PX && self.smooth.font_for_face(style.face).is_some() {
            (style.px * 1.20).max(1.0)
        } else {
            pixel_size(style) * 10.0
        }
    }

    fn measure_text(&self, text: &str, style: TextStyle) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        if style.px < SMOOTH_MIN_PX {
            return text_width_bitmap(text, style);
        }
        let Some(font) = self.smooth.font_for_face(style.face) else {
            return text_width_bitmap(text, style);
        };
        let scaled_px = style.px * SMOOTH_OVERSAMPLE;
      letter_indices(text)
         .filter(|(_, ch)| *ch != '\n')
         .map(|(_, ch)|
         {
            let (_, source, index) = self.smooth.bundled.lookup(font, style.face, ch);
            source.metrics_indexed(index, scaled_px).advance_width
         })
            .sum::<f32>()
            / SMOOTH_OVERSAMPLE
    }
}

impl SheetQuads
{
   /// `at` is the quad's corner in atlas texels, `origin` the point `scale` keeps in place.
   fn push(&mut self, slot: oxide_text::AtlasSlot, at: [f32; 2], origin: [f32; 2], scale: f32) -> bool
   {
      let base = self.vertices.len();
      if base + 4 > u16::MAX as usize
      {
         return false;
      }
      let base = base as u16;
      let atlas_w = BITMAP_TEXT_ATLAS_WIDTH as f32;
      let atlas_h = BITMAP_TEXT_ATLAS_HEIGHT as f32;
      let (u0, v0) = (f32::from(slot.x) / atlas_w, f32::from(slot.y) / atlas_h);
      let (u1, v1) = (f32::from(slot.x + slot.w) / atlas_w, f32::from(slot.y + slot.h) / atlas_h);
      let (x, y) = (at[0] / SMOOTH_OVERSAMPLE, at[1] / SMOOTH_OVERSAMPLE);
      let (w, h) = (f32::from(slot.w) / SMOOTH_OVERSAMPLE, f32::from(slot.h) / SMOOTH_OVERSAMPLE);
      let place = |value: f32, origin: f32| if scale == 1.0 {value} else {origin + (value - origin) * scale};
      let (x0, x1) = (place(x, origin[0]), place(x + w, origin[0]));
      let (y0, y1) = (place(y, origin[1]), place(y + h, origin[1]));
      self.vertices.extend_from_slice(&[
         Vertex { x: x0, y: y0, u: u0, v: v0, rgba: u32::MAX },
         Vertex { x: x1, y: y0, u: u1, v: v0, rgba: u32::MAX },
         Vertex { x: x0, y: y1, u: u0, v: v1, rgba: u32::MAX },
         Vertex { x: x1, y: y1, u: u1, v: v1, rgba: u32::MAX },
      ]);
      self.indices.extend_from_slice(&[base, base + 1, base + 2, base + 2, base + 1, base + 3]);
      true
   }
}

/// The quads of `sheet` among the first `used` of `scratch`, started if they are missing.
fn sheet_quads<'a>(scratch: &'a mut Vec<SheetQuads>, used: &mut usize, sheet: u32) -> &'a mut SheetQuads
{
   let index = scratch[.. *used].iter().position(|quads| quads.sheet == sheet).unwrap_or_else(|| {
      if *used == scratch.len()
      {
         scratch.push(SheetQuads::default());
      }
      let quads = &mut scratch[*used];
      quads.sheet = sheet;
      quads.vertices.clear();
      quads.indices.clear();
      *used += 1;
      *used - 1
   });
   &mut scratch[index]
}

fn quads_bounds(lines: &[SheetQuads]) -> RectF
{
   let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
   for vertex in lines.iter().flat_map(|quads| &quads.vertices)
   {
      (x0, y0) = (x0.min(vertex.x), y0.min(vertex.y));
      (x1, y1) = (x1.max(vertex.x), y1.max(vertex.y));
   }
   RectF::new(x0, y0, x1 - x0, y1 - y0)
}

#[must_use]
pub fn line_height(style: TextStyle) -> f32 {
    if smooth_enabled(style) {
        (style.px * 1.20).max(1.0)
    } else {
        pixel_size(style) * 10.0
    }
}

#[must_use]
pub fn text_width(text: &str, style: TextStyle) -> f32 {
    if let Some(width) = smooth_text_width(text, style, false) {
        return width;
    }
    text_width_bitmap(text, style)
}

#[must_use]
pub fn text_width_pixel_snapped(text: &str, style: TextStyle) -> f32 {
    if let Some(width) = smooth_text_width(text, style, true) {
        return width;
    }
    text_width_bitmap(text, style)
}

fn text_width_bitmap(text: &str, style: TextStyle) -> f32 {
    let glyph = pixel_size(style) * 8.0;
    let spacing = pixel_size(style) * 1.4;
    if text.is_empty() {
        return 0.0;
    }
    let count = letter_indices(text).count() as f32;
    glyph * count + spacing * (count - 1.0).max(0.0)
}

#[must_use]
pub fn text_width_spans(spans: &[TextSpan<'_>]) -> f32 {
    spans
        .iter()
        .filter(|span| !span.text.is_empty())
        .map(|span| text_width(span.text, span.style))
        .sum()
}

#[must_use]
pub fn resolve_text_with_placeholder<'a>(
    text: &'a str,
    placeholder: &'a str,
    text_style: TextStyle,
    placeholder_style: TextStyle,
) -> TextSpan<'a> {
    if text.is_empty() {
        TextSpan::new(placeholder, placeholder_style)
    } else {
        TextSpan::new(text, text_style)
    }
}

#[must_use]
pub fn text_width_with_placeholder(
    text: &str,
    placeholder: &str,
    text_style: TextStyle,
    placeholder_style: TextStyle,
) -> f32 {
    let span = resolve_text_with_placeholder(text, placeholder, text_style, placeholder_style);
    text_width(span.text, span.style)
}

fn smooth_enabled(style: TextStyle) -> bool {
    if style.px < SMOOTH_MIN_PX {
        return false;
    }
    BUNDLED_FONT_FACES.font_for_face(style.face).is_some()
}

fn aligned_x(rect: RectF, align: TextAlign, measure_width: impl FnOnce() -> f32) -> f32
{
   match align
   {
      TextAlign::Left => rect.x,
      TextAlign::Center => (rect.x + (rect.w - measure_width()) * 0.5).max(rect.x),
      TextAlign::Right => (rect.x + rect.w - measure_width()).max(rect.x),
   }
}

fn smooth_text_width(text: &str, style: TextStyle, pixel_snapped: bool) -> Option<f32> {
    if text.is_empty() {
        return Some(0.0);
    }
    if style.px < SMOOTH_MIN_PX {
        return None;
    }
    let key = TextWidthKey::new(style, pixel_snapped)?;
    if let Ok(cache) = SMOOTH_TEXT_WIDTHS.lock() {
        if let Some(width) = cache.get(key, text) {
            return Some(width);
        }
    }
    let font = BUNDLED_FONT_FACES.font_for_face(style.face)?;
    let scaled_px = style.px * SMOOTH_OVERSAMPLE;
    let mut width = 0.0_f32;
    for (_, ch) in letter_indices(text) {
        if ch == '\n' {
            continue;
        }
        let (_, font, glyph_index) = BUNDLED_FONT_FACES.lookup(font, style.face, ch);
        let metrics = font.metrics_indexed(glyph_index, scaled_px);
        width += if pixel_snapped { metrics.advance_width.ceil() } else { metrics.advance_width };
    }
    let width = width / SMOOTH_OVERSAMPLE;
    if let Ok(mut cache) = SMOOTH_TEXT_WIDTHS.lock() {
        cache.insert(key, text, width);
    }
    Some(width)
}

/// `text_width(&text[..boundary], style)` for every ascending char `boundary`, in one pass.
/// The running sums add the same advances in the same order, so results are bit-identical.
pub(crate) fn text_prefix_widths(text: &str, style: TextStyle, boundaries: &[usize], out: &mut Vec<f32>) {
    out.clear();
    out.reserve(boundaries.len());
    let smooth_font = if style.px >= SMOOTH_MIN_PX && TextWidthKey::new(style, false).is_some() {
        BUNDLED_FONT_FACES.font_for_face(style.face)
    } else {
        None
    };
    let scaled_px = style.px * SMOOTH_OVERSAMPLE;
    let glyph = pixel_size(style) * 8.0;
    let spacing = pixel_size(style) * 1.4;
    let mut chars = letter_indices(text).peekable();
    let mut advance_sum = 0.0_f32;
    let mut count = 0_usize;
    for boundary in boundaries.iter().copied() {
        while let Some((index, ch)) = chars.peek().copied() {
            if index >= boundary {
                break;
            }
            chars.next();
            count += 1;
            if let Some(font) = smooth_font {
                if ch != '\n' {
                    let (_, source, index) = BUNDLED_FONT_FACES.lookup(font, style.face, ch);
                    let metrics = source.metrics_indexed(index, scaled_px);
                    advance_sum += metrics.advance_width;
                }
            }
        }
        let width = if count == 0 {
            0.0
        } else if smooth_font.is_some() {
            advance_sum / SMOOTH_OVERSAMPLE
        } else {
            let count = count as f32;
            glyph * count + spacing * (count - 1.0).max(0.0)
        };
        out.push(width);
    }
}

#[must_use]
fn pixel_size(style: TextStyle) -> f32 {
    (style.px / 8.0).max(1.0)
}

#[cfg(test)]
mod prefix_width_tests
{
   use super::*;

   #[test]
   fn one_pass_prefix_widths_match_per_prefix_text_width_bit_for_bit()
   {
      let texts = ["", "a", "Selection drag over a long single line field", "tab\tand\nnewline", "café naïve 漢字 👍🏽 é", "WAVE To  spaces  ", "Nguye\u{302}\u{303}n"];
      let faces = [FontFace::Regular, FontFace::Bold, FontFace::Italic];
      let mut widths = Vec::new();
      for text in texts
      {
         let boundaries = crate::text_boundary::cluster_boundaries(text);
         for face in faces
         {
            for px in [2.5_f32, 4.0, 13.0, 17.5, 44.0]
            {
               let style = TextStyle { px, color: Color::rgba(0.0, 0.0, 0.0, 1.0), face };
               text_prefix_widths(text, style, &boundaries, &mut widths);
               assert_eq!(widths.len(), boundaries.len());
               for (boundary, width) in boundaries.iter().zip(&widths)
               {
                  assert_eq!(width.to_bits(), text_width(&text[.. *boundary], style).to_bits(), "{text:?} {face:?} {px} {boundary}");
               }
            }
         }
      }
   }
}

#[cfg(test)]
mod bundled_font_tests
{
   use super::*;

   // The host font chains try env and system fonts only after these faces.
   #[test]
   fn every_bundled_face_parses()
   {
      for bytes in [BUNDLED_FONT_REGULAR_BYTES, BUNDLED_FONT_BOLD_BYTES, BUNDLED_FONT_ITALIC_BYTES]
      {
         assert!(load_bundled_font(bytes).is_some());
      }
   }

   #[test]
   fn extra_faces_load_only_on_a_miss_in_the_requested_style()
   {
      let fonts = BundledFontFaces::new();
      for face in [FontFace::Regular, FontFace::Bold, FontFace::Italic]
      {
         let primary = fonts.font_for_face(face).unwrap();
         for (_, ch) in letter_indices("Hello café e\u{301}")
         {
            let (key, source, index) = fonts.lookup(primary, face, ch);
            assert_eq!(key, face as usize);
            assert!(std::ptr::eq(source, primary));
            assert_eq!(index, primary.lookup_glyph_index(ch));
         }
         assert!(fonts.extra[face as usize].get().is_none());
         let (key, _, index) = fonts.lookup(primary, face, 'ễ');
         assert!(key > FontFace::Custom as usize);
         assert_ne!(index, 0);
         assert!(fonts.extra[face as usize].get().is_some());
      }
   }

   #[test]
   fn composed_letters_keep_original_byte_offsets_and_unresolved_marks()
   {
      let text = "e\u{301}x\u{301}!";
      assert_eq!(letter_indices(text).collect::<Vec<_>>(), [(0, 'é'), (3, 'x'), (4, '\u{301}'), (6, '!')]);
   }
}
