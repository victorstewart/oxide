//! `Oxide` Renderer API
#![forbid(unsafe_code)]
#![allow(clippy::all, clippy::pedantic)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::module_name_repetitions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]

use core::fmt;

mod effect_graph;
mod retained;
pub mod scene3d;

pub use effect_graph::{
   EffectGraphCapture, EffectGraphCaptureKind, EffectGraphEffect, EffectGraphEvent,
   EffectGraphEventKind,
   EffectGraphLoadAction, EffectGraphPass, EffectGraphPassReason, EffectGraphPlan,
   EffectGraphPyramid, EffectGraphPyramidSpec, EffectGraphRegion, EffectGraphResource,
   EffectGraphResourceKind, EffectGraphStats, EffectGraphStorage, EffectGraphStoreAction,
   EffectGraphTarget,
};

pub use retained::{
   ChunkIndexMode, RenderChunk, RenderChunkError, RenderChunkId, RenderChunkInstance,
   RenderChunkOrdering, RenderChunkRevisions, RenderChunkSequence, RenderCommandSpatial,
   RenderDynamicClip, RenderEffectDependency, RenderFallbackStats, RenderLayerInstance,
   RenderPaintSpan, RenderPropertySlot, RenderPropertySlotId, RenderPropertyValue,
   RenderResolvedInstance, RenderResourceDependency, RenderSnapshot, RenderSnapshotError,
   RenderSpatialBounds, RenderSpatialQueryStats,
};

// Opaque frame target used by Renderer implementations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameTarget;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct FrameToken(pub u64);

/// Optional per-frame damage regions in device-independent pixels (dp).
/// When provided, renderers may restrict work to these rectangles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Damage {
    pub rects: alloc::vec::Vec<RectI>,
}

