//! `Oxide` text system: shaping, atlas packing, and quad generation.
#![allow(clippy::all, clippy::pedantic)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::module_name_repetitions,
    clippy::cast_precision_loss
)]

use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::ops::Range;

use oxide_renderer_api as api;
use rustybuzz::{Face as RbFace, GlyphBuffer as RbGlyphs, UnicodeBuffer, Variation as RbVariation};
use self_cell::self_cell;
use swash::scale::{image::Image, ScaleContext};
#[allow(unused_imports)]
use swash::scale::{Render, Source};
use swash::{CacheKey, FontRef, Setting as SwashSetting};
use ttf_parser::Face as TtfFace;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy)]
struct ParsedFont
{
   swash_offset: u32,
   swash_key: CacheKey,
}

self_cell!
{
   struct CachedRbFace
   {
      owner: std::sync::Arc<Cow<'static, [u8]>>,

      #[covariant]
      dependent: RbFace,
   }
}

#[cfg(test)]
mod variation_cache_tests
{
   use super::{bake_paged_glyphs_into, Font, FontVariation, GlyphKey, PagedAtlas, RasterCtx, TextShaper};

   const VARIABLE_FONT: &[u8] = include_bytes!("../tests/fixtures/NotoSans-VF.ttf");

   #[test]
   fn variable_font_coordinates_isolate_rasterization_after_bold()
   {
      let regular = Font::from_bytes(VARIABLE_FONT.to_vec());
      let bold = Font::from_bytes_with_variations(
         VARIABLE_FONT.to_vec(),
         &[FontVariation {tag: *b"wght", value: 700.0}],
      );
      let mut shaper = TextShaper::default();
      let regular_shape = shaper.shape(&regular, 0, "Regular and bold:", 18.0).unwrap();
      let regular_advance = regular_shape.width();
      let regular_glyphs = regular_shape.raw_glyphs();
      let bold_shape = shaper.shape(&bold, 1, "Regular and bold:", 18.0).unwrap();
      assert_ne!(regular_advance, bold_shape.width());
      let bold_glyphs = shaper.shape(&bold, 1, "H", 32.0).unwrap().raw_glyphs();
      let mut raster = RasterCtx::default();
      let mut atlas = PagedAtlas::new(256, 256, 1);
      let mut vertices = Vec::new();
      let mut indices = Vec::new();
      let mut runs = Vec::new();
      bake_paged_glyphs_into::<false>(&bold, 1, 32.0, &bold_glyphs, &mut raster, &mut atlas, &mut vertices, &mut indices, &mut runs, super::api::Color::rgba(0.0, 0.0, 0.0, 1.0), 0.0, 0.0, 1.0);
      bake_paged_glyphs_into::<false>(&regular, 0, 32.0, &regular_glyphs, &mut raster, &mut atlas, &mut vertices, &mut indices, &mut runs, super::api::Color::rgba(0.0, 0.0, 0.0, 1.0), 0.0, 0.0, 1.0);
      let regular_key = GlyphKey {font: 0, gid: regular_glyphs[0].glyph_id, raster_px: 32};
      let after_bold = atlas.pages[0].atlas.map.get(&regular_key).unwrap();
      let after_bold_pixels = glyph_pixels(&atlas.pages[0].atlas, after_bold);

      let mut clean_raster = RasterCtx::default();
      let mut clean_atlas = PagedAtlas::new(256, 256, 1);
      bake_paged_glyphs_into::<false>(&regular, 0, 32.0, &regular_glyphs, &mut clean_raster, &mut clean_atlas, &mut Vec::new(), &mut Vec::new(), &mut Vec::new(), super::api::Color::rgba(0.0, 0.0, 0.0, 1.0), 0.0, 0.0, 1.0);
      let clean = clean_atlas.pages[0].atlas.map.get(&regular_key).unwrap();
      assert_eq!((after_bold.w, after_bold.h, after_bold.l, after_bold.t), (clean.w, clean.h, clean.l, clean.t));
      assert_eq!(after_bold_pixels, glyph_pixels(&clean_atlas.pages[0].atlas, clean));
   }

   #[test]
   fn bundled_font_variations_borrow_the_original_storage()
   {
      let regular = Font::from_static_bytes(VARIABLE_FONT);
      let bold = Font::from_static_bytes_with_variations(VARIABLE_FONT, &[FontVariation {tag: *b"wght", value: 700.0}]);
      assert_eq!(regular.data.as_ptr(), VARIABLE_FONT.as_ptr());
      assert_eq!(bold.data.as_ptr(), VARIABLE_FONT.as_ptr());
      assert!(regular.supports_cluster("A"));
      assert!(bold.supports_cluster("A"));
   }

   #[test]
   fn rustybuzz_face_is_reused()
   {
      fn assert_font_thread_traits<T: Send + Sync>()
      {
      }
      assert_font_thread_traits::<Font>();
      let font = Font::from_bytes_with_variations(
         VARIABLE_FONT.to_vec(),
         &[FontVariation {tag: *b"wght", value: 700.0}],
      );
      let first = font.with_rustybuzz_ref(|face| face as *const _ as usize).unwrap();
      let second = font.with_rustybuzz_ref(|face| face as *const _ as usize).unwrap();
      assert_eq!(first, second);
   }

   pub(super) fn glyph_pixels(atlas: &super::Atlas, entry: &super::GlyphAtlasEntry) -> Vec<u8>
   {
      let mut pixels = Vec::with_capacity(entry.w as usize * entry.h as usize);
      for row in entry.v as usize..entry.v as usize + entry.h as usize
      {
         let start = row * atlas.width as usize + entry.u as usize;
         pixels.extend_from_slice(&atlas.data[start..start + entry.w as usize]);
      }
      pixels
   }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontVariation
{
   pub tag: [u8; 4],
   pub value: f32,
}

pub struct Font {
    data: std::sync::Arc<Cow<'static, [u8]>>,
    parsed: Option<ParsedFont>,
    variations: Box<[RbVariation]>,
    rb_face: Option<CachedRbFace>,
    line_metrics: Option<FontLineMetrics>,
    shape_plans: std::sync::Mutex<Vec<CachedShapePlan>>,
}

/// A compiled rustybuzz plan for this font's immutable face and one segment's properties.
struct CachedShapePlan
{
   direction: rustybuzz::Direction,
   script: Option<rustybuzz::Script>,
   plan: std::sync::Arc<rustybuzz::ShapePlan>,
}

const SHAPE_PLAN_CACHE_LIMIT: usize = 16;

/// Font-wide distances from the baseline, in logical pixels at the requested size.
#[derive(Clone, Copy, Debug)]
pub struct FontLineMetrics
{
   pub ascent: f32,
   pub descent: f32,
   pub line_gap: f32,
}

impl Font {
    #[must_use]
    pub fn from_bytes(data: Vec<u8>) -> Self {
        Self::from_bytes_with_variations(data, &[])
    }

    #[must_use]
    pub fn from_bytes_with_variations(data: Vec<u8>, variations: &[FontVariation]) -> Self {
        Self::from_source(Cow::Owned(data), variations)
    }

