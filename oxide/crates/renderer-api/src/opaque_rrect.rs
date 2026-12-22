//! Shared policy for drawing the fully covered interior of opaque rounded rects without blending,
//! and for squares that reach the render-target boundary.

use crate::RectF;

/// Physical pixels between a straight edge and the split interior. The edge ramp spans at most two
/// (`fwidth` where both axes change), so every interior pixel already has full coverage.
pub const OPAQUE_RRECT_EDGE_INSET_PX: f32 = 2.0;

/// Instance alpha that marks a rounded rect drawn as interior plus ring. Shaders repeat this value.
pub const OPAQUE_RRECT_SPLIT_ALPHA: f32 = 2.0;

/// Most instances one interior draw may move ahead of.
pub const OPAQUE_RRECT_RUN_MAX: usize = 64;

/// Smallest interior, in physical pixels, worth the extra draws.
const MIN_INTERIOR_PX: f32 = 16_384.0;

/// Whether an opaque rounded rect has enough fully covered interior to draw it without blending.
/// `inset` is `OPAQUE_RRECT_EDGE_INSET_PX` in the rect's own units. Every comparison fails for
/// non-finite input, which then keeps the single-quad path.
#[must_use]
#[inline]
pub fn opaque_rrect_splits(rect: RectF, radii: [f32; 4], alpha: f32, inset: f32) -> bool
{
   let scale = OPAQUE_RRECT_EDGE_INSET_PX / inset;
   let area_scale = scale * scale;
   if alpha != 1.0 || !(rect.w > 0.0 && rect.h > 0.0) || !(rect.w * rect.h * area_scale >= MIN_INTERIOR_PX)
      || !(rect.x + rect.y).is_finite() || !(radii[0] + radii[1] + radii[2] + radii[3]).is_finite()
   {
      return false;
   }
   let half = 0.5 * rect.w.min(rect.h);
   if !(half >= inset) {return false;}
   let corner = radii.into_iter().fold(0.0_f32, f32::max).min(half).max(inset);
   let bands = 2.0 * (rect.w - 2.0 * corner) * (corner - inset);
   let middle = (rect.w - 2.0 * inset) * (rect.h - 2.0 * corner);
   (bands + middle) * area_scale >= MIN_INTERIOR_PX
}

/// Whether the interior alone covers a `target`-sized surface, leaving its edge nothing to draw.
#[inline]
fn opaque_rrect_covers_target(rect: RectF, radii: [f32; 4], target: [f32; 2], inset: f32) -> bool
{
   radii == [0.0; 4] && rect.x <= -inset && rect.y <= -inset && rect.x + rect.w >= target[0] + inset && rect.y + rect.h >= target[1] + inset
}

/// Moves every side that sits on or just past the target boundary, and has square corners, clear of
/// it. The antialiased half of such a side would otherwise land inside the target and let what is
/// behind show through the outermost line of pixels.
#[must_use]
#[inline]
pub fn bleed_rrect_past_target(rect: RectF, radii: [f32; 4], target: [f32; 2], inset: f32) -> RectF
{
   let tolerance = inset / 64.0;
   let bleed = 2.0 * inset;
   let square = |a: usize, b: usize| radii[a] <= 0.0 && radii[b] <= 0.0;
   let (mut x0, mut y0, mut x1, mut y1) = (rect.x, rect.y, rect.x + rect.w, rect.y + rect.h);
   if !(x1 > x0 && y1 > y0) {return rect;}
   let mut moved = false;
   if x0 <= tolerance && x0 > -bleed && x1 > 0.0 && square(0, 3) {x0 = -bleed; moved = true;}
   if y0 <= tolerance && y0 > -bleed && y1 > 0.0 && square(0, 1) {y0 = -bleed; moved = true;}
   if x1 >= target[0] - tolerance && x1 < target[0] + bleed && x0 < target[0] && square(1, 2) {x1 = target[0] + bleed; moved = true;}
   if y1 >= target[1] - tolerance && y1 < target[1] + bleed && y0 < target[1] && square(2, 3) {y1 = target[1] + bleed; moved = true;}
   if moved {RectF::new(x0, y0, x1 - x0, y1 - y0)} else {rect}
}

/// Where one batched rounded rect blends, for deciding which interiors may draw ahead of it.
#[derive(Clone, Copy, Debug)]
pub struct BatchedRRect
{
   extent: [f32; 4],
   /// Bounds that hold only fully covered interior when the rect draws as interior plus ring.
   interior: Option<[f32; 4]>,
   /// The interior alone covers the render target, so the ring has nothing visible to draw.
   covers_target: bool,
}

impl BatchedRRect
{
   #[inline]
   #[must_use]
   pub fn new(rect: RectF, radii: [f32; 4], split: bool, target: [f32; 2], inset: f32) -> Self
   {
      let extent = [rect.x, rect.y, rect.x + rect.w, rect.y + rect.h];
      if !split {return Self {extent, interior: None, covers_target: false};}
      if opaque_rrect_covers_target(rect, radii, target, inset)
      {
         return Self {extent, interior: Some([f32::NEG_INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::INFINITY]), covers_target: true};
      }
      let corner = radii.into_iter().fold(0.0_f32, f32::max).max(inset);
      Self {extent, interior: Some([extent[0] + corner, extent[1] + corner, extent[2] - corner, extent[3] - corner]), covers_target: false}
   }

   /// Whether everything this rect blends stays clear of `later`, so the interior of `later` may
   /// draw first without changing a pixel.
   #[inline]
   #[must_use]
   pub fn lets_interior_pass(&self, later: &Self) -> bool
   {
      let other = later.extent;
      !(self.extent[0] <= other[2] && other[0] <= self.extent[2] && self.extent[1] <= other[3] && other[1] <= self.extent[3])
         || self.interior.is_some_and(|inner| inner[0] <= other[0] && inner[1] <= other[1] && inner[2] >= other[2] && inner[3] >= other[3])
   }

   /// Whether the rect draws as interior plus ring.
   #[inline]
   #[must_use]
   pub fn splits(&self) -> bool {self.interior.is_some()}

   #[inline]
   #[must_use]
   pub fn covers_target(&self) -> bool {self.covers_target}
}