// Geometry and basic graphics types
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Insets {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}
impl Insets {
    #[inline]
    #[must_use]
    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self { left, top, right, bottom }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl RectF {
    #[inline]
    #[must_use]
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
impl RectI {
    #[inline]
    #[must_use]
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}
impl Color {
   /// Creates a color from linear RGBA components.
   ///
   /// Components are stored unchanged. Use [`Color::from_srgba`] or
   /// [`Color::from_srgba8`] for standard sRGB input.
   #[inline]
   #[must_use]
   pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self
   {
      Self { r, g, b, a }
   }

   /// Creates a linear color from sRGB RGB components and a linear alpha component.
   ///
   /// Finite RGB inputs are not clamped. Values in `0.0..=1.0` use the standard
   /// sRGB transfer function; values outside that range use its sign-symmetric
   /// extension. Non-finite RGB inputs and alpha are stored unchanged.
   #[inline]
   #[must_use]
   pub fn from_srgba(r: f32, g: f32, b: f32, a: f32) -> Self
   {
      fn linear_component(value: f32) -> f32
      {
         if !value.is_finite()
         {
            return value;
         }

         let magnitude = value.abs();
         let linear = if magnitude <= 0.04045
         {
            magnitude / 12.92
         }
         else
         {
            ((magnitude + 0.055) / 1.055).powf(2.4)
         };
         linear.copysign(value)
      }

      Self::rgba(
         linear_component(r),
         linear_component(g),
         linear_component(b),
         a,
      )
   }

   /// Creates a linear color from 8-bit sRGB RGB components and an 8-bit linear alpha component.
   #[inline]
   #[must_use]
   pub fn from_srgba8(r: u8, g: u8, b: u8, a: u8) -> Self
   {
      const SCALE: f32 = 1.0 / 255.0;
      Self::from_srgba(r as f32 * SCALE, g as f32 * SCALE, b as f32 * SCALE, a as f32 * SCALE)
   }

    /// Packs clamped channels as `AABBGGRR`, with red in the least-significant byte.
    #[inline]
    #[must_use]
    pub fn pack_rgba8(self) -> u32 {
        fn channel(value: f32) -> u32 {
            if value.is_finite() {
                (value.clamp(0.0, 1.0) * 255.0).round() as u32
            } else {
                0
            }
        }

        channel(self.r)
            | (channel(self.g) << 8)
            | (channel(self.b) << 16)
            | (channel(self.a) << 24)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VisualEffect {
    UIKitDark,
    /// One draw command that collapses old Nametag iOS `PopupBlurBase` chrome.
    ///
    /// `blur_intensity` is the only blur-strength control exposed to callers:
    /// `0.0` disables blur and `1.0` requests the strongest reusable popup
    /// blur material. Renderer backends own the sigma, radius, downsample, and
    /// pass-planning details.
    ///
    /// `tint` is the caller-controlled material color. Its RGB channels are
    /// the overlay color; its alpha is the material opacity, not another blur
    /// strength control.
    DarkPopup {
        blur_intensity: f32,
        tint: Color,
    },
}

impl VisualEffect {
    #[inline]
    #[must_use]
    pub fn blur_intensity(self) -> f32 {
        match self {
            Self::UIKitDark => 1.0,
            Self::DarkPopup { blur_intensity, .. } => {
                if blur_intensity.is_finite() {
                    blur_intensity.clamp(0.0, 1.0)
                } else {
                    0.0
                }
            }
        }
    }

    #[inline]
    #[must_use]
    pub fn tint(self) -> Color {
        match self {
            Self::UIKitDark => Color::rgba(0.0, 0.0, 0.0, 0.90),
            Self::DarkPopup { tint, .. } => tint,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vertex {
    pub x: f32,
    pub y: f32,
    pub u: f32,
    pub v: f32,
    /// Packed `AABBGGRR`. On solid draws, zero inherits the draw's uniform color;
    /// every nonzero value is the final per-vertex color and is interpolated.
    pub rgba: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VertexSpan {
    pub offset: u32,
    pub len: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexSpan {
    pub offset: u32,
    pub len: u32,
}

#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImageHandle(pub u32);

/// Immutable texture-filtering behavior owned by a runtime image resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageSampling
{
   /// Interpolates neighboring texels when image geometry does not map one-to-one to the source.
   Linear,
   /// Selects the nearest texel without interpolation.
   Nearest,
}

impl Default for ImageSampling
{
   fn default() -> Self
   {
      Self::Linear
   }
}

pub trait RuntimeImageUploader
{
   fn create_a8(&mut self, width: u32, height: u32, data: &[u8], row_bytes: usize) -> ImageHandle;

   /// Publishes A8 texels that no previously issued draw can reference.
   ///
   /// The compatibility implementation uses a normal update. Backends with
   /// dependency-aware prepared caches can override this to preserve users of
   /// all previously published texels.
   fn append_a8(
      &mut self,
      handle: ImageHandle,
      x: u32,
      y: u32,
      width: u32,
      height: u32,
      data: &[u8],
      row_bytes: usize,
   )
   {
      self.update_a8(handle, x, y, width, height, data, row_bytes);
   }

   /// Releases a runtime A8 resource previously returned by this uploader.
   ///
   /// Uploaders without owned runtime resources retain a no-op implementation.
   fn release_a8(&mut self, _handle: ImageHandle)
   {
   }

   /// Attempts to create an sRGB texture from row-major RGBA8 bytes.
   ///
   /// Renderers without RGBA runtime uploads return `None`.
   fn try_create_rgba8(&mut self, width: u32, height: u32, data: &[u8], row_bytes: usize) -> Option<ImageHandle>
   {
      let _ = (width, height, data, row_bytes);
      None
   }

   /// Attempts to create an sRGB texture with an explicit sampling contract.
   ///
   /// Existing uploaders retain linear behavior. Backends must explicitly
   /// implement non-linear modes rather than silently rendering different
   /// pixels. The selected mode belongs to the returned resource for the
   /// lifetime of its handle.
   fn try_create_rgba8_sampled(&mut self, width: u32, height: u32, data: &[u8], row_bytes: usize, sampling: ImageSampling) -> Option<ImageHandle>
   {
      match sampling
      {
         ImageSampling::Linear => self.try_create_rgba8(width, height, data, row_bytes),
         ImageSampling::Nearest => None,
      }
   }

   /// Releases a runtime RGBA8 resource previously returned by this uploader.
   ///
   /// Uploaders without RGBA runtime resources retain a no-op implementation.
   fn release_rgba8(&mut self, _handle: ImageHandle)
   {
   }

   fn update_a8(
      &mut self,
      handle: ImageHandle,
      x: u32,
      y: u32,
      width: u32,
      height: u32,
      data: &[u8],
      row_bytes: usize,
   );
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphRun {
    pub atlas: ImageHandle,
    pub atlas_revision: u64,
    pub vb: VertexSpan,
    pub ib: IndexSpan,
    pub sdf: bool,
    pub color: Color,
}

// Render errors
#[derive(Debug, Clone)]
pub enum RenderError {
    DeviceLost,
    OutOfMemory,
    InvalidOperation(&'static str),
    ResourceNotFound(&'static str),
    Unsupported(&'static str),
    ShaderCompile(String),
    Io(String),
}
impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DeviceLost => write!(f, "device lost"),
            Self::OutOfMemory => write!(f, "out of memory"),
            Self::InvalidOperation(s) => write!(f, "invalid operation: {s}"),
            Self::ResourceNotFound(s) => write!(f, "resource not found: {s}"),
            Self::Unsupported(s) => write!(f, "unsupported: {s}"),
            Self::ShaderCompile(s) => write!(f, "shader compile error: {s}"),
            Self::Io(s) => write!(f, "io error: {s}"),
        }
    }
}
impl std::error::Error for RenderError {}

// Draw list and encoder API (crate-agnostic)
#[derive(Debug, Default, Clone, PartialEq)]
pub struct DrawList {
    pub items: alloc::vec::Vec<DrawCmd>,
    // Optional backing arrays for span-based draws. When present, spans
    // reference these arrays; encoders may fall back to immediate paths.
    pub vertices: alloc::vec::Vec<Vertex>,
    pub indices: alloc::vec::Vec<u16>,
}

impl DrawList {
    #[inline]
    #[must_use]
    pub fn text_atlas_revision_compatible(&self, atlas: ImageHandle, revision: u64) -> bool {
        self.text_atlas_revisions_compatible(&[(atlas, revision)])
    }

    #[must_use]
    pub fn text_atlas_revisions_compatible(&self, atlases: &[(ImageHandle, u64)]) -> bool {
        self.items.iter().all(|cmd| match cmd {
            DrawCmd::GlyphRun { run } => atlases
                .iter()
                .any(|(atlas, revision)| run.atlas == *atlas && run.atlas_revision == *revision),
            _ => true,
        })
    }
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum DrawCmd {
    // Layered rendering: render nested items into an offscreen texture, then composite.
    // Nested items appear between LayerBegin and LayerEnd and are not drawn directly to target.
    LayerBegin { id: u32, rect: RectF, dirty: bool },
    /// Like `LayerBegin`, but applies opacity once when the completed layer is composited.
    /// This preserves source-over blending between overlapping descendants.
    LayerBeginWithOpacity { id: u32, rect: RectF, dirty: bool, opacity: f32 },
    LayerEnd,
    Solid { vb: VertexSpan, ib: IndexSpan, color: Color },
    Image { tex: ImageHandle, dst: RectF, src: RectF, alpha: f32 },
    ImageMesh { tex: ImageHandle, vb: VertexSpan, ib: IndexSpan, alpha: f32 },
    GlyphRun { run: GlyphRun },
    RRect { rect: RectF, radii: [f32; 4], color: Color },
    NineSlice { tex: ImageHandle, rect: RectF, slice: Insets, alpha: f32 },
    Backdrop { rect: RectF, sigma: f32, tint: Color, alpha: f32 },
    VisualEffect { rect: RectF, effect: VisualEffect },
    // Platform camera background (iOS Metal: NV12 import). Renderer interprets this
    // as a request to composite the latest camera frame behind UI.
    // When unsupported on a platform, it is a no-op.
    CameraBg { rect: RectF, tint: Color, alpha: f32, grayscale: bool, blur: bool, sigma: f32 },
    Spinner { center: [f32; 2], atom: f32, alpha: f32 },
    ClipPush { rect: RectI },
    ClipPop,
}

pub trait RenderEncoder {
    fn set_viewport(&mut self, vp: RectF);
    fn set_clip(&mut self, scissor: RectI);
    fn draw_solid(&mut self, verts: &[Vertex], color: Color);
    fn draw_image(&mut self, img: ImageHandle, dst: RectF, src: RectF);
    fn draw_image_mesh(
        &mut self,
        img: ImageHandle,
        vertices: &[Vertex],
        _indices: &[u16],
        _alpha: f32,
    ) {
        let Some(bounds) = vertex_bounds(vertices) else {
            return;
        };
        self.draw_image(img, bounds, RectF::new(0.0, 0.0, 0.0, 0.0));
    }
    fn draw_rrect(&mut self, rect: RectF, radii: [f32; 4], color: Color);
    fn draw_nine_slice(&mut self, img: ImageHandle, rect: RectF, slice: Insets, alpha: f32);
    fn draw_backdrop(&mut self, rect: RectF, sigma: f32, tint: Color, alpha: f32);
    fn draw_visual_effect(&mut self, rect: RectF, effect: VisualEffect) {
        match effect {
            VisualEffect::UIKitDark | VisualEffect::DarkPopup { .. } => {
                let tint = effect.tint();
                const FALLBACK_MAX_BLUR_SIGMA: f32 = 72.0;
                self.draw_backdrop(
                    rect,
                    effect.blur_intensity() * FALLBACK_MAX_BLUR_SIGMA,
                    Color::rgba(tint.r, tint.g, tint.b, 1.0),
                    tint.a,
                );
            }
        }
    }
    fn draw_camera_bg(
        &mut self,
        _rect: RectF,
        _tint: Color,
        _alpha: f32,
        _grayscale: bool,
        _blur: bool,
        _sigma: f32,
    ) {
    }
    fn draw_spinner(&mut self, center: [f32; 2], atom: f32, alpha: f32);
    fn draw_glyph_run(&mut self, run: &GlyphRun);
    fn draw_glyph_run_resolved(&mut self, run: &GlyphRun, _vertices: &[Vertex], _indices: &[u16]) {
        self.draw_glyph_run(run);
    }
}

#[inline]
#[must_use]
fn vertex_bounds(vertices: &[Vertex]) -> Option<RectF> {
    let first = vertices.first()?;
    let mut x0 = first.x;
    let mut y0 = first.y;
    let mut x1 = first.x;
    let mut y1 = first.y;
    for vertex in &vertices[1..] {
        x0 = x0.min(vertex.x);
        y0 = y0.min(vertex.y);
        x1 = x1.max(vertex.x);
        y1 = y1.max(vertex.y);
    }
    let w = x1 - x0;
    let h = y1 - y0;
    (w > 0.0 && h > 0.0).then_some(RectF::new(x0, y0, w, h))
}

pub trait Renderer {
    fn device_caps(&self) -> DeviceCaps;
    fn begin_frame(&mut self, fb: &FrameTarget, damage: Option<&Damage>) -> FrameToken;
    fn encode_pass(&mut self, list: &DrawList);
    fn submit(&mut self, token: FrameToken) -> Result<(), RenderError>;
    fn resize(&mut self, w: u32, h: u32, scale: f32) -> Result<(), RenderError>;
}

// Exposed here to avoid circular deps (platform-api needs it for App::draw).
pub struct RenderContext<'a> {
    pub frame_id: u64,
    pub encoder: &'a mut dyn RenderEncoder,
}

// Minimal device caps subset duplicated here for renderer consumption.
// Full DeviceCaps is declared in platform-api; we expose a mirror to avoid a hard dep.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeviceCaps {
    pub max_framerate_hz: u32,
    pub supports_edr: bool,
    pub supports_msaa4x: bool,
    pub native_scale: f32,
}

extern crate alloc;