   /// Parses a bundled font directly from its immutable bytes.
   #[must_use]
   pub fn from_static_bytes(data: &'static [u8]) -> Self
   {
      Self::from_source(Cow::Borrowed(data), &[])
   }

   /// Parses a bundled font at the specified variation coordinates.
   #[must_use]
   pub fn from_static_bytes_with_variations(data: &'static [u8], variations: &[FontVariation]) -> Self
   {
      Self::from_source(Cow::Borrowed(data), variations)
   }

   fn from_source(data: Cow<'static, [u8]>, variations: &[FontVariation]) -> Self
   {
        let data = std::sync::Arc::new(data);
        let parsed = FontRef::from_index(&data, 0).map(|font| ParsedFont {
            swash_offset: font.offset,
            swash_key: font.key,
        });
        let variations: Box<[RbVariation]> = variations.iter().map(|variation| RbVariation {
            tag: rustybuzz::ttf_parser::Tag::from_bytes(&variation.tag),
            value: variation.value,
        }).collect();
        let rb_face = CachedRbFace::try_new(std::sync::Arc::clone(&data), |data| {
           let mut face = RbFace::from_slice(data, 0).ok_or(())?;
           if !variations.is_empty()
           {
              face.set_variations(&variations);
           }
           Ok::<_, ()>(face)
        }).ok();
        let mut font = Self {
           data,
           parsed,
           variations,
           rb_face,
           line_metrics: None,
           shape_plans: std::sync::Mutex::new(Vec::new()),
        };
        if let Some(metrics) = font.with_rustybuzz_ref(|face| {
           let units = face.units_per_em() as f32;
           FontLineMetrics {
              ascent: (face.ascender() as f32 / units).max(0.0),
              descent: (-f32::from(face.descender()) / units).max(0.0),
              line_gap: (face.line_gap() as f32 / units).max(0.0),
           }
        })
        {
           font.line_metrics = Some(metrics);
        }
        font
    }

    /// Metrics are parsed once when the font (including its variations) is created.
    pub fn line_metrics(&self, font_px: f32) -> Option<FontLineMetrics>
    {
       if !font_px.is_finite() || font_px <= 0.0 {return None;}
       self.line_metrics.map(|metrics| FontLineMetrics {
          ascent: metrics.ascent * font_px,
          descent: metrics.descent * font_px,
          line_gap: metrics.line_gap * font_px,
       })
    }

    #[must_use]
    pub fn supports_cluster(&self, cluster: &str) -> bool {
        let Ok(face) = TtfFace::parse(&self.data, 0) else {
            return false;
        };
        cluster.chars().all(|ch| cluster_char_supported(&face, ch))
    }

    fn swash_ref(&self) -> Option<FontRef<'_>>
    {
       let parsed = self.parsed?;
       Some(FontRef {
          data: &self.data,
          offset: parsed.swash_offset,
          key: parsed.swash_key,
       })
    }

    fn with_rustybuzz_ref<T>(&self, use_face: impl FnOnce(&RbFace<'_>) -> T) -> Option<T>
    {
       self.rb_face.as_ref().map(|cached| cached.with_dependent(|_, face| use_face(face)))
    }

    /// Shapes with a plan compiled once per segment direction and script. The face and its
    /// variations are immutable for the font's lifetime, so a cached plan matches exactly what
    /// `rustybuzz::shape` would compile for the same buffer.
    fn shape_buffer(&self, rb_face: &RbFace<'_>, mut buffer: UnicodeBuffer) -> RbGlyphs
    {
       buffer.guess_segment_properties();
       if buffer.language().is_some()
       {
          return rustybuzz::shape(rb_face, &[], buffer);
       }
       let direction = buffer.direction();
       let script = Some(buffer.script()).filter(|script| *script != rustybuzz::script::UNKNOWN);
       let cached = self.shape_plans.lock().ok().and_then(|plans| {
          plans.iter()
             .find(|cached| cached.direction == direction && cached.script == script)
             .map(|cached| std::sync::Arc::clone(&cached.plan))
       });
       let plan = match cached
       {
          Some(plan) => plan,
          None =>
          {
             let plan = std::sync::Arc::new(rustybuzz::ShapePlan::new(rb_face, direction, script, None, &[]));
             if let Ok(mut plans) = self.shape_plans.lock()
             {
                if plans.len() >= SHAPE_PLAN_CACHE_LIMIT
                {
                   plans.remove(0);
                }
                plans.push(CachedShapePlan { direction, script, plan: std::sync::Arc::clone(&plan) });
             }
             plan
          }
       };
       rustybuzz::shape_with_plan(rb_face, &plan, buffer)
    }

    fn swash_variations(&self) -> impl Iterator<Item = SwashSetting<f32>> + '_
    {
       self.variations.iter().map(|variation| SwashSetting {
          tag: variation.tag.0,
          value: variation.value,
       })
    }

}

pub struct FontDb {
    fonts: Vec<Font>,
    generation: u64,
}

impl Default for FontDb {
    fn default() -> Self {
        Self { fonts: Vec::new(), generation: 0 }
    }
}

impl FontDb {
    pub fn add_font(&mut self, f: Font) -> usize {
        self.fonts.push(f);
        self.generation = self.generation.wrapping_add(1);
        self.fonts.len() - 1
    }
    pub fn font(&self, id: usize) -> Option<&Font> {
        self.fonts.get(id)
    }
    pub fn font_supports_cluster(&self, id: usize, cluster: &str) -> bool {
        self.font(id).map_or(false, |font| font.supports_cluster(cluster))
    }

    fn generation(&self) -> u64
    {
       self.generation
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct GlyphKey {
    font: usize,
    gid: u16,
    raster_px: u16,
}

#[derive(Clone, Debug)]
struct GlyphAtlasEntry {
    u: u16,
    v: u16,
    w: u16,
    h: u16,
    l: i16,
    t: i16,
    last_used: u64,
    generation: u64,
}

#[derive(Default)]
struct AtlasCounters {
    glyph_cache_hits: u64,
    glyph_cache_misses: u64,
    rasterizations: u64,
}

#[derive(Default)]
struct AtlasFrameState {
    counters: Option<AtlasCounters>,
    eviction_locked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AtlasDirtyRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// A glyph's place on one page of a `PagedAtlas`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AtlasSlot
{
   pub page: u32,
   pub x: u16,
   pub y: u16,
   pub w: u16,
   pub h: u16,
   pub left: i16,
   pub top: i16,
}

pub struct Atlas {
    width: u32,
    height: u32,
    data: Vec<u8>, // Tightly packed A8 coverage or RGBA8 pixels.
    next_x: u32,
    row_y: u32,
    row_h: u32,
    map: FastHashMap<GlyphKey, GlyphAtlasEntry>,
    clock: u64,
    dirty: Option<AtlasDirtyRect>,
    evictions: u64,
    revision: u64,
    frame: Box<AtlasFrameState>,
}

impl Atlas {
   pub fn new(width: u32, height: u32) -> Self
   {
      Self::with_pixel_size(width, height, 1)
   }

   fn with_pixel_size(width: u32, height: u32, bytes_per_pixel: usize) -> Self
   {
      let len = (width as usize).checked_mul(height as usize)
         .and_then(|pixels| pixels.checked_mul(bytes_per_pixel))
         .expect("atlas image size overflow");
      Self {
         width,
         height,
         data: vec![0; len],
         next_x: 1,
         row_y: 1,
         row_h: 0,
         map: FastHashMap::default(),
         clock: 0,
         dirty: None,
         evictions: 0,
         revision: 0,
         frame: Box::new(AtlasFrameState::default()),
      }
   }

    pub fn image(&self) -> (&[u8], u32, u32) {
        (&self.data, self.width, self.height)
    }

    #[inline]
    pub fn dirty_rect(&self) -> Option<AtlasDirtyRect> {
        self.dirty
    }

    #[inline]
    pub fn clear_dirty(&mut self) {
        self.dirty = None;
    }

    pub fn reset(&mut self) {
        self.clear_storage();
        self.evictions = 0;
        self.revision = self.revision.wrapping_add(1);
    }

    #[inline]
    pub fn glyph_count(&self) -> usize {
        self.map.len()
    }

    #[inline]
    pub fn eviction_count(&self) -> u64 {
        self.evictions
    }

    #[inline]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Returns the opaque revision required to replay glyph geometry at one
    /// device scale.
    #[inline]
    pub fn retained_revision(&self, device_scale: f32) -> u64
    {
       let scale = normalized_device_scale(device_scale);
       self.revision
          .wrapping_mul(0x9E37_79B9_7F4A_7C15)
          ^ u64::from(scale.to_bits())
    }

    #[inline]
    pub fn glyph_cache_hits(&self) -> u64 {
        self.frame.counters.as_ref().map_or(0, |counters| counters.glyph_cache_hits)
    }

    #[inline]
    pub fn glyph_cache_misses(&self) -> u64 {
        self.frame.counters.as_ref().map_or(0, |counters| counters.glyph_cache_misses)
    }

    #[inline]
    pub fn rasterization_count(&self) -> u64 {
        self.frame.counters.as_ref().map_or(0, |counters| counters.rasterizations)
    }

    pub fn set_counters_enabled(&mut self, enabled: bool) {
        if enabled {
            self.frame.counters.get_or_insert_with(AtlasCounters::default);
        } else {
            self.frame.counters = None;
        }
    }

    #[inline]
    pub fn begin_frame(&mut self) {
        self.frame.eviction_locked = true;
    }

    #[inline]
    pub fn end_frame(&mut self) {
        self.frame.eviction_locked = false;
    }

    fn clear_storage(&mut self) {
        self.data.fill(0);
        self.next_x = 1;
        self.row_y = 1;
        self.row_h = 0;
        self.map.clear();
        self.mark_dirty(0, 0, self.width, self.height);
    }

    #[inline]
    fn can_fit_rect(&self, w: u32, h: u32) -> bool {
        w > 0 && h > 0 && w.saturating_add(2) <= self.width && h.saturating_add(2) <= self.height
    }

    fn evict_rect_for(&mut self, w: u32, h: u32, protect_after_clock: u64) -> Option<(u32, u32)> {
        if !self.can_fit_rect(w, h) {
            return None;
        }
        let key = self
            .map
            .iter()
            .filter(|(_, entry)| {
                let fits = (entry.w as u32) >= w && (entry.h as u32) >= h;
                entry.last_used <= protect_after_clock && fits
            })
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(key, _)| *key)?;
        let entry = self.map.remove(&key)?;
        self.evictions = self.evictions.wrapping_add(1);
        self.revision = self.revision.wrapping_add(1);
        for row in 0..entry.h as usize {
            let y = entry.v as usize + row;
            let x = entry.u as usize;
            let off = y.saturating_mul(self.width as usize).saturating_add(x);
            let end = off.saturating_add(entry.w as usize).min(self.data.len());
            if off < end {
                self.data[off..end].fill(0);
            }
        }
        self.mark_dirty(entry.u as u32, entry.v as u32, entry.w as u32, entry.h as u32);
        Some((entry.u as u32, entry.v as u32))
    }

    fn free_rows(&self) -> u32 {
        self.height.saturating_sub(self.row_y + self.row_h + 1)
    }

    fn alloc_rect(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        if w == 0 || h == 0 {
            return None;
        }
        if self.next_x + w + 1 > self.width {
            self.row_y += self.row_h + 1;
            self.next_x = 1;
            self.row_h = 0;
        }
        if self.row_y + h + 1 > self.height {
            return None;
        }
        let x = self.next_x;
        let y = self.row_y;
        self.next_x += w + 1;
        self.row_h = self.row_h.max(h + 1);
        Some((x, y))
    }

    fn mark_dirty(&mut self, x: u32, y: u32, w: u32, h: u32) {
        if w == 0 || h == 0 {
            return;
        }
        let x1 = x.saturating_add(w).min(self.width);
        let y1 = y.saturating_add(h).min(self.height);
        let rect = AtlasDirtyRect {
            x: x.min(self.width),
            y: y.min(self.height),
            w: x1.saturating_sub(x.min(self.width)),
            h: y1.saturating_sub(y.min(self.height)),
        };
        if rect.w == 0 || rect.h == 0 {
            return;
        }
        self.dirty = Some(match self.dirty {
            Some(old) => {
                let min_x = old.x.min(rect.x);
                let min_y = old.y.min(rect.y);
                let max_x = old.x.saturating_add(old.w).max(rect.x.saturating_add(rect.w));
                let max_y = old.y.saturating_add(old.h).max(rect.y.saturating_add(rect.h));
                AtlasDirtyRect {
                    x: min_x,
                    y: min_y,
                    w: max_x.saturating_sub(min_x).min(self.width.saturating_sub(min_x)),
                    h: max_y.saturating_sub(min_y).min(self.height.saturating_sub(min_y)),
                }
            }
            None => rect,
        });
    }
}

pub const DEFAULT_GLYPH_ATLAS_PAGE_COUNT: usize = 4;

struct PagedAtlasPage {
    id: u32,
    generation: u64,
    next_slot_generation: u64,
    atlas: Atlas,
    pinned: bool,
    last_used: u64,
    occupied_pixels: u64,
    fragmentation_pixels: u64,
    dirty_rects: Vec<AtlasDirtyRect>,
    full_republish: bool,
}

fn dirty_rect_union(a: AtlasDirtyRect, b: AtlasDirtyRect) -> AtlasDirtyRect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let end_x = a.x.saturating_add(a.w).max(b.x.saturating_add(b.w));
    let end_y = a.y.saturating_add(a.h).max(b.y.saturating_add(b.h));
    AtlasDirtyRect { x, y, w: end_x.saturating_sub(x), h: end_y.saturating_sub(y) }
}

impl PagedAtlasPage {
   fn new(id: u32, width: u32, height: u32, bytes_per_pixel: usize) -> Self
   {
      Self {
         id,
         generation: 1,
         next_slot_generation: 1,
         atlas: Atlas::with_pixel_size(width, height, bytes_per_pixel),
         pinned: false,
         last_used: 0,
         occupied_pixels: 0,
         fragmentation_pixels: 0,
         dirty_rects: Vec::with_capacity(16),
         full_republish: false,
      }
   }

    fn reset(&mut self) {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.atlas.clear_storage();
        self.pinned = false;
        self.last_used = 0;
        self.occupied_pixels = 0;
        self.fragmentation_pixels = 0;
        self.dirty_rects.clear();
        self.full_republish = true;
    }

    fn alloc_rect(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        let prior_x = self.atlas.next_x;
        let wrapped = prior_x.saturating_add(w).saturating_add(1) > self.atlas.width;
        let allocation = self.atlas.alloc_rect(w, h)?;
        if wrapped {
            self.fragmentation_pixels = self
                .fragmentation_pixels
                .saturating_add(u64::from(self.atlas.width.saturating_sub(prior_x)));
        }
        let occupied = u64::from(w).saturating_mul(u64::from(h));
        let reserved = u64::from(w.saturating_add(1)).saturating_mul(u64::from(h.saturating_add(1)));
        self.occupied_pixels = self.occupied_pixels.saturating_add(occupied);
        self.fragmentation_pixels = self
            .fragmentation_pixels
            .saturating_add(reserved.saturating_sub(occupied));
        Some(allocation)
    }

    fn mark_dirty(&mut self, rect: AtlasDirtyRect) {
        if self.full_republish {
            return;
        }
        if let Some(last) = self.dirty_rects.last_mut() {
            let same_strip = last.y == rect.y;
            // Consecutive slots are separated by their one-texel allocation padding, which holds
            // zero coverage in both the CPU page and the texture, so the strip may span it.
            let touching = rect.x <= last.x.saturating_add(last.w).saturating_add(1);
            if same_strip && touching {
                let end = last.x.saturating_add(last.w).max(rect.x.saturating_add(rect.w));
                last.x = last.x.min(rect.x);
                last.w = end.saturating_sub(last.x);
                last.h = last.h.max(rect.h);
                return;
            }
        }
        if self.dirty_rects.len() < self.dirty_rects.capacity() {
            self.dirty_rects.push(rect);
            return;
        }
        self.coalesce_dirty_strips(rect);
    }

    #[cold]
    #[inline(never)]
    fn coalesce_dirty_strips(&mut self, rect: AtlasDirtyRect) {
        // Shelf allocation is monotonic between publishes: this interval's glyphs fill the tail
        // of its first strip and then whole rows below it. Two bounding rects of those regions
        // hold only texels allocated since the last publish or never allocated, so the page can
        // keep append semantics instead of being republished under a new generation.
        let top = self.dirty_rects.iter().map(|dirty| dirty.y).min().unwrap_or(rect.y).min(rect.y);
        let mut first_strip: Option<AtlasDirtyRect> = None;
        let mut rows_below: Option<AtlasDirtyRect> = None;
        for dirty in self.dirty_rects.iter().copied().chain(core::iter::once(rect)) {
            let target = if dirty.y == top { &mut first_strip } else { &mut rows_below };
            *target = Some(target.map_or(dirty, |union| dirty_rect_union(union, dirty)));
        }
        self.dirty_rects.clear();
        self.dirty_rects.extend(first_strip);
        self.dirty_rects.extend(rows_below);
    }

    fn dirty_union(&self) -> Option<AtlasDirtyRect> {
        if self.full_republish {
            return Some(AtlasDirtyRect {
                x: 0,
                y: 0,
                w: self.atlas.width,
                h: self.atlas.height,
            });
        }
        let mut union: Option<AtlasDirtyRect> = None;
        for rect in self.dirty_rects.iter().copied() {
            union = Some(match union {
                Some(old) => {
                    let x = old.x.min(rect.x);
                    let y = old.y.min(rect.y);
                    let end_x = old.x.saturating_add(old.w).max(rect.x.saturating_add(rect.w));
                    let end_y = old.y.saturating_add(old.h).max(rect.y.saturating_add(rect.h));
                    AtlasDirtyRect {
                        x,
                        y,
                        w: end_x.saturating_sub(x),
                        h: end_y.saturating_sub(y),
                    }
                }
                None => rect,
            });
        }
        union
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PagedAtlasStats {
    pub pages: usize,
    pub resident_bytes: u64,
    pub occupied_bytes: u64,
    pub fragmentation_bytes: u64,
    pub slot_generation_high_water: u64,
    pub evictions: u64,
}

pub struct PagedAtlas {
    bytes_per_pixel: usize,
    width: u32,
    height: u32,
    max_pages: usize,
    pages: Vec<PagedAtlasPage>,
    next_page_id: u32,
    clock: u64,
    evictions: u64,
    revision: u64,
    frame: Box<AtlasFrameState>,
}

impl PagedAtlas {
   pub fn new(width: u32, height: u32, max_pages: usize) -> Self
   {
      let mut atlas = Self::with_pixel_size(width, height, max_pages, 1);
      atlas.add_page();
      atlas
   }

   /// Color pages are allocated on the first insertion. Slot and dirty rectangle
   /// coordinates always count pixels, independent of the image's byte stride.
   pub fn new_rgba8(width: u32, height: u32, max_pages: usize) -> Self
   {
      Self::with_pixel_size(width, height, max_pages, 4)
   }

   fn with_pixel_size(width: u32, height: u32, max_pages: usize, bytes_per_pixel: usize) -> Self
   {
      Self {
         bytes_per_pixel,
         width,
         height,
         max_pages: max_pages.max(1),
         pages: Vec::with_capacity(max_pages.max(1)),
         next_page_id: 1,
         clock: 0,
         evictions: 0,
         revision: 0,
         frame: Box::new(AtlasFrameState::default()),
      }
   }

   pub fn bytes_per_pixel(&self) -> usize
   {
      self.bytes_per_pixel
   }

   fn page_bytes(&self) -> u64
   {
      u64::from(self.width).saturating_mul(u64::from(self.height)).saturating_mul(self.bytes_per_pixel as u64)
   }

    #[inline]
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    #[inline]
    pub fn glyph_count(&self) -> usize {
        self.pages.iter().map(|page| page.atlas.glyph_count()).sum()
    }

    #[inline]
    pub fn max_pages(&self) -> usize {
        self.max_pages
    }

    #[inline]
    pub fn byte_budget(&self) -> u64 {
        self.page_bytes().saturating_mul(self.max_pages as u64)
    }

    pub fn stats(&self) -> PagedAtlasStats {
        let pixel_bytes = self.bytes_per_pixel as u64;
        PagedAtlasStats {
            pages: self.pages.len(),
            resident_bytes: self.page_bytes().saturating_mul(self.pages.len() as u64),
            occupied_bytes: self.pages.iter().map(|page| page.occupied_pixels * pixel_bytes).sum(),
            fragmentation_bytes: self.pages.iter().map(|page| page.fragmentation_pixels * pixel_bytes).sum(),
            slot_generation_high_water: self
                .pages
                .iter()
                .map(|page| page.next_slot_generation.saturating_sub(1))
                .max()
                .unwrap_or(0),
            evictions: self.evictions,
        }
    }

    pub fn page_image(
        &self,
        index: usize,
    ) -> Option<(u32, u64, &[u8], u32, u32, Option<AtlasDirtyRect>)> {
        let page = self.pages.get(index)?;
        let (data, width, height) = page.atlas.image();
        Some((page.id, page.generation, data, width, height, page.dirty_union()))
    }

    #[inline]
    pub fn page_dirty_rect_count(&self, index: usize) -> usize {
        self.pages.get(index).map_or(0, |page| {
            if page.full_republish { 0 } else { page.dirty_rects.len() }
        })
    }

    #[inline]
    pub fn page_dirty_rect(&self, index: usize, dirty_index: usize) -> Option<AtlasDirtyRect> {
        self.pages.get(index)?.dirty_rects.get(dirty_index).copied()
    }

    pub fn clear_page_dirty(&mut self, page_id: u32) {
        if let Some(page) = self.pages.iter_mut().find(|page| page.id == page_id) {
            page.atlas.clear_dirty();
            page.dirty_rects.clear();
            page.full_republish = false;
        }
    }

    #[inline]
    pub fn has_dirty_pages(&self) -> bool {
        self.pages.iter().any(|page| page.full_republish || !page.dirty_rects.is_empty())
    }

    pub fn reset(&mut self) {
        self.pages.truncate(1);
        if let Some(first) = self.pages.first_mut()
        {
           first.reset();
        }
        self.evictions = 0;
        self.revision = self.revision.wrapping_add(1);
    }

    #[inline]
    pub fn clear_dirty(&mut self) {
        for page in &mut self.pages {
            page.atlas.clear_dirty();
            page.dirty_rects.clear();
            page.full_republish = false;
        }
    }

    #[inline]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    #[inline]
    pub fn eviction_count(&self) -> u64 {
        self.evictions
    }

    #[inline]
    pub fn glyph_cache_hits(&self) -> u64 {
        self.frame.counters.as_ref().map_or(0, |counters| counters.glyph_cache_hits)
    }

    #[inline]
    pub fn glyph_cache_misses(&self) -> u64 {
        self.frame.counters.as_ref().map_or(0, |counters| counters.glyph_cache_misses)
    }

    #[inline]
    pub fn rasterization_count(&self) -> u64 {
        self.frame.counters.as_ref().map_or(0, |counters| counters.rasterizations)
    }

    pub fn set_counters_enabled(&mut self, enabled: bool) {
        if enabled {
            self.frame.counters.get_or_insert_with(AtlasCounters::default);
        } else {
            self.frame.counters = None;
        }
    }

    pub fn begin_frame(&mut self) {
        for page in &mut self.pages {
            page.pinned = false;
        }
        self.frame.eviction_locked = true;
    }

    #[inline]
    pub fn end_frame(&mut self) {
        self.frame.eviction_locked = false;
    }

    fn add_page(&mut self) -> usize {
        let id = self.next_page_id;
        self.next_page_id = self.next_page_id.wrapping_add(1).max(1);
        self.pages.push(PagedAtlasPage::new(id, self.width, self.height, self.bytes_per_pixel));
        self.pages.len() - 1
    }

    fn page_for_rect(&mut self, w: u32, h: u32) -> Option<(usize, u32, u32)> {
        if w == 0
            || h == 0
            || w.saturating_add(2) > self.width
            || h.saturating_add(2) > self.height
        {
            return None;
        }
        for index in 0..self.pages.len() {
            if self.pages[index].atlas.can_fit_rect(w, h) {
                if let Some((x, y)) = self.pages[index].alloc_rect(w, h) {
                    return Some((index, x, y));
                }
            }
        }
        if self.pages.len() < self.max_pages {
            let index = self.add_page();
            let (x, y) = self.pages[index].alloc_rect(w, h)?;
            return Some((index, x, y));
        }
        let index = self.coldest_page(|page| !page.pinned)?;
        self.evict_page(index);
        let (x, y) = self.pages[index].alloc_rect(w, h)?;
        Some((index, x, y))
    }

    fn coldest_page(&self, keep: impl Fn(&PagedAtlasPage) -> bool) -> Option<usize> {
        self.pages
            .iter()
            .enumerate()
            .filter(|(_, page)| keep(page))
            .min_by_key(|(_, page)| (page.last_used, page.id))
            .map(|(index, _)| index)
    }

    fn evict_page(&mut self, index: usize) {
        self.pages[index].reset();
        self.evictions = self.evictions.wrapping_add(1);
        self.revision = self.revision.wrapping_add(1);
    }

   /// The slot of a glyph stored earlier. Its page then stays until the next frame.
   pub fn slot(&mut self, font: usize, gid: u16, raster_px: u16) -> Option<AtlasSlot>
   {
      let key = GlyphKey { font, gid, raster_px };
      let clock = self.clock.wrapping_add(1);
      for page in &mut self.pages
      {
         if let Some(entry) = page.atlas.map.get_mut(&key)
         {
            entry.last_used = clock;
            page.last_used = clock;
            page.pinned |= entry.w != 0 && entry.h != 0;
            self.clock = clock;
            return Some(AtlasSlot { page: page.id, x: entry.u, y: entry.v, w: entry.w, h: entry.h, left: entry.l, top: entry.t });
         }
      }
      None
   }

   /// Stores a tightly packed glyph. Returns `None` for a size mismatch or when
   /// no page has room this frame.
   pub fn insert_slot(&mut self, font: usize, gid: u16, raster_px: u16, w: u16, h: u16, data: &[u8]) -> Option<AtlasSlot>
   {
      self.insert_slot_at(font, gid, raster_px, w, h, data, [0, 0])
   }

   /// Retain the baseline offset alongside the pixels for later cache hits.
   pub fn insert_slot_at(&mut self, font: usize, gid: u16, raster_px: u16, w: u16, h: u16, data: &[u8], [left, top]: [i16; 2]) -> Option<AtlasSlot>
   {
      let row_bytes = usize::from(w) * self.bytes_per_pixel;
      if data.len() != row_bytes.checked_mul(usize::from(h))?
      {
         return None;
      }
      let (index, x, y) = if w == 0 || h == 0
      {
         if self.pages.is_empty()
         {
            self.add_page();
         }
         (0, 0, 0)
      }
      else
      {
         self.page_for_rect(u32::from(w), u32::from(h))?
      };
      self.clock = self.clock.wrapping_add(1);
      let clock = self.clock;
      let page = &mut self.pages[index];
      if w != 0 && h != 0
      {
         let stride = page.atlas.width as usize * self.bytes_per_pixel;
         let start = y as usize * stride + x as usize * self.bytes_per_pixel;
         for (row, source) in data.chunks_exact(row_bytes).enumerate()
         {
            let destination = start + row * stride;
            page.atlas.data[destination .. destination + source.len()].copy_from_slice(source);
         }
         page.mark_dirty(AtlasDirtyRect { x, y, w: u32::from(w), h: u32::from(h) });
         page.pinned = true;
      }
      let generation = page.next_slot_generation;
      page.next_slot_generation = page.next_slot_generation.wrapping_add(1).max(1);
      page.last_used = clock;
      page.atlas.map.insert(
         GlyphKey { font, gid, raster_px },
         GlyphAtlasEntry { u: x as u16, v: y as u16, w, h, l: left, t: top, last_used: clock, generation },
      );
      Some(AtlasSlot { page: page.id, x: x as u16, y: y as u16, w, h, left, top })
   }

   /// Between frames, keeps `rows` free rows on some page, so that the next new glyphs
   /// find a page that is already published. Adds a page, or empties the one unused longest.
   pub fn reserve_rows(&mut self, rows: u32)
   {
      if self.pages.is_empty() || self.pages.iter().any(|page| page.atlas.free_rows() >= rows)
      {
         return;
      }
      if self.pages.len() < self.max_pages
      {
         self.add_page();
      }
      else if let Some(index) = self.coldest_page(|page| !page.pinned)
      {
         self.evict_page(index);
      }
   }

   /// Between frames, empties the page unused longest even if the last frame drew from it.
   /// For when every page held a glyph in use and a new glyph found no room.
   pub fn evict_coldest_page(&mut self)
   {
      if let Some(index) = self.coldest_page(|_| true)
      {
         self.evict_page(index);
      }
   }
}

const COVERAGE_CACHE_CAPACITY: usize = 8_192;
const FALLBACK_CACHE_CAPACITY: usize = 2_048;

struct FallbackCacheContext
{
   font_generation: u64,
   primary_id: usize,
   scale_bits: u32,
   feature_key: u64,
   fallback_ids: Vec<usize>,
}

/// Multiply-rotate hasher for the text system's small in-process cache keys (glyph keys,
/// scalars, font ids and label strings). It is not resistant to adversarial collisions;
/// every map that uses it is a bounded or rebuildable cache.
#[derive(Clone, Copy, Default)]
pub struct FastHasher
{
   hash: u64,
}

const FAST_HASH_SEED: u64 = 0xf135_7aea_2e62_a9c5;

impl FastHasher
{
   #[inline(always)]
   fn add(&mut self, word: u64)
   {
      self.hash = (self.hash.wrapping_add(word)).wrapping_mul(FAST_HASH_SEED);
   }
}

impl Hasher for FastHasher
{
   #[inline]
   fn write(&mut self, bytes: &[u8])
   {
      let mut chunks = bytes.chunks_exact(8);
      for chunk in &mut chunks
      {
         self.add(u64::from_le_bytes(chunk.try_into().expect("eight-byte chunk")));
      }
      let tail = chunks.remainder();
      if !tail.is_empty()
      {
         let mut word = [0_u8; 8];
         word[.. tail.len()].copy_from_slice(tail);
         self.add(u64::from_le_bytes(word) ^ ((tail.len() as u64) << 59));
      }
   }

   #[inline(always)]
   fn write_u8(&mut self, value: u8) {self.add(u64::from(value));}

   #[inline(always)]
   fn write_u16(&mut self, value: u16) {self.add(u64::from(value));}

   #[inline(always)]
   fn write_u32(&mut self, value: u32) {self.add(u64::from(value));}

   #[inline(always)]
   fn write_u64(&mut self, value: u64) {self.add(value);}

   #[inline(always)]
   fn write_usize(&mut self, value: usize) {self.add(value as u64);}

   #[inline(always)]
   fn finish(&self) -> u64
   {
      // Hash tables take bucket bits from the low end; fold the well-mixed high bits down.
      self.hash.rotate_left(26)
   }
}

pub type FastBuildHasher = BuildHasherDefault<FastHasher>;
pub type FastHashMap<K, V> = HashMap<K, V, FastBuildHasher>;

pub struct TextShaper
{
   unicode_buffer: Option<UnicodeBuffer>,
   coverage_cache: FastHashMap<(usize, char), bool>,
   fallback_scalar_cache: FastHashMap<char, usize>,
   fallback_cluster_cache: FastHashMap<Box<str>, usize>,
   fallback_context: Option<FallbackCacheContext>,
}

impl Default for TextShaper {
    fn default() -> Self {
        Self {
            unicode_buffer: Some(UnicodeBuffer::new()),
            coverage_cache: FastHashMap::default(),
            fallback_scalar_cache: FastHashMap::default(),
            fallback_cluster_cache: FastHashMap::default(),
            fallback_context: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct FallbackShapeRun {
    pub font_id: usize,
    pub byte_range: Range<usize>,
    pub x_offset: f32,
    pub shape: OwnedShape,
}

#[derive(Clone, Debug)]
pub struct FallbackShape {
    pub runs: Vec<FallbackShapeRun>,
    width: f32,
    rtl: bool,
}

impl FallbackShape {
    #[doc(hidden)]
    #[inline]
    pub fn shape_run_count(&self) -> usize {
        self.runs.len()
    }

    #[inline]
    pub fn width(&self) -> f32 {
        self.width
    }

    /// Logical-prefix widths at byte `boundaries` of the shaped text, summed across fallback runs.
    pub fn prefix_widths_for_boundaries(&self, boundaries: &[usize]) -> Vec<f32> {
        prefix_widths_from_clusters(
            boundaries,
            self.runs.iter().flat_map(|run| {
                run.shape
                    .glyphs
                    .iter()
                    .map(move |glyph| (run.byte_range.start + glyph.cluster as usize, glyph.x_advance))
            }),
        )
    }

    pub fn bake_into_with(
        &self,
        fonts: &FontDb,
        raster: &mut RasterCtx,
        atlas: &mut Atlas,
        draw_vertices: &mut Vec<api::Vertex>,
        draw_indices: &mut Vec<u16>,
        color: api::Color,
        atlas_handle: api::ImageHandle,
        origin_x: f32,
        origin_y: f32,
        device_scale: f32,
    ) -> api::GlyphRun {
        let v_start = draw_vertices.len() as u32;
        let i_start = draw_indices.len() as u32;
        let mut sdf = false;
        for run in &self.runs {
            let Some(font) = fonts.font(run.font_id) else {
                continue;
            };
            let before_v = draw_vertices.len();
            let before_i = draw_indices.len();
            let glyph_run = run.shape.bake_into_with(
                font,
                raster,
                atlas,
                draw_vertices,
                draw_indices,
                color,
                atlas_handle,
                origin_x + run.x_offset,
                origin_y,
                device_scale,
            );
            let base = glyph_run.vb.offset.saturating_sub(v_start);
            if base.saturating_add(glyph_run.vb.len) > u16::MAX as u32 {
                draw_vertices.truncate(before_v);
                draw_indices.truncate(before_i);
                break;
            }
            if base > 0 {
                let base = base as u16;
                for index in &mut draw_indices[before_i..] {
                    *index = index.saturating_add(base);
                }
            }
            sdf = glyph_run.sdf;
        }
        let v_end = draw_vertices.len() as u32;
        let i_end = draw_indices.len() as u32;
        api::GlyphRun {
            atlas: atlas_handle,
            atlas_revision: atlas.retained_revision(device_scale),
            vb: api::VertexSpan { offset: v_start, len: v_end - v_start },
            ib: api::IndexSpan { offset: i_start, len: i_end - i_start },
            sdf,
            color,
        }
    }

    pub fn bake_paged_into_with(
        &self,
        fonts: &FontDb,
        raster: &mut RasterCtx,
        atlas: &mut PagedAtlas,
        draw_vertices: &mut Vec<api::Vertex>,
        draw_indices: &mut Vec<u16>,
        runs: &mut Vec<api::GlyphRun>,
        color: api::Color,
        origin_x: f32,
        origin_y: f32,
        device_scale: f32,
    ) {
        let run_start = runs.len();
        for run in &self.runs {
            let Some(font) = fonts.font(run.font_id) else {
                continue;
            };
            run.shape.bake_paged_into_with(
                font,
                raster,
                atlas,
                draw_vertices,
                draw_indices,
                runs,
                color,
                origin_x + run.x_offset,
                origin_y,
                device_scale,
            );
        }
        coalesce_paged_runs(runs, run_start, draw_indices);
    }

    #[doc(hidden)]
    #[cold]
    #[inline(never)]
    pub fn bake_counted_into_with(
        &self,
        fonts: &FontDb,
        raster: &mut RasterCtx,
        atlas: &mut Atlas,
        draw_vertices: &mut Vec<api::Vertex>,
        draw_indices: &mut Vec<u16>,
        color: api::Color,
        atlas_handle: api::ImageHandle,
        origin_x: f32,
        origin_y: f32,
        device_scale: f32,
    ) -> api::GlyphRun {
        let v_start = draw_vertices.len() as u32;
        let i_start = draw_indices.len() as u32;
        let mut sdf = false;
        for run in &self.runs {
            let Some(font) = fonts.font(run.font_id) else {
                continue;
            };
            let before_v = draw_vertices.len();
            let before_i = draw_indices.len();
            let glyph_run = run.shape.bake_counted_into_with(
                font,
                raster,
                atlas,
                draw_vertices,
                draw_indices,
                color,
                atlas_handle,
                origin_x + run.x_offset,
                origin_y,
                device_scale,
            );
            let base = glyph_run.vb.offset.saturating_sub(v_start);
            if base.saturating_add(glyph_run.vb.len) > u16::MAX as u32 {
                draw_vertices.truncate(before_v);
                draw_indices.truncate(before_i);
                break;
            }
            if base > 0 {
                let base = base as u16;
                for index in &mut draw_indices[before_i..] {
                    *index = index.saturating_add(base);
                }
            }
            sdf = glyph_run.sdf;
        }
        let v_end = draw_vertices.len() as u32;
        let i_end = draw_indices.len() as u32;
        api::GlyphRun {
            atlas: atlas_handle,
            atlas_revision: atlas.retained_revision(device_scale),
            vb: api::VertexSpan { offset: v_start, len: v_end - v_start },
            ib: api::IndexSpan { offset: i_start, len: i_end - i_start },
            sdf,
            color,
        }
    }

    #[doc(hidden)]
    #[cold]
    #[inline(never)]
    pub fn bake_paged_counted_into_with(
        &self,
        fonts: &FontDb,
        raster: &mut RasterCtx,
        atlas: &mut PagedAtlas,
        draw_vertices: &mut Vec<api::Vertex>,
        draw_indices: &mut Vec<u16>,
        runs: &mut Vec<api::GlyphRun>,
        color: api::Color,
        origin_x: f32,
        origin_y: f32,
        device_scale: f32,
    ) {
        let run_start = runs.len();
        for run in &self.runs {
            let Some(font) = fonts.font(run.font_id) else {
                continue;
            };
            run.shape.bake_paged_counted_into_with(
                font,
                raster,
                atlas,
                draw_vertices,
                draw_indices,
                runs,
                color,
                origin_x + run.x_offset,
                origin_y,
                device_scale,
            );
        }
        coalesce_paged_runs(runs, run_start, draw_indices);
    }

    pub fn cursor_map_for_text(&self, text: &str) -> ShapedCursorMap {
        let boundaries = grapheme_byte_boundaries(text);
        let mut widths = vec![0.0_f32; boundaries.len()];
        for run in &self.runs {
            if run.byte_range.start > run.byte_range.end || run.byte_range.end > text.len() {
                continue;
            }
            let local = &text[run.byte_range.clone()];
            let local_boundaries = grapheme_byte_boundaries(local);
            let local_widths = run.shape.prefix_widths_for_boundaries(&local_boundaries);
            for (local_index, local_byte) in local_boundaries.iter().copied().enumerate() {
                let global_byte = run.byte_range.start.saturating_add(local_byte);
                let bucket = match boundaries.binary_search(&global_byte) {
                    Ok(bucket) => bucket,
                    Err(bucket) => bucket.min(boundaries.len().saturating_sub(1)),
                };
                if let Some(width) = widths.get_mut(bucket) {
                    *width = run.x_offset + local_widths.get(local_index).copied().unwrap_or(0.0);
                }
            }
        }
        let (downstream, upstream) =
            caret_positions_from_text_prefix_widths(text, &boundaries, widths, self.rtl);
        ShapedCursorMap::from_boundaries_and_affinity_widths(boundaries, downstream, upstream)
    }
}

impl TextShaper {
   pub fn shape<'a>(&mut self, font: &'a Font, font_id: usize, text: &str, px: f32) -> anyhow::Result<ShapeOutput<'a>>
   {
      let mut buf = UnicodeBuffer::new();
      buf.push_str(text);
      let (position_scale, glyphs) = font.with_rustybuzz_ref(|rb_face| {
         let position_scale = shaped_position_scale(px, rb_face.units_per_em());
         let glyphs = font.shape_buffer(rb_face, buf);
         (position_scale, glyphs)
      }).ok_or_else(|| anyhow::anyhow!("face"))?;
      Ok(ShapeOutput {
         font,
         font_id,
         glyphs,
         px,
         position_scale,
         rtl: text_base_direction_is_rtl(text),
      })
   }

    pub fn shape_with_fallback_fonts(
        &mut self,
        fonts: &FontDb,
        primary_id: usize,
        fallback_ids: &[usize],
        text: &str,
        px: f32,
    ) -> Option<FallbackShape> {
        if text.is_empty() {
            return Some(FallbackShape {
                runs: Vec::new(),
                width: 0.0,
                rtl: text_base_direction_is_rtl(text),
            });
        }
        let use_cache = self.fallback_context_matches(fonts, primary_id, fallback_ids, px);
        let boundaries = grapheme_byte_boundaries(text);
        let mut runs = Vec::with_capacity(fallback_ids.len().saturating_add(1));
        let mut run_font = primary_id;
        let mut run_start = 0usize;
        let mut pen = 0.0_f32;
        let mut first = true;

        for index in 0..boundaries.len().saturating_sub(1) {
            let start = boundaries[index];
            let end = boundaries[index + 1];
            let cluster = &text[start..end];
            let font_id = if use_cache
            {
               self.fallback_font_for_cluster(fonts, primary_id, fallback_ids, cluster)
            }
            else
            {
               fallback_font_for_cluster_uncached(fonts, primary_id, fallback_ids, cluster)
            };
            if first {
                run_font = font_id;
                run_start = start;
                first = false;
            } else if font_id != run_font {
                pen = self.append_fallback_shape_run(
                    fonts, run_font, text, run_start, start, px, pen, use_cache, &mut runs,
                )?;
                run_font = font_id;
                run_start = start;
            }
        }
        let width = self.append_fallback_shape_run(
            fonts,
            run_font,
            text,
            run_start,
            text.len(),
            px,
            pen,
            use_cache,
            &mut runs,
        )?;
        if !use_cache
        {
           self.install_fallback_context(fonts, primary_id, fallback_ids, px);
        }
        Some(FallbackShape { runs, width, rtl: text_base_direction_is_rtl(text) })
    }

    pub fn cursor_map_with_fallback_fonts(
        &mut self,
        fonts: &FontDb,
        primary_id: usize,
        fallback_ids: &[usize],
        text: &str,
        px: f32,
    ) -> Option<ShapedCursorMap> {
        Some(
            self.shape_with_fallback_fonts(fonts, primary_id, fallback_ids, text, px)?
                .cursor_map_for_text(text),
        )
    }

    fn append_fallback_shape_run(
        &mut self,
        fonts: &FontDb,
        font_id: usize,
        text: &str,
        start: usize,
        end: usize,
        px: f32,
        pen: f32,
        reuse_buffer: bool,
        runs: &mut Vec<FallbackShapeRun>,
    ) -> Option<f32> {
        if start >= end {
            return Some(pen);
        }
        let font = fonts.font(font_id)?;
        let run = &text[start..end];
        let shape = if reuse_buffer
        {
           self.shape_owned(font, font_id, run, px)?
        }
        else
        {
           self.shape(font, font_id, run, px).ok()?.to_owned_shape()
        };
        let width = shape.width();
        runs.push(FallbackShapeRun { font_id, byte_range: start..end, x_offset: pen, shape });
        Some(pen + width)
    }

   fn shape_owned(&mut self, font: &Font, font_id: usize, text: &str, px: f32) -> Option<OwnedShape>
   {
      font.rb_face.as_ref()?;
      let mut buffer = self.unicode_buffer.take().unwrap_or_else(UnicodeBuffer::new);
      buffer.push_str(text);
      let (position_scale, glyphs) = font.with_rustybuzz_ref(|rb_face| {
         let position_scale = shaped_position_scale(px, rb_face.units_per_em());
         let glyphs = font.shape_buffer(rb_face, buffer);
         (position_scale, glyphs)
      })?;
      let rtl = text_base_direction_is_rtl(text);
      let shape = owned_shape_from_glyph_buffer(font_id, px, position_scale, rtl, &glyphs);
      self.unicode_buffer = Some(glyphs.clear());
      Some(shape)
   }

    fn fallback_context_matches(&self, fonts: &FontDb, primary_id: usize, fallback_ids: &[usize], px: f32) -> bool
    {
       const FEATURE_KEY: u64 = 0;
       self.fallback_context.as_ref().is_some_and(|context| {
          context.font_generation == fonts.generation()
             && context.primary_id == primary_id
             && context.scale_bits == px.to_bits()
             && context.feature_key == FEATURE_KEY
             && context.fallback_ids == fallback_ids
       })
    }

    fn install_fallback_context(&mut self, fonts: &FontDb, primary_id: usize, fallback_ids: &[usize], px: f32)
    {
       const FEATURE_KEY: u64 = 0;
       self.coverage_cache.clear();
       self.fallback_scalar_cache.clear();
       self.fallback_cluster_cache.clear();
       let context = self.fallback_context.get_or_insert_with(|| FallbackCacheContext {
          font_generation: fonts.generation(),
          primary_id,
          scale_bits: px.to_bits(),
          feature_key: FEATURE_KEY,
          fallback_ids: Vec::new(),
       });
       context.font_generation = fonts.generation();
       context.primary_id = primary_id;
       context.scale_bits = px.to_bits();
       context.feature_key = FEATURE_KEY;
       context.fallback_ids.clear();
       context.fallback_ids.extend_from_slice(fallback_ids);
    }

    fn fallback_font_for_cluster(&mut self, fonts: &FontDb, primary_id: usize, fallback_ids: &[usize], cluster: &str) -> usize
    {
       let mut chars = cluster.chars();
       let first = chars.next();
       let scalar = first.filter(|_| chars.next().is_none());
       let cached = match scalar
       {
          Some(ch) => self.fallback_scalar_cache.get(&ch).copied(),
          None => self.fallback_cluster_cache.get(cluster).copied(),
       };
       if let Some(font_id) = cached
       {
          return font_id;
       }
       let mut font_id = primary_id;
       if !self.font_supports_cluster_cached(fonts, primary_id, cluster)
       {
          for fallback_id in fallback_ids.iter().copied()
          {
             if self.font_supports_cluster_cached(fonts, fallback_id, cluster)
             {
                font_id = fallback_id;
                break;
             }
          }
       }
       if self.fallback_scalar_cache.len().saturating_add(self.fallback_cluster_cache.len()) == FALLBACK_CACHE_CAPACITY
       {
          self.fallback_scalar_cache.clear();
          self.fallback_cluster_cache.clear();
       }
       match scalar
       {
          Some(ch) => {
             self.fallback_scalar_cache.insert(ch, font_id);
          }
          None => {
             self.fallback_cluster_cache.insert(Box::from(cluster), font_id);
          }
       }
       font_id
    }

    fn font_supports_cluster_cached(&mut self, fonts: &FontDb, font_id: usize, cluster: &str) -> bool
    {
       let font = match fonts.font(font_id)
       {
          Some(font) => font,
          None => return false,
       };
       let mut complete = true;
       let mut supported = true;
       for ch in cluster.chars()
       {
          match self.coverage_cache.get(&(font_id, ch)).copied()
          {
             Some(value) => supported &= value,
             None => complete = false,
          }
       }
       if complete
       {
          return supported;
       }
       let Ok(face) = TtfFace::parse(&font.data, 0) else
       {
          return false;
       };
       let missing = cluster.chars().filter(|ch| !self.coverage_cache.contains_key(&(font_id, *ch))).count();
       if self.coverage_cache.len().saturating_add(missing) > COVERAGE_CACHE_CAPACITY
       {
          self.coverage_cache.clear();
       }
       supported = true;
       for ch in cluster.chars()
       {
          let value = match self.coverage_cache.get(&(font_id, ch)).copied()
          {
             Some(value) => value,
             None => {
                let value = cluster_char_supported(&face, ch);
                self.coverage_cache.insert((font_id, ch), value);
                value
             }
          };
          supported &= value;
       }
       supported
    }
}

pub struct RasterCtx {
    scale: ScaleContext,
    image: Image,
}

impl Default for RasterCtx {
    fn default() -> Self {
        Self { scale: ScaleContext::new(), image: Image::new() }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ShapedGlyph {
    glyph_id: u16,
    cluster: u32,
    x_advance: f32,
    y_advance: f32,
    x_offset: f32,
    y_offset: f32,
}

#[derive(Clone, Debug)]
pub struct ShapedCursorMap {
    byte_boundaries: Vec<usize>,
    widths: Vec<f32>,
    upstream_widths: Vec<f32>,
    order: CursorMapOrder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaretAffinity {
    Upstream,
    Downstream,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CursorMapOrder {
    Ascending,
    Descending,
    Mixed,
}

impl ShapedCursorMap {
    #[must_use]
    pub fn from_text_and_widths(text: &str, widths: Vec<f32>) -> Self {
        Self::from_boundaries_and_widths(grapheme_byte_boundaries(text), widths)
    }

    #[must_use]
    pub fn from_boundaries_and_widths(
        mut byte_boundaries: Vec<usize>,
        mut widths: Vec<f32>,
    ) -> Self {
        if byte_boundaries.is_empty() {
            byte_boundaries.push(0);
        }
        normalize_cursor_widths(&mut widths, byte_boundaries.len());
        let order = classify_cursor_positions(&widths);
        Self { byte_boundaries, upstream_widths: widths.clone(), widths, order }
    }

    #[must_use]
    fn from_boundaries_and_affinity_widths(
        mut byte_boundaries: Vec<usize>,
        mut downstream_widths: Vec<f32>,
        mut upstream_widths: Vec<f32>,
    ) -> Self {
        if byte_boundaries.is_empty() {
            byte_boundaries.push(0);
        }
        normalize_cursor_widths(&mut downstream_widths, byte_boundaries.len());
        normalize_cursor_widths(&mut upstream_widths, byte_boundaries.len());
        let order = if cursor_affinity_widths_match(&downstream_widths, &upstream_widths) {
            classify_cursor_positions(&downstream_widths)
        } else {
            CursorMapOrder::Mixed
        };
        Self { byte_boundaries, widths: downstream_widths, upstream_widths, order }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.byte_boundaries.len().saturating_sub(1)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[must_use]
    pub fn byte_boundaries(&self) -> &[usize] {
        &self.byte_boundaries
    }

    #[must_use]
    pub fn widths(&self) -> &[f32] {
        &self.widths
    }

    #[must_use]
    pub fn byte_index(&self, cursor: usize) -> usize {
        self.byte_boundaries
            .get(cursor.min(self.len()))
            .copied()
            .unwrap_or_else(|| self.byte_boundaries.last().copied().unwrap_or(0))
    }

    #[must_use]
    pub fn byte_range(&self, range: Range<usize>) -> Range<usize> {
        self.byte_index(range.start)..self.byte_index(range.end)
    }

    #[must_use]
    pub fn width_at(&self, cursor: usize) -> f32 {
        self.width_at_with_affinity(cursor, CaretAffinity::Downstream)
    }

    #[must_use]
    pub fn width_at_with_affinity(&self, cursor: usize, affinity: CaretAffinity) -> f32 {
        let positions = match affinity {
            CaretAffinity::Upstream => &self.upstream_widths,
            CaretAffinity::Downstream => &self.widths,
        };
        positions
            .get(cursor.min(self.len()))
            .copied()
            .unwrap_or_else(|| positions.last().copied().unwrap_or(0.0))
    }

    #[must_use]
    pub fn cursor_for_x(&self, x: f32) -> usize {
        if self.is_empty() {
            return 0;
        }
        let last = self.len().min(self.widths.len().saturating_sub(1));
        let target = x.max(0.0);
        let positions = &self.widths[..=last];
        match self.order {
            CursorMapOrder::Ascending => return nearest_cursor_ascending(positions, target),
            CursorMapOrder::Descending => return nearest_cursor_descending(positions, target),
            CursorMapOrder::Mixed => {}
        }
        if !cursor_affinity_widths_match(&self.widths[..=last], &self.upstream_widths[..=last]) {
            return nearest_cursor_with_any_affinity(
                &self.widths[..=last],
                &self.upstream_widths[..=last],
                target,
            );
        }

        let mut best = 0usize;
        let mut best_dist = f32::INFINITY;
        for (index, width) in positions.iter().copied().enumerate() {
            let dist = (width - target).abs();
            if dist < best_dist {
                best = index;
                best_dist = dist;
            }
        }
        best
    }

    #[must_use]
    pub fn cursor_for_x_with_affinity(&self, x: f32, affinity: CaretAffinity) -> usize {
        if self.is_empty() {
            return 0;
        }
        let last = self.len().min(self.widths.len().saturating_sub(1));
        let target = x.max(0.0);
        let positions = match affinity {
            CaretAffinity::Upstream => &self.upstream_widths[..=last],
            CaretAffinity::Downstream => &self.widths[..=last],
        };
        nearest_cursor_for_affinity(positions, target, affinity)
    }
}

fn normalize_cursor_widths(widths: &mut Vec<f32>, len: usize) {
    if widths.len() < len {
        let last = widths.last().copied().unwrap_or(0.0);
        widths.resize(len, last);
    } else if widths.len() > len {
        widths.truncate(len);
    }
    if widths.is_empty() {
        widths.push(0.0);
    }
    if !widths[0].is_finite() {
        widths[0] = 0.0;
    }
    let mut last = widths[0];
    for width in widths.iter_mut().skip(1) {
        if width.is_finite() {
            last = *width;
        } else {
            *width = last;
        }
    }
}

fn cursor_affinity_widths_match(downstream: &[f32], upstream: &[f32]) -> bool {
    downstream.len() == upstream.len()
        && downstream
            .iter()
            .zip(upstream.iter())
            .all(|(left, right)| (*left - *right).abs() <= f32::EPSILON)
}

fn classify_cursor_positions(positions: &[f32]) -> CursorMapOrder {
    let mut ascending = true;
    let mut descending = true;
    for pair in positions.windows(2) {
        if pair[0] > pair[1] {
            ascending = false;
        }
        if pair[0] < pair[1] {
            descending = false;
        }
    }
    if ascending {
        CursorMapOrder::Ascending
    } else if descending {
        CursorMapOrder::Descending
    } else {
        CursorMapOrder::Mixed
    }
}

fn nearest_cursor_ascending(positions: &[f32], target: f32) -> usize {
    let last = positions.len().saturating_sub(1);
    let upper = positions.partition_point(|width| *width < target);
    let mut best = upper.min(last);
    if upper > 0 {
        let prior = upper - 1;
        let best_dist = (positions[best] - target).abs();
        let prior_dist = (positions[prior] - target).abs();
        if prior_dist <= best_dist {
            best = prior;
        }
    }
    best
}

fn nearest_cursor_descending(positions: &[f32], target: f32) -> usize {
    let last = positions.len().saturating_sub(1);
    let upper = positions.partition_point(|width| *width > target);
    let mut best = upper.min(last);
    if upper > 0 {
        let prior = upper - 1;
        let best_dist = (positions[best] - target).abs();
        let prior_dist = (positions[prior] - target).abs();
        if prior_dist <= best_dist {
            best = prior;
        }
    }
    best
}

fn nearest_cursor_for_affinity(positions: &[f32], target: f32, affinity: CaretAffinity) -> usize {
    let prefer_high_on_tie = matches!(affinity, CaretAffinity::Upstream);
    let mut best = 0usize;
    let mut best_dist = f32::INFINITY;
    for (index, width) in positions.iter().copied().enumerate() {
        let dist = (width - target).abs();
        if dist < best_dist
            || (dist == best_dist
                && ((prefer_high_on_tie && index > best) || (!prefer_high_on_tie && index < best)))
        {
            best = index;
            best_dist = dist;
        }
    }
    best
}

fn nearest_cursor_with_any_affinity(downstream: &[f32], upstream: &[f32], target: f32) -> usize {
    let mut best = 0usize;
    let mut best_dist = f32::INFINITY;
    for index in 0..downstream.len().min(upstream.len()) {
        for width in [downstream[index], upstream[index]] {
            let dist = (width - target).abs();
            if dist < best_dist || (dist == best_dist && index < best) {
                best = index;
                best_dist = dist;
            }
        }
    }
    best
}

#[derive(Clone, Debug)]
pub struct OwnedShape {
    font_id: usize,
    glyphs: Vec<ShapedGlyph>,
    px: f32,
    width: f32,
    rtl: bool,
}

impl OwnedShape {
    #[inline]
    pub fn width(&self) -> f32 {
        self.width
    }

    pub fn prefix_widths_for_boundaries(&self, boundaries: &[usize]) -> Vec<f32> {
        prefix_widths_from_clusters(
            boundaries,
            self.glyphs.iter().map(|glyph| (glyph.cluster as usize, glyph.x_advance)),
        )
    }

    pub fn cursor_map_for_text(&self, text: &str) -> ShapedCursorMap {
        let boundaries = grapheme_byte_boundaries(text);
        let widths = self.prefix_widths_for_boundaries(&boundaries);
        let (downstream, upstream) =
            caret_positions_from_text_prefix_widths(text, &boundaries, widths, self.rtl);
        ShapedCursorMap::from_boundaries_and_affinity_widths(boundaries, downstream, upstream)
    }

    pub fn cursor_map_for_boundaries(&self, byte_boundaries: Vec<usize>) -> ShapedCursorMap {
        let widths = caret_positions_from_prefix_widths(
            self.prefix_widths_for_boundaries(&byte_boundaries),
            self.rtl,
        );
        ShapedCursorMap::from_boundaries_and_widths(byte_boundaries, widths)
    }

    pub fn bake_into_with(
        &self,
        font: &Font,
        raster: &mut RasterCtx,
        atlas: &mut Atlas,
        draw_vertices: &mut Vec<api::Vertex>,
        draw_indices: &mut Vec<u16>,
        color: api::Color,
        atlas_handle: api::ImageHandle,
        origin_x: f32,
        origin_y: f32,
        device_scale: f32,
    ) -> api::GlyphRun {
        if self.rtl && !clusters_are_descending(self.glyphs.iter().map(|glyph| glyph.cluster)) {
            return bake_glyph_iter_into::<false, _>(
                font,
                self.font_id,
                self.px,
                self.glyphs.iter().rev().copied(),
                raster,
                atlas,
                draw_vertices,
                draw_indices,
                color,
                atlas_handle,
                origin_x,
                origin_y,
                device_scale,
            );
        }
        bake_glyphs_into::<false>(
            font,
            self.font_id,
            self.px,
            &self.glyphs,
            raster,
            atlas,
            draw_vertices,
            draw_indices,
            color,
            atlas_handle,
            origin_x,
            origin_y,
            device_scale,
        )
    }

    pub fn bake_paged_into_with(
        &self,
        font: &Font,
        raster: &mut RasterCtx,
        atlas: &mut PagedAtlas,
        draw_vertices: &mut Vec<api::Vertex>,
        draw_indices: &mut Vec<u16>,
        runs: &mut Vec<api::GlyphRun>,
        color: api::Color,
        origin_x: f32,
        origin_y: f32,
        device_scale: f32,
    ) {
        if self.rtl && !clusters_are_descending(self.glyphs.iter().map(|glyph| glyph.cluster)) {
            bake_paged_glyph_iter_into::<false, _>(
                font,
                self.font_id,
                self.px,
                self.glyphs.iter().rev().copied(),
                raster,
                atlas,
                draw_vertices,
                draw_indices,
                runs,
                color,
                origin_x,
                origin_y,
                device_scale,
            );
            return;
        }
        bake_paged_glyphs_into::<false>(
            font,
            self.font_id,
            self.px,
            &self.glyphs,
            raster,
            atlas,
            draw_vertices,
            draw_indices,
            runs,
            color,
            origin_x,
            origin_y,
            device_scale,
        );
    }

    #[doc(hidden)]
    #[cold]
    #[inline(never)]
    pub fn bake_counted_into_with(
        &self,
        font: &Font,
        raster: &mut RasterCtx,
        atlas: &mut Atlas,
        draw_vertices: &mut Vec<api::Vertex>,
        draw_indices: &mut Vec<u16>,
        color: api::Color,
        atlas_handle: api::ImageHandle,
        origin_x: f32,
        origin_y: f32,
        device_scale: f32,
    ) -> api::GlyphRun {
        if self.rtl && !clusters_are_descending(self.glyphs.iter().map(|glyph| glyph.cluster)) {
            return bake_glyph_iter_into::<true, _>(
                font,
                self.font_id,
                self.px,
                self.glyphs.iter().rev().copied(),
                raster,
                atlas,
                draw_vertices,
                draw_indices,
                color,
                atlas_handle,
                origin_x,
                origin_y,
                device_scale,
            );
        }
        bake_glyphs_into::<true>(
            font,
            self.font_id,
            self.px,
            &self.glyphs,
            raster,
            atlas,
            draw_vertices,
            draw_indices,
            color,
            atlas_handle,
            origin_x,
            origin_y,
            device_scale,
        )
    }

    #[doc(hidden)]
    #[cold]
    #[inline(never)]
    pub fn bake_paged_counted_into_with(
        &self,
        font: &Font,
        raster: &mut RasterCtx,
        atlas: &mut PagedAtlas,
        draw_vertices: &mut Vec<api::Vertex>,
        draw_indices: &mut Vec<u16>,
        runs: &mut Vec<api::GlyphRun>,
        color: api::Color,
        origin_x: f32,
        origin_y: f32,
        device_scale: f32,
    ) {
        if self.rtl && !clusters_are_descending(self.glyphs.iter().map(|glyph| glyph.cluster)) {
            bake_paged_glyph_iter_into::<true, _>(
                font,
                self.font_id,
                self.px,
                self.glyphs.iter().rev().copied(),
                raster,
                atlas,
                draw_vertices,
                draw_indices,
                runs,
                color,
                origin_x,
                origin_y,
                device_scale,
            );
            return;
        }
        bake_paged_glyphs_into::<true>(
            font,
            self.font_id,
            self.px,
            &self.glyphs,
            raster,
            atlas,
            draw_vertices,
            draw_indices,
            runs,
            color,
            origin_x,
            origin_y,
            device_scale,
        );
    }
}

fn owned_shape_from_glyph_buffer(font_id: usize, px: f32, position_scale: f32, rtl: bool, buffer: &RbGlyphs) -> OwnedShape
{
   let infos = buffer.glyph_infos();
   let positions = buffer.glyph_positions();
   let mut glyphs = Vec::with_capacity(infos.len());
   for (info, position) in infos.iter().zip(positions.iter())
   {
      glyphs.push(ShapedGlyph {
         glyph_id: info.glyph_id as u16,
         cluster: info.cluster,
         x_advance: position.x_advance as f32 * position_scale,
         y_advance: position.y_advance as f32 * position_scale,
         x_offset: position.x_offset as f32 * position_scale,
         y_offset: position.y_offset as f32 * position_scale,
      });
   }
   if rtl && clusters_are_descending(glyphs.iter().map(|glyph| glyph.cluster))
   {
      glyphs.reverse();
   }
   let width = glyphs.iter().map(|glyph| glyph.x_advance).sum();
   OwnedShape { font_id, glyphs, px, width, rtl }
}

pub struct ShapeOutput<'a> {
    font: &'a Font,
    font_id: usize,
    glyphs: RbGlyphs,
    px: f32,
    position_scale: f32,
    rtl: bool,
}

impl<'a> ShapeOutput<'a> {
    #[inline]
    pub fn width(&self) -> f32 {
        let mut width = 0.0_f32;
        for p in self.glyphs.glyph_positions() {
            width += p.x_advance as f32 * self.position_scale;
        }
        width
    }

    pub fn prefix_widths_for_boundaries(&self, boundaries: &[usize]) -> Vec<f32> {
        let glyphs = self.logical_glyphs();
        prefix_widths_from_clusters(
            boundaries,
            glyphs.iter().map(|glyph| (glyph.cluster as usize, glyph.x_advance)),
        )
    }

    pub fn cursor_map_for_text(&self, text: &str) -> ShapedCursorMap {
        let boundaries = grapheme_byte_boundaries(text);
        let widths = self.prefix_widths_for_boundaries(&boundaries);
        let (downstream, upstream) =
            caret_positions_from_text_prefix_widths(text, &boundaries, widths, self.rtl);
        ShapedCursorMap::from_boundaries_and_affinity_widths(boundaries, downstream, upstream)
    }

    pub fn cursor_map_for_boundaries(&self, byte_boundaries: Vec<usize>) -> ShapedCursorMap {
        let widths = caret_positions_from_prefix_widths(
            self.prefix_widths_for_boundaries(&byte_boundaries),
            self.rtl,
        );
        ShapedCursorMap::from_boundaries_and_widths(byte_boundaries, widths)
    }

    pub fn to_owned_shape(&self) -> OwnedShape {
        let glyphs = self.logical_glyphs();
        let width = glyphs.iter().map(|glyph| glyph.x_advance).sum();
        OwnedShape { font_id: self.font_id, glyphs, px: self.px, width, rtl: self.rtl }
    }

    fn raw_glyphs(&self) -> Vec<ShapedGlyph> {
        let infos = self.glyphs.glyph_infos();
        let poss = self.glyphs.glyph_positions();
        let mut glyphs = Vec::with_capacity(infos.len());
        for (info, pos) in infos.iter().zip(poss.iter()) {
            glyphs.push(ShapedGlyph {
                glyph_id: (info.glyph_id as u32) as u16,
                cluster: info.cluster,
                x_advance: pos.x_advance as f32 * self.position_scale,
                y_advance: pos.y_advance as f32 * self.position_scale,
                x_offset: pos.x_offset as f32 * self.position_scale,
                y_offset: pos.y_offset as f32 * self.position_scale,
            });
        }
        glyphs
    }

    fn logical_glyphs(&self) -> Vec<ShapedGlyph> {
        let mut glyphs = self.raw_glyphs();
        if self.rtl && clusters_are_descending(glyphs.iter().map(|glyph| glyph.cluster)) {
            glyphs.reverse();
        }
        glyphs
    }

    fn visual_glyphs(&self) -> Vec<ShapedGlyph> {
        let mut glyphs = self.raw_glyphs();
        if self.rtl && !clusters_are_descending(glyphs.iter().map(|glyph| glyph.cluster)) {
            glyphs.reverse();
        }
        glyphs
    }

    pub fn bake_into(
        &self,
        atlas: &mut Atlas,
        draw_vertices: &mut Vec<api::Vertex>,
        draw_indices: &mut Vec<u16>,
        color: api::Color,
        atlas_handle: api::ImageHandle,
        origin_x: f32,
        origin_y: f32,
        device_scale: f32,
    ) -> api::GlyphRun {
        let mut raster = RasterCtx::default();
        self.bake_into_with(
            &mut raster,
            atlas,
            draw_vertices,
            draw_indices,
            color,
            atlas_handle,
            origin_x,
            origin_y,
            device_scale,
        )
    }

    pub fn bake_into_with(
        &self,
        raster: &mut RasterCtx,
        atlas: &mut Atlas,
        draw_vertices: &mut Vec<api::Vertex>,
        draw_indices: &mut Vec<u16>,
        color: api::Color,
        atlas_handle: api::ImageHandle,
        origin_x: f32,
        origin_y: f32,
        device_scale: f32,
    ) -> api::GlyphRun {
        let glyphs = self.visual_glyphs();
        bake_glyphs_into::<false>(
            self.font,
            self.font_id,
            self.px,
            &glyphs,
            raster,
            atlas,
            draw_vertices,
            draw_indices,
            color,
            atlas_handle,
            origin_x,
            origin_y,
            device_scale,
        )
    }


    pub fn bake_paged_into_with(
        &self,
        raster: &mut RasterCtx,
        atlas: &mut PagedAtlas,
        draw_vertices: &mut Vec<api::Vertex>,
        draw_indices: &mut Vec<u16>,
        runs: &mut Vec<api::GlyphRun>,
        color: api::Color,
        origin_x: f32,
        origin_y: f32,
        device_scale: f32,
    ) {
        let glyphs = self.visual_glyphs();
        bake_paged_glyphs_into::<false>(
            self.font,
            self.font_id,
            self.px,
            &glyphs,
            raster,
            atlas,
            draw_vertices,
            draw_indices,
            runs,
            color,
            origin_x,
            origin_y,
            device_scale,
        );
    }
}

fn clusters_are_descending<I>(clusters: I) -> bool
where
    I: IntoIterator<Item = u32>,
{
    let mut prior = None;
    let mut descending = false;
    for cluster in clusters {
        if let Some(prior_cluster) = prior {
            if prior_cluster < cluster {
                return false;
            }
            if prior_cluster > cluster {
                descending = true;
            }
        }
        prior = Some(cluster);
    }
    descending
}

#[inline]
fn shaped_position_scale(px: f32, units_per_em: i32) -> f32
{
   if px.is_finite() && px > 0.0
   {
      px / units_per_em.max(1) as f32
   }
   else
   {
      0.0
   }
}

fn caret_positions_from_prefix_widths(mut widths: Vec<f32>, rtl: bool) -> Vec<f32> {
    if rtl {
        let total = widths.last().copied().unwrap_or(0.0);
        for width in &mut widths {
            *width = (total - *width).max(0.0);
        }
    }
    widths
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextDirection {
    Ltr,
    Rtl,
}

fn caret_positions_from_text_prefix_widths(
    text: &str,
    boundaries: &[usize],
    mut widths: Vec<f32>,
    rtl: bool,
) -> (Vec<f32>, Vec<f32>) {
    normalize_cursor_widths(&mut widths, boundaries.len());
    let directions = resolved_grapheme_directions(text, boundaries, rtl);
    if directions.len() + 1 != boundaries.len()
        || directions.windows(2).all(|pair| pair[0] == pair[1])
    {
        let positions = caret_positions_from_prefix_widths(widths, rtl);
        return (positions.clone(), positions);
    }

    let total_width = widths.last().copied().unwrap_or(0.0).max(0.0);
    let mut advances = Vec::with_capacity(directions.len());
    for index in 0..directions.len() {
        let start = widths.get(index).copied().unwrap_or(0.0);
        let end = widths.get(index + 1).copied().unwrap_or(start);
        advances.push((end - start).max(0.0));
    }

    let mut downstream = vec![f32::NAN; boundaries.len()];
    let mut upstream = vec![f32::NAN; boundaries.len()];
    let mut run_start_index = 0usize;
    let mut visual_pen = if rtl { total_width } else { 0.0 };
    while run_start_index < directions.len() {
        let run_dir = directions[run_start_index];
        let mut run_end_index = run_start_index + 1;
        while run_end_index < directions.len() && directions[run_end_index] == run_dir {
            run_end_index += 1;
        }

        let run_width: f32 = advances[run_start_index..run_end_index].iter().sum();
        let visual_start = if rtl {
            let start = (visual_pen - run_width).max(0.0);
            visual_pen = start;
            start
        } else {
            let start = visual_pen;
            visual_pen += run_width;
            start
        };

        let mut local_pen = 0.0_f32;
        for offset in 0..=run_end_index - run_start_index {
            let cursor = run_start_index + offset;
            let x = match run_dir {
                TextDirection::Ltr => visual_start + local_pen,
                TextDirection::Rtl => visual_start + run_width - local_pen,
            };
            if offset < run_end_index - run_start_index {
                downstream[cursor] = x;
                local_pen += advances[run_start_index + offset];
            }
            if offset > 0 {
                upstream[cursor] = x;
            }
        }

        run_start_index = run_end_index;
    }

    for index in 0..boundaries.len() {
        if !downstream[index].is_finite() {
            downstream[index] = if upstream[index].is_finite() { upstream[index] } else { 0.0 };
        }
        if !upstream[index].is_finite() {
            upstream[index] = downstream[index];
        }
    }

    (downstream, upstream)
}

fn resolved_grapheme_directions(text: &str, boundaries: &[usize], rtl: bool) -> Vec<TextDirection> {
    let base = if rtl { TextDirection::Rtl } else { TextDirection::Ltr };
    let mut current = base;
    let mut directions = Vec::with_capacity(boundaries.len().saturating_sub(1));
    for pair in boundaries.windows(2) {
        let cluster = &text[pair[0]..pair[1]];
        if let Some(direction) = grapheme_strong_direction(cluster) {
            current = direction;
        }
        directions.push(current);
    }
    directions
}

fn grapheme_strong_direction(cluster: &str) -> Option<TextDirection> {
    for ch in cluster.chars() {
        if is_rtl_strong(ch) {
            return Some(TextDirection::Rtl);
        }
        if is_ltr_strong(ch) {
            return Some(TextDirection::Ltr);
        }
    }
    None
}

fn cluster_char_supported(face: &TtfFace<'_>, ch: char) -> bool {
    ch.is_control()
        || ch.is_whitespace()
        || matches!(ch as u32, 0x200C..=0x200D | 0xFE00..=0xFE0F)
        || face.glyph_index(ch).is_some()
}

fn fallback_font_for_cluster_uncached(fonts: &FontDb, primary_id: usize, fallback_ids: &[usize], cluster: &str) -> usize
{
   if fonts.font_supports_cluster(primary_id, cluster)
   {
      return primary_id;
   }
   fallback_ids.iter().copied()
      .find(|font_id| fonts.font_supports_cluster(*font_id, cluster))
      .unwrap_or(primary_id)
}

fn text_base_direction_is_rtl(text: &str) -> bool {
    for ch in text.chars() {
        if is_rtl_strong(ch) {
            return true;
        }
        if is_ltr_strong(ch) {
            return false;
        }
    }
    false
}

fn is_ltr_strong(ch: char) -> bool {
    ch.is_ascii_alphabetic()
        || matches!(
            ch as u32,
            0x0041..=0x005A
                | 0x0061..=0x007A
                | 0x00C0..=0x02AF
                | 0x0370..=0x03FF
                | 0x0400..=0x052F
        )
}

fn is_rtl_strong(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0590..=0x08FF
            | 0xFB1D..=0xFDFF
            | 0xFE70..=0xFEFF
            | 0x10800..=0x10FFF
            | 0x1E800..=0x1EFFF
    )
}

fn prefix_widths_from_clusters<I>(boundaries: &[usize], glyphs: I) -> Vec<f32>
where
    I: IntoIterator<Item = (usize, f32)>,
{
    let mut widths = vec![0.0_f32; boundaries.len()];
    if boundaries.len() <= 1 {
        return widths;
    }

    let last = boundaries.last().copied().unwrap_or(0);
    let mut pending: Option<(usize, f32)> = None;

    for (cluster, advance) in glyphs {
        let cluster = cluster.min(last);
        if let Some((start, width)) = pending.as_mut() {
            if cluster == *start {
                *width += advance;
                continue;
            }
            let end = if cluster > *start { cluster } else { last };
            add_prefix_width(&mut widths, boundaries, end, *width);
        }
        pending = Some((cluster, advance));
    }

    if let Some((_, width)) = pending {
        add_prefix_width(&mut widths, boundaries, last, width);
    }

    let mut pen = 0.0_f32;
    for width in &mut widths {
        pen += *width;
        *width = pen;
    }
    widths[0] = 0.0;
    widths
}

fn grapheme_byte_boundaries(text: &str) -> Vec<usize> {
    let mut boundaries = Vec::new();
    fill_grapheme_byte_boundaries(text, &mut boundaries);
    boundaries
}

fn fill_grapheme_byte_boundaries(text: &str, boundaries: &mut Vec<usize>)
{
    boundaries.clear();
    if text.is_ascii() {
        boundaries.reserve(text.len() + 1);
        for index in 0..=text.len() {
            boundaries.push(index);
        }
        return;
    }
    for (index, _) in UnicodeSegmentation::grapheme_indices(text, true) {
        boundaries.push(index);
    }
    boundaries.push(text.len());
}

fn add_prefix_width(widths: &mut [f32], boundaries: &[usize], end: usize, width: f32) {
    let bucket = match boundaries.binary_search(&end) {
        Ok(bucket) => bucket.min(widths.len() - 1),
        Err(bucket) => bucket.min(widths.len() - 1),
    };
    widths[bucket] += width;
}

fn finish_paged_run(
    runs: &mut Vec<api::GlyphRun>,
    page_id: u32,
    v_start: u32,
    i_start: u32,
    draw_vertices: &[api::Vertex],
    draw_indices: &[u16],
    sdf: bool,
    color: api::Color,
) {
    let v_end = draw_vertices.len() as u32;
    let i_end = draw_indices.len() as u32;
    if v_end == v_start || i_end == i_start {
        return;
    }
    runs.push(api::GlyphRun {
        atlas: api::ImageHandle(0),
        atlas_revision: u64::from(page_id),
        vb: api::VertexSpan { offset: v_start, len: v_end - v_start },
        ib: api::IndexSpan { offset: i_start, len: i_end - i_start },
        sdf,
        color,
    });
}

fn coalesce_paged_runs(runs: &mut Vec<api::GlyphRun>, start: usize, indices: &mut [u16]) {
    let mut index = start.saturating_add(1);
    while index < runs.len() {
        let prior = runs[index - 1];
        let current = runs[index];
        let vertex_base = current.vb.offset.saturating_sub(prior.vb.offset);
        let compatible = prior.atlas == current.atlas
            && prior.atlas_revision == current.atlas_revision
            && prior.sdf == current.sdf
            && prior.color == current.color
            && prior.vb.offset.saturating_add(prior.vb.len) == current.vb.offset
            && prior.ib.offset.saturating_add(prior.ib.len) == current.ib.offset
            && vertex_base.saturating_add(current.vb.len) <= u16::MAX as u32;
        if !compatible {
            index += 1;
            continue;
        }
        let first = current.ib.offset as usize;
        let end = first.saturating_add(current.ib.len as usize).min(indices.len());
        let Some(base) = u16::try_from(vertex_base).ok() else {
            index += 1;
            continue;
        };
        for value in &mut indices[first..end] {
            *value = value.saturating_add(base);
        }
        runs[index - 1].vb.len = prior.vb.len.saturating_add(current.vb.len);
        runs[index - 1].ib.len = prior.ib.len.saturating_add(current.ib.len);
        runs.remove(index);
    }
}

#[inline]
fn bake_paged_glyphs_into<const COUNT_STATS: bool>(
    font: &Font,
    font_id: usize,
    px: f32,
    glyphs: &[ShapedGlyph],
    raster: &mut RasterCtx,
    atlas: &mut PagedAtlas,
    draw_vertices: &mut Vec<api::Vertex>,
    draw_indices: &mut Vec<u16>,
    runs: &mut Vec<api::GlyphRun>,
    color: api::Color,
    origin_x: f32,
    origin_y: f32,
    device_scale: f32,
) {
    bake_paged_glyph_iter_into::<COUNT_STATS, _>(font, font_id, px, glyphs.iter().copied(), raster, atlas, draw_vertices, draw_indices, runs, color, origin_x, origin_y, device_scale)
}

/// Bakes glyphs in the iterator's order, which lets right-to-left shapes bake in visual order
/// without copying their logical glyph storage.
fn bake_paged_glyph_iter_into<const COUNT_STATS: bool, I: ExactSizeIterator<Item = ShapedGlyph>>(
    font: &Font,
    font_id: usize,
    px: f32,
    glyphs: I,
    raster: &mut RasterCtx,
    atlas: &mut PagedAtlas,
    draw_vertices: &mut Vec<api::Vertex>,
    draw_indices: &mut Vec<u16>,
    runs: &mut Vec<api::GlyphRun>,
    color: api::Color,
    origin_x: f32,
    origin_y: f32,
    device_scale: f32,
) {
    // Swash outline coverage and GlyphRun sampling are A8 only.
    if atlas.bytes_per_pixel() != 1 || !px.is_finite() || px <= 0.0 {
        return;
    }
    let mut pen_x = 0.0_f32;
    let mut pen_y = 0.0_f32;
    let scale = normalized_device_scale(device_scale);
    // Preserve outline coverage at the target display resolution at every UI font size.
    let raster_scale = scale;
    let raster_px = (px * raster_scale).clamp(1.0, u16::MAX as f32).round();
    let ox = (origin_x * scale).round() / scale;
    let oy = (origin_y * scale).round() / scale;
    let mut scaler = None;
    let mut render = None;
    let mut current_run: Option<(u32, u32, u32)> = None;
    let mut glyph_cache_misses = 0_u64;
    let mut rasterizations = 0_u64;
    let glyph_cache_queries = glyphs.len() as u64;
    draw_vertices.reserve(glyphs.len().saturating_mul(4));
    draw_indices.reserve(glyphs.len().saturating_mul(6));
    let rgba = pack_rgba(color);
    let RasterCtx { scale: scale_context, image: img } = raster;

    for glyph in glyphs {
        let key = GlyphKey {
            font: font_id,
            gid: glyph.glyph_id,
            raster_px: raster_px as u16,
        };
        let mut cached = None;
        let next_clock = atlas.clock.wrapping_add(1);
        for page_index in 0..atlas.pages.len() {
            let page = &mut atlas.pages[page_index];
            if let Some(stored) = page.atlas.map.get_mut(&key) {
                stored.last_used = next_clock;
                let entry = stored.clone();
                debug_assert_ne!(entry.generation, 0);
                page.last_used = next_clock;
                page.pinned |= entry.w != 0 && entry.h != 0;
                cached = Some((page_index, entry));
                break;
            }
        }

        let (page_index, entry) = if let Some(cached) = cached {
            atlas.clock = next_clock;
            cached
        } else {
            glyph_cache_misses = glyph_cache_misses.wrapping_add(1);
            img.clear();
            if scaler.is_none() {
                let Some(fontref) = font.swash_ref() else {
                    pen_x += glyph.x_advance;
                    pen_y -= glyph.y_advance;
                    continue;
                };
                scaler = Some(
                    scale_context
                        .builder(fontref)
                        .size(raster_px)
                        .hint(true)
                        .normalized_coords(core::iter::empty::<i16>())
                        .variations(font.swash_variations())
                        .build(),
                );
            }
            let Some(scaler) = scaler.as_mut() else {
                pen_x += glyph.x_advance;
                pen_y -= glyph.y_advance;
                continue;
            };
            let render = render.get_or_insert_with(|| Render::new(&[Source::Outline]));
            rasterizations = rasterizations.wrapping_add(1);
            if !render.render_into(scaler, glyph.glyph_id, img) {
                let page = &mut atlas.pages[0];
                atlas.clock = atlas.clock.wrapping_add(1);
                let generation = page.next_slot_generation;
                page.next_slot_generation = page.next_slot_generation.wrapping_add(1).max(1);
                page.atlas.map.insert(key, GlyphAtlasEntry {
                    u: 0,
                    v: 0,
                    w: 0,
                    h: 0,
                    l: 0,
                    t: 0,
                    last_used: atlas.clock,
                    generation,
                });
                page.last_used = atlas.clock;
                pen_x += glyph.x_advance;
                pen_y -= glyph.y_advance;
                continue;
            }
            let w = img.placement.width.max(0);
            let h = img.placement.height.max(0);
            if w == 0 || h == 0 {
                let page = &mut atlas.pages[0];
                atlas.clock = atlas.clock.wrapping_add(1);
                let generation = page.next_slot_generation;
                page.next_slot_generation = page.next_slot_generation.wrapping_add(1).max(1);
                page.atlas.map.insert(key, GlyphAtlasEntry {
                    u: 0,
                    v: 0,
                    w: 0,
                    h: 0,
                    l: img.placement.left as i16,
                    t: img.placement.top as i16,
                    last_used: atlas.clock,
                    generation,
                });
                page.last_used = atlas.clock;
                pen_x += glyph.x_advance;
                pen_y -= glyph.y_advance;
                continue;
            }
            let (aw, ah) = (w as u32, h as u32);
            let Some((page_index, ax, ay)) = atlas.page_for_rect(aw, ah) else {
                pen_x += glyph.x_advance;
                pen_y -= glyph.y_advance;
                continue;
            };
            let page = &mut atlas.pages[page_index];
            for row in 0..ah as usize {
                let source = row * aw as usize;
                let destination = (ay as usize + row) * page.atlas.width as usize
                    + ax as usize;
                page.atlas.data[destination..destination + aw as usize]
                    .copy_from_slice(&img.data[source..source + aw as usize]);
            }
            page.mark_dirty(AtlasDirtyRect { x: ax, y: ay, w: aw, h: ah });
            atlas.clock = atlas.clock.wrapping_add(1);
            let generation = page.next_slot_generation;
            page.next_slot_generation = page.next_slot_generation.wrapping_add(1).max(1);
            let entry = GlyphAtlasEntry {
                u: ax as u16,
                v: ay as u16,
                w: aw as u16,
                h: ah as u16,
                l: img.placement.left as i16,
                t: img.placement.top as i16,
                last_used: atlas.clock,
                generation,
            };
            page.atlas.map.insert(key, entry.clone());
            page.last_used = atlas.clock;
            page.pinned = true;
            (page_index, entry)
        };

        if entry.w == 0 || entry.h == 0 {
            pen_x += glyph.x_advance;
            pen_y -= glyph.y_advance;
            continue;
        }
        let page_id = atlas.pages[page_index].id;
        let needs_run = current_run.map_or(true, |(current_page, v_start, _)| {
            current_page != page_id
                || (draw_vertices.len() as u32)
                    .saturating_sub(v_start)
                    .saturating_add(4)
                    > u16::MAX as u32
        });
        if needs_run {
            if let Some((prior_page, v_start, i_start)) = current_run.take() {
                finish_paged_run(
                    runs,
                    prior_page,
                    v_start,
                    i_start,
                    draw_vertices,
                    draw_indices,
                    false,
                    color,
                );
            }
            current_run = Some((page_id, draw_vertices.len() as u32, draw_indices.len() as u32));
        }
        let Some((_, v_start, _)) = current_run else {
            continue;
        };
        let run_vertex_base = (draw_vertices.len() as u32).saturating_sub(v_start);
        let gx = ox + pen_x + glyph.x_offset + entry.l as f32 / raster_scale;
        let gy = oy + pen_y - glyph.y_offset - entry.t as f32 / raster_scale;
        let gw = entry.w as f32 / raster_scale;
        let gh = entry.h as f32 / raster_scale;
        let atlas_w = atlas.width.max(1) as f32;
        let atlas_h = atlas.height.max(1) as f32;
        let u0 = entry.u as f32 / atlas_w;
        let v0 = entry.v as f32 / atlas_h;
        let u1 = (entry.u as f32 + entry.w as f32) / atlas_w;
        let v1 = (entry.v as f32 + entry.h as f32) / atlas_h;
        // One capacity check per glyph quad instead of one per vertex and index.
        draw_vertices.extend_from_slice(&[
            api::Vertex { x: gx, y: gy, u: u0, v: v0, rgba },
            api::Vertex { x: gx + gw, y: gy, u: u1, v: v0, rgba },
            api::Vertex { x: gx, y: gy + gh, u: u0, v: v1, rgba },
            api::Vertex { x: gx + gw, y: gy + gh, u: u1, v: v1, rgba },
        ]);
        let base = run_vertex_base as u16;
        draw_indices.extend_from_slice(&[
            base,
            (run_vertex_base + 1) as u16,
            (run_vertex_base + 2) as u16,
            (run_vertex_base + 2) as u16,
            (run_vertex_base + 1) as u16,
            (run_vertex_base + 3) as u16,
        ]);

        pen_x += glyph.x_advance;
        pen_y -= glyph.y_advance;
    }
    if let Some((page_id, v_start, i_start)) = current_run {
        finish_paged_run(
            runs,
            page_id,
            v_start,
            i_start,
            draw_vertices,
            draw_indices,
            false,
            color,
        );
    }
    if COUNT_STATS {
        if let Some(counters) = atlas.frame.counters.as_mut() {
            counters.glyph_cache_hits = counters
                .glyph_cache_hits
                .wrapping_add(glyph_cache_queries.saturating_sub(glyph_cache_misses));
            counters.glyph_cache_misses = counters.glyph_cache_misses.wrapping_add(glyph_cache_misses);
            counters.rasterizations = counters.rasterizations.wrapping_add(rasterizations);
        }
    }
}

#[inline]
fn bake_glyphs_into<const COUNT_STATS: bool>(
    font: &Font,
    font_id: usize,
    px: f32,
    glyphs: &[ShapedGlyph],
    raster: &mut RasterCtx,
    atlas: &mut Atlas,
    draw_vertices: &mut Vec<api::Vertex>,
    draw_indices: &mut Vec<u16>,
    color: api::Color,
    atlas_handle: api::ImageHandle,
    origin_x: f32,
    origin_y: f32,
    device_scale: f32,
) -> api::GlyphRun {
    bake_glyph_iter_into::<COUNT_STATS, _>(font, font_id, px, glyphs.iter().copied(), raster, atlas, draw_vertices, draw_indices, color, atlas_handle, origin_x, origin_y, device_scale)
}

/// Bakes glyphs in the iterator's order, which lets right-to-left shapes bake in visual order
/// without copying their logical glyph storage.
fn bake_glyph_iter_into<const COUNT_STATS: bool, I: ExactSizeIterator<Item = ShapedGlyph>>(
    font: &Font,
    font_id: usize,
    px: f32,
    glyphs: I,
    raster: &mut RasterCtx,
    atlas: &mut Atlas,
    draw_vertices: &mut Vec<api::Vertex>,
    draw_indices: &mut Vec<u16>,
    color: api::Color,
    atlas_handle: api::ImageHandle,
    origin_x: f32,
    origin_y: f32,
    device_scale: f32,
) -> api::GlyphRun {
    let v_start = draw_vertices.len() as u32;
    let i_start = draw_indices.len() as u32;
    if !px.is_finite() || px <= 0.0 {
        return api::GlyphRun {
            atlas: atlas_handle,
            atlas_revision: atlas.retained_revision(device_scale),
            vb: api::VertexSpan { offset: v_start, len: 0 },
            ib: api::IndexSpan { offset: i_start, len: 0 },
            sdf: false,
            color,
        };
    }
    let mut pen_x: f32 = 0.0;
    let mut pen_y: f32 = 0.0;
    let scale = normalized_device_scale(device_scale);
    // Preserve outline coverage at the target display resolution at every UI font size.
    let raster_scale = scale;
    let raster_px = (px * raster_scale).clamp(1.0, u16::MAX as f32).round();
    let ox = (origin_x * scale).round() / scale;
    let oy = (origin_y * scale).round() / scale;

    let mut scaler = None;
    let mut render = None;
    let protect_after_clock = atlas.clock;
    let mut glyph_cache_queries = glyphs.len() as u64;
    let mut glyph_cache_misses = 0_u64;
    let mut rasterizations = 0_u64;
    let RasterCtx { scale: scale_context, image: img } = raster;

    for (glyph_index, glyph) in glyphs.enumerate() {
        let key = GlyphKey {
            font: font_id,
            gid: glyph.glyph_id,
            raster_px: raster_px as u16,
        };
        let entry = if let Some(e) = atlas.map.get_mut(&key) {
            e.last_used = atlas.clock.wrapping_add(1);
            atlas.clock = e.last_used;
            e.clone()
        } else {
            if COUNT_STATS {
                glyph_cache_misses = glyph_cache_misses.wrapping_add(1);
            }
            img.clear();
            if scaler.is_none() {
                let Some(fontref) = font.swash_ref() else {
                    pen_x += glyph.x_advance;
                    pen_y -= glyph.y_advance;
                    continue;
                };
                scaler = Some(
                    scale_context
                        .builder(fontref)
                        .size(raster_px)
                        .hint(true)
                        .normalized_coords(core::iter::empty::<i16>())
                        .variations(font.swash_variations())
                        .build(),
                );
            }
            let Some(scaler) = scaler.as_mut() else {
                pen_x += glyph.x_advance;
                pen_y -= glyph.y_advance;
                continue;
            };
            let render = render.get_or_insert_with(|| Render::new(&[Source::Outline]));
            if COUNT_STATS {
                rasterizations = rasterizations.wrapping_add(1);
            }
            if !render.render_into(scaler, glyph.glyph_id, img) {
                cache_empty_glyph_entry(atlas, key, 0, 0);
                pen_x += glyph.x_advance;
                pen_y -= glyph.y_advance;
                continue;
            }
            let w = img.placement.width.max(0);
            let h = img.placement.height.max(0);
            if w == 0 || h == 0 {
                cache_empty_glyph_entry(
                    atlas,
                    key,
                    img.placement.left as i16,
                    img.placement.top as i16,
                );
                pen_x += glyph.x_advance;
                pen_y -= glyph.y_advance;
                continue;
            }
            let (aw, ah) = (w as u32, h as u32);
            let (ax, ay) = match atlas
                .alloc_rect(aw, ah)
                .or_else(|| {
                    if atlas.frame.eviction_locked {
                        None
                    } else {
                        atlas.evict_rect_for(aw, ah, protect_after_clock)
                    }
                })
            {
                Some(rc) => rc,
                None => {
                    pen_x += glyph.x_advance;
                    pen_y -= glyph.y_advance;
                    continue;
                }
            };
            for row in 0..ah as usize {
                let src_off = row * (aw as usize);
                let dst_y = (ay as usize) + row;
                let dst_off = (dst_y * (atlas.width as usize)) + (ax as usize);
                atlas.data[dst_off..dst_off + (aw as usize)]
                    .copy_from_slice(&img.data[src_off..src_off + (aw as usize)]);
            }
            atlas.mark_dirty(ax, ay, aw, ah);
            let e = GlyphAtlasEntry {
                u: ax as u16,
                v: ay as u16,
                w: aw as u16,
                h: ah as u16,
                l: img.placement.left as i16,
                t: img.placement.top as i16,
                last_used: atlas.clock.wrapping_add(1),
                generation: 1,
            };
            atlas.clock = e.last_used;
            atlas.map.insert(key, e.clone());
            e
        };
        if entry.w == 0 || entry.h == 0 {
            pen_x += glyph.x_advance;
            pen_y -= glyph.y_advance;
            continue;
        }

        let gx = ox + pen_x + glyph.x_offset + entry.l as f32 / raster_scale;
        let gy = oy + pen_y - glyph.y_offset - entry.t as f32 / raster_scale;
        let gw = entry.w as f32 / raster_scale;
        let gh = entry.h as f32 / raster_scale;

        let run_vertex_base = (draw_vertices.len() as u32).saturating_sub(v_start);
        if run_vertex_base.saturating_add(4) > u16::MAX as u32 {
            glyph_cache_queries = glyph_index.saturating_add(1) as u64;
            break;
        }

        let atlas_w = atlas.width.max(1) as f32;
        let atlas_h = atlas.height.max(1) as f32;
        let u0 = (entry.u as f32) / atlas_w;
        let v0 = (entry.v as f32) / atlas_h;
        let u1 = (entry.u as f32 + entry.w as f32) / atlas_w;
        let v1 = (entry.v as f32 + entry.h as f32) / atlas_h;
        let rgba = pack_rgba(color);

        push_v(draw_vertices, gx, gy, u0, v0, rgba);
        push_v(draw_vertices, gx + gw, gy, u1, v0, rgba);
        push_v(draw_vertices, gx, gy + gh, u0, v1, rgba);
        push_v(draw_vertices, gx + gw, gy + gh, u1, v1, rgba);
        push_i(draw_indices, run_vertex_base + 0, run_vertex_base + 1, run_vertex_base + 2);
        push_i(draw_indices, run_vertex_base + 2, run_vertex_base + 1, run_vertex_base + 3);

        pen_x += glyph.x_advance;
        pen_y -= glyph.y_advance;
    }

    if COUNT_STATS {
        if let Some(counters) = atlas.frame.counters.as_mut() {
            counters.glyph_cache_hits = counters
                .glyph_cache_hits
                .wrapping_add(glyph_cache_queries.saturating_sub(glyph_cache_misses));
            counters.glyph_cache_misses = counters.glyph_cache_misses.wrapping_add(glyph_cache_misses);
            counters.rasterizations = counters.rasterizations.wrapping_add(rasterizations);
        }
    }
    let v_end = draw_vertices.len() as u32;
    let i_end = draw_indices.len() as u32;
    api::GlyphRun {
        atlas: atlas_handle,
        atlas_revision: atlas.retained_revision(device_scale),
        vb: api::VertexSpan { offset: v_start, len: v_end - v_start },
        ib: api::IndexSpan { offset: i_start, len: i_end - i_start },
        sdf: false,
        color,
    }
}

#[inline]
fn normalized_device_scale(device_scale: f32) -> f32
{
   if device_scale.is_finite() && device_scale > 0.0 { device_scale } else { 1.0 }
}

fn cache_empty_glyph_entry(atlas: &mut Atlas, key: GlyphKey, left: i16, top: i16) {
    let e = GlyphAtlasEntry {
        u: 0,
        v: 0,
        w: 0,
        h: 0,
        l: left,
        t: top,
        last_used: atlas.clock.wrapping_add(1),
        generation: 1,
    };
    atlas.clock = e.last_used;
    atlas.map.insert(key, e);
}

fn pack_rgba(color: api::Color) -> u32 {
    color.pack_srgba8()
}

fn push_v(verts: &mut Vec<api::Vertex>, x: f32, y: f32, u: f32, v: f32, rgba: u32) {
    verts.push(api::Vertex { x, y, u, v, rgba });
}

fn push_i(indices: &mut Vec<u16>, a: u32, b: u32, c: u32) {
    indices.push(a as u16);
    indices.push(b as u16);
    indices.push(c as u16);
}

#[cfg(test)]
mod raster_tests
{
   use super::*;

   const LATIN_FONT: &[u8] = include_bytes!("../tests/fixtures/test_text_latin.ttf");
   const CJK_FONT: &[u8] = include_bytes!("../tests/fixtures/test_text_cjk.ttf");

   #[test]
   fn fallback_cache_invalidates_on_scale_and_stays_bounded()
   {
      let mut fonts = FontDb::default();
      let latin = fonts.add_font(Font::from_bytes(LATIN_FONT.to_vec()));
      let cjk = fonts.add_font(Font::from_bytes(CJK_FONT.to_vec()));
      let mut shaper = TextShaper::default();
      let text = "Latin 漢字";

      let _ = shaper.shape_with_fallback_fonts(&fonts, latin, &[cjk], text, 48.0);
      let _ = shaper.shape_with_fallback_fonts(&fonts, latin, &[cjk], text, 48.0);
      assert!(!shaper.coverage_cache.is_empty());
      assert!(!shaper.fallback_scalar_cache.is_empty());

      let _ = shaper.shape_with_fallback_fonts(&fonts, latin, &[cjk], text, 96.0);
      assert!(shaper.coverage_cache.is_empty());
      assert!(shaper.fallback_scalar_cache.is_empty());

      for index in 0..FALLBACK_CACHE_CAPACITY
      {
         let ch = char::from_u32(index as u32 + 1).expect("bounded scalar key");
         shaper.fallback_scalar_cache.insert(ch, latin);
      }
      let _ = shaper.fallback_font_for_cluster(&fonts, latin, &[cjk], "漢");
      assert_eq!(shaper.fallback_scalar_cache.len(), 1);
      assert!(shaper.fallback_cluster_cache.is_empty());
   }

   #[test]
   fn overflowing_dirty_strips_keep_append_semantics_on_the_published_page()
   {
      let font = Font::from_bytes(include_bytes!("../tests/fixtures/NotoSans-VF.ttf").to_vec());
      let mut shaper = TextShaper::default();
      let mut raster = RasterCtx::default();
      let mut paged = PagedAtlas::new(1024, 1024, 1);
      let (mut vertices, mut indices, mut runs) = (Vec::new(), Vec::new(), Vec::new());
      let color = api::Color::rgba(0.0, 0.0, 0.0, 1.0);
      let alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
      let mut bake = |paged: &mut PagedAtlas, px: f32| {
         let glyphs = shaper.shape(&font, 0, alphabet, px).unwrap().raw_glyphs();
         bake_paged_glyphs_into::<false>(&font, 0, px, &glyphs, &mut raster, paged, &mut vertices, &mut indices, &mut runs, color, 0.0, 0.0, 2.0);
      };
      bake(&mut paged, 15.0);
      let published_generation = paged.pages[0].generation;
      let published = paged.pages[0].atlas.data.clone();
      let published_glyphs = paged.pages[0].atlas.map.values()
         .filter(|entry| entry.w != 0 && entry.h != 0)
         .map(|entry| (u32::from(entry.u), u32::from(entry.v), u32::from(entry.w) + 1, u32::from(entry.h) + 1))
         .collect::<Vec<_>>();
      paged.clear_page_dirty(paged.pages[0].id);

      let mut px = 16.0;
      while px < 28.0
      {
         bake(&mut paged, px);
         px += 0.5;
      }
      let page = &paged.pages[0];
      let mut strips = page.atlas.map.values()
         .filter(|entry| entry.w != 0 && entry.h != 0)
         .map(|entry| entry.v)
         .collect::<Vec<_>>();
      strips.sort_unstable();
      strips.dedup();
      assert!(strips.len() > 17, "burst must span more strips than the page tracks: {}", strips.len());
      assert!(!page.full_republish);
      assert_eq!(page.generation, published_generation);
      assert!(page.dirty_rects.len() <= page.dirty_rects.capacity());

      let width = page.atlas.width as usize;
      let mut texture = published.clone();
      for rect in &page.dirty_rects
      {
         for (u, v, w, h) in &published_glyphs
         {
            let disjoint = rect.x >= u + w || u >= &(rect.x + rect.w) || rect.y >= v + h || v >= &(rect.y + rect.h);
            assert!(disjoint, "dirty rect {rect:?} overwrites published glyph texels at {u},{v} {w}x{h}");
         }
         for row in rect.y as usize .. (rect.y + rect.h) as usize
         {
            let span = row * width + rect.x as usize .. row * width + (rect.x + rect.w) as usize;
            texture[span.clone()].copy_from_slice(&page.atlas.data[span]);
         }
      }
      assert!(texture == page.atlas.data, "append uploads must reproduce the page");
   }

   #[test]
   fn cached_shape_plans_match_fresh_rustybuzz_plans_across_scripts()
   {
      let fonts = [
         Font::from_bytes(LATIN_FONT.to_vec()),
         Font::from_bytes(CJK_FONT.to_vec()),
         Font::from_bytes_with_variations(include_bytes!("../tests/fixtures/NotoSans-VF.ttf").to_vec(), &[FontVariation {tag: *b"wght", value: 700.0}]),
      ];
      let texts = ["Hello, wörld fi ffl", "漢字かな交じり", "مرحبا بالعالم", "שלום עולם", "नमस्ते", "12:30 — ok", "Latin 漢字 عربى", ""];
      for font in &fonts
      {
         // Shape every text twice so the second pass replays cached plans in a different order.
         for text in texts.iter().chain(texts.iter().rev())
         {
            font.with_rustybuzz_ref(|face| {
               let mut fresh = UnicodeBuffer::new();
               fresh.push_str(text);
               let expected = rustybuzz::shape(face, &[], fresh);
               let mut cached = UnicodeBuffer::new();
               cached.push_str(text);
               let actual = font.shape_buffer(face, cached);
               assert_eq!(actual.len(), expected.len(), "{text}");
               for (actual, expected) in actual.glyph_infos().iter().zip(expected.glyph_infos())
               {
                  assert_eq!((actual.glyph_id, actual.cluster), (expected.glyph_id, expected.cluster), "{text}");
               }
               for (actual, expected) in actual.glyph_positions().iter().zip(expected.glyph_positions())
               {
                  assert_eq!(
                     (actual.x_advance, actual.y_advance, actual.x_offset, actual.y_offset),
                     (expected.x_advance, expected.y_advance, expected.x_offset, expected.y_offset),
                     "{text}",
                  );
               }
            }).expect("fixture face");
         }
         assert!(font.shape_plans.lock().unwrap().len() <= SHAPE_PLAN_CACHE_LIMIT);
      }
   }

   #[test]
   fn retina_glyphs_preserve_the_font_rasterizers_exact_coverage()
   {
      let font = Font::from_bytes_with_variations(include_bytes!("../tests/fixtures/NotoSans-VF.ttf").to_vec(), &[FontVariation {tag: *b"wght", value: 700.0}]);
      for px in [23.0_f32, 24.0, 32.0, 64.0]
      {
         let mut shaper = TextShaper::default();
         let glyphs = shaper.shape(&font, 0, "Ágj", px).unwrap().raw_glyphs();
         let mut raster = RasterCtx::default();
         let mut paged = PagedAtlas::new(512, 512, 2);
         let mut atlas = Atlas::new(512, 512);
         let mut vertices = Vec::new();
         let mut indices = Vec::new();
         let mut runs = Vec::new();
         let color = api::Color::rgba(0.0, 0.0, 0.0, 1.0);
         bake_paged_glyphs_into::<false>(&font, 0, px, &glyphs, &mut raster, &mut paged, &mut vertices, &mut indices, &mut runs, color, 0.0, 0.0, 3.0);
         let direct = bake_glyphs_into::<false>(&font, 0, px, &glyphs, &mut raster, &mut atlas, &mut vertices, &mut indices, color, api::ImageHandle(1), 0.0, 0.0, 3.0);
         assert!(!direct.sdf && runs.iter().all(|run| !run.sdf));
         let mut context = ScaleContext::new();
         let mut scaler = context.builder(font.swash_ref().unwrap()).size(px * 3.0).hint(true).variations(font.swash_variations()).build();
         let render = Render::new(&[Source::Outline]);
         let mut reference = Image::new();
         for glyph in &glyphs
         {
            reference.clear();
            assert!(render.render_into(&mut scaler, glyph.glyph_id, &mut reference));
            assert!(reference.data.iter().any(|alpha| *alpha > 0 && *alpha < 255), "reference must exercise fractional edge coverage");
            let key = GlyphKey {font: 0, gid: glyph.glyph_id, raster_px: (px * 3.0) as u16};
            for coverage in [&atlas, &paged.pages[0].atlas]
            {
               let entry = coverage.map.get(&key).expect("physical-resolution glyph");
               assert_eq!((entry.w as u32, entry.h as u32), (reference.placement.width, reference.placement.height));
               assert_eq!(super::variation_cache_tests::glyph_pixels(coverage, entry), reference.data, "{px}pt glyph must retain exact outline coverage");
            }
         }
      }
   }
}
