//! Lit globe with raised regions, shared by every renderer backend.
//!
//! The renderer bakes each region's outline into a surface-space distance field
//! once per [`GlobeReliefSurface::revision`]. A frame then draws the globe in one
//! pass, so turning or zooming it never rebuilds geometry or fields. This module
//! owns the camera, light and color inputs and the one shader; a backend only
//! creates textures and encodes the passes.

use crate::{RectF, RenderError, SdrCompositing};

pub mod tuning;

/// The complete WGSL module: tuning constants, then the shader. Every backend
/// compiles this one source.
#[must_use]
pub fn wgsl_source() -> String
{
   tuning::wgsl_source() + include_str!("globe_relief/globe_relief.wgsl")
}

/// Regions one pass can raise. Draw further regions with extra passes that set
/// [`GlobeReliefPass::draw_sphere`] to `false`.
pub const GLOBE_RELIEF_MAX_REGIONS: usize = 4;
/// Area colors one pass can hold, including the reserved area `0`.
pub const GLOBE_RELIEF_MAX_AREAS: usize = 128;
/// Largest distance-field side a surface may request.
pub const GLOBE_RELIEF_MAX_FIELD_SIZE: u32 = 2048;
/// Outline subpixels per field texel and axis.
pub const GLOBE_RELIEF_OUTLINE_SCALE: u32 = 2;

/// Field space kept around a region for its shadow and glow, in radians.
const REGION_MARGIN: f32 = 0.40;
/// Viewport side at which light lines reach full width, in logical pixels.
const FULL_LINE_VIEWPORT: f32 = 482.0;
/// Halo distance beyond which the rim glow is invisible, in globe radii.
const HALO_REACH: f32 = 0.60;

/// One corner of an area triangle, in the globe's unit-sphere model space.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlobeReliefVertex
{
   pub position: [f32; 3],
   /// Index into [`GlobeReliefPass::area_colors`], from `1`.
   pub area: u32,
}

/// One raised region: a contiguous triangle range and the tangent frame its
/// distance field is baked in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlobeReliefRegion
{
   pub first_vertex: u32,
   pub vertex_count: u32,
   pub center: [f32; 3],
   pub east: [f32; 3],
   pub north: [f32; 3],
   /// Angular radius the field covers, in radians.
   pub extent: f32,
   /// Turn of the street-light grid about the region center, in radians.
   pub light_angle: f32,
   /// Selects this region's street-light pattern.
   pub light_seed: f32,
}

impl GlobeReliefRegion
{
   /// Frames a triangle range on its mean direction with room for its glow.
   #[must_use]
   pub fn framed(vertices: &[GlobeReliefVertex], first_vertex: u32, vertex_count: u32) -> Option<Self>
   {
      let start = first_vertex as usize;
      let range = vertices.get(start..start.checked_add(vertex_count as usize)?)?;
      let unit = |vertex: &GlobeReliefVertex| normalize(vertex.position.map(f64::from));
      let mut sum = [0.0; 3];
      for vertex in range
      {
         let point = unit(vertex)?;
         for axis in 0..3 { sum[axis] += point[axis]; }
      }
      let center = normalize(sum)?;
      let reference = if center[1].abs() < 0.999 { [0.0, 1.0, 0.0] } else { [1.0, 0.0, 0.0] };
      let east = normalize(cross(reference, center))?;
      let north = cross(center, east);
      let mut radius = 0.0_f64;
      for vertex in range
      {
         radius = radius.max(dot(unit(vertex)?, center).clamp(-1.0, 1.0).acos());
      }
      Some(Self {
         first_vertex,
         vertex_count,
         center: narrow(center),
         east: narrow(east),
         north: narrow(north),
         extent: (radius as f32 + REGION_MARGIN).min(2.8),
         light_angle: 0.0,
         light_seed: 0.0,
      })
   }

   /// Half side of the equal-area field plane.
   fn plane_half(&self) -> f32
   {
      2.0 * (self.extent * 0.5).sin()
   }
}

/// Region outlines. Equal revisions must describe equal vertices, regions and
/// field size; the renderer keeps the baked fields until the revision changes.
#[derive(Clone, Copy, Debug)]
pub struct GlobeReliefSurface<'a>
{
   pub revision: u64,
   pub vertices: &'a [GlobeReliefVertex],
   pub regions: &'a [GlobeReliefRegion],
   /// Side of each region's square distance field, in texels.
   pub field_size: u32,
}

/// Strength of each lighting layer, from `0.0` to `1.0`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GlobeReliefLook
{
   /// Colored light around the globe's outline.
   pub rim_light: f32,
   /// Height of the regions above the sea.
   pub raise: f32,
   /// Neon light along each region's coast.
   pub neon: f32,
   /// Reflections on the sea and the regions.
   pub polish: f32,
   /// Street lights across each region.
   pub city_lights: f32,
}

/// Linear-light colors of one region.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GlobeReliefRegionStyle
{
   /// Coast, wall and glow color.
   pub vivid_rgb: [f32; 3],
   /// Line between neighboring areas.
   pub seam_rgb: [f32; 3],
}

/// Raised discs on both poles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlobeReliefPoleCaps
{
   pub radius: f32,
   pub rgb: [f32; 3],
}

/// Draws the globe at this point in the frame, over what is already there.
#[derive(Clone, Copy, Debug)]
pub struct GlobeReliefPass<'a>
{
   pub viewport: RectF,
   pub surface: GlobeReliefSurface<'a>,
   /// Column-major perspective transform from the unit-sphere model to clip space.
   pub model_to_clip: [[f32; 4]; 4],
   pub styles: [GlobeReliefRegionStyle; GLOBE_RELIEF_MAX_REGIONS],
   /// Linear-light fill of each area; index `0` is unused.
   pub area_colors: &'a [[f32; 3]],
   pub pole_caps: Option<GlobeReliefPoleCaps>,
   pub look: GlobeReliefLook,
   /// Draws the sea and the rim light. Clear it on every pass after the first
   /// when one globe needs several passes.
   pub draw_sphere: bool,
}

/// Shader input for one region of a [`GlobeReliefPass`].
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GlobeReliefRegionUniform
{
   /// Unit direction, then the field plane's half side.
   pub center_half: [f32; 4],
   /// Unit direction, then the street-light seed.
   pub east_seed: [f32; 4],
   /// Unit direction, then the street-light turn.
   pub north_angle: [f32; 4],
   pub vivid: [f32; 4],
   pub seam: [f32; 4],
}

/// Shader input for a [`GlobeReliefPass`], identical on every backend.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlobeReliefUniform
{
   /// Eye position in globe radii, then `1.0` when the sphere is drawn.
   pub eye_sphere: [f32; 4],
   /// Ray direction at the viewport center, then the region count.
   pub ray_count: [f32; 4],
   /// Ray change toward clip `+x`, then radians per output pixel at the front.
   pub ray_x_pixel: [f32; 4],
   /// Ray change toward clip `+y`, then the light-line width in output pixels.
   pub ray_y_line: [f32; 4],
   /// Screen-right in model space, then the pole-cap radius.
   pub right_cap: [f32; 4],
   /// Screen-up in model space, then the halo's outer limit in globe radii.
   pub up_halo: [f32; 4],
   /// Toward the viewer in model space, then the field texel in plane units.
   pub toward_viewer: [f32; 4],
   /// Direction toward the light, then `1.0` when the target holds sRGB-encoded values.
   pub light_encoded: [f32; 4],
   /// Rim light, raise, neon, polish.
   pub look: [f32; 4],
   /// Pole-cap color, then city lights.
   pub cap_lights: [f32; 4],
   pub regions: [GlobeReliefRegionUniform; GLOBE_RELIEF_MAX_REGIONS],
   pub area_colors: [[f32; 4]; GLOBE_RELIEF_MAX_AREAS],
}

/// Shader input for baking one region's distance field.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GlobeReliefBakeUniform
{
   /// Unit direction, then the field plane's half side.
   pub center_half: [f32; 4],
   /// Unit direction, then the field side in texels.
   pub east_size: [f32; 4],
   /// Unit direction, then the smoothing deviation in texels.
   pub north_sigma: [f32; 4],
   /// Jump distance in texels, then the blur step along x and y.
   pub step: [f32; 4],
}

impl GlobeReliefBakeUniform
{
   #[must_use]
   pub fn new(region: &GlobeReliefRegion, field_size: u32) -> Self
   {
      let half = region.plane_half();
      let [cx, cy, cz] = region.center;
      let [ex, ey, ez] = region.east;
      let [nx, ny, nz] = region.north;
      Self {
         center_half: [cx, cy, cz, half],
         east_size: [ex, ey, ez, field_size as f32],
         north_sigma: [nx, ny, nz, tuning::BEVEL_SMOOTHING[0] * field_size as f32 / (2.0 * half)],
         step: [0.0; 4],
      }
   }

   #[must_use]
   pub fn with_jump(mut self, texels: u32) -> Self
   {
      self.step = [texels as f32, 0.0, 0.0, 0.0];
      self
   }

   #[must_use]
   pub fn with_blur(mut self, x: f32, y: f32) -> Self
   {
      self.step = [0.0, x, y, 0.0];
      self
   }
}

/// Jump-flood distances for a field side, largest first. Together they reach
/// about half the field, as far as any glow or shadow looks.
pub fn globe_relief_jumps(field_size: u32) -> impl Iterator<Item = u32>
{
   core::iter::successors(Some(field_size.next_power_of_two() / 4), |jump| Some(jump / 2))
      .take_while(|&jump| jump != 0)
}

/// Work items along each axis of a bake step's workgroup.
pub const GLOBE_RELIEF_WORKGROUP: u32 = 8;

/// Bytes in one row of a bake's cell buffer: one cell per outline subpixel or
/// area texel, padded so the row can be copied to or from a texture.
#[must_use]
pub const fn globe_relief_cell_stride(size: u32) -> u32
{
   size.next_multiple_of(256)
}

/// Bytes in one row of a bake's field buffer: eight per texel, padded likewise.
#[must_use]
pub const fn globe_relief_field_stride(size: u32) -> u32
{
   (size * 8).next_multiple_of(256)
}

impl GlobeReliefPass<'_>
{
   /// Checks the pass before a backend allocates or encodes anything for it.
   pub fn validate(&self) -> Result<(), RenderError>
   {
      let surface = &self.surface;
      if surface.regions.is_empty() || surface.regions.len() > GLOBE_RELIEF_MAX_REGIONS
      {
         return Err(RenderError::InvalidOperation("globe relief needs one to four regions"));
      }
      if !(16..=GLOBE_RELIEF_MAX_FIELD_SIZE).contains(&surface.field_size)
      {
         return Err(RenderError::InvalidOperation("globe relief field size is out of range"));
      }
      if self.area_colors.len() > GLOBE_RELIEF_MAX_AREAS
      {
         return Err(RenderError::InvalidOperation("globe relief has too many areas"));
      }
      let in_range = |region: &GlobeReliefRegion| {
         region.vertex_count != 0
            && region.vertex_count % 3 == 0
            && region.first_vertex.checked_add(region.vertex_count)
               .is_some_and(|end| end as usize <= surface.vertices.len())
      };
      if !surface.regions.iter().all(in_range)
      {
         return Err(RenderError::InvalidOperation("globe relief regions must be whole triangles"));
      }
      if !(self.viewport.w > 0.0 && self.viewport.h > 0.0)
      {
         return Err(RenderError::InvalidOperation("globe relief viewport is empty"));
      }
      Ok(())
   }

   /// Builds the shader input for a target with `scale` pixels per logical pixel.
   pub fn uniform(&self, scale: f32, compositing: SdrCompositing) -> Result<GlobeReliefUniform, RenderError>
   {
      const CAMERA: RenderError = RenderError::InvalidOperation("globe relief camera is not a perspective view");
      let inverse = invert(self.model_to_clip.map(|column| column.map(f64::from))).ok_or(CAMERA)?;
      let at = |x: f64, y: f64, z: f64, w: f64| {
         let p = core::array::from_fn::<f64, 4, _>(|row| {
            inverse[0][row] * x + inverse[1][row] * y + inverse[2][row] * z + inverse[3][row] * w
         });
         (p[3].abs() > 1.0e-12).then(|| [p[0] / p[3], p[1] / p[3], p[2] / p[3]])
      };
      // The eye is the only point a perspective transform maps to w = 0 on the
      // view axis, and points of equal clip depth form a plane across the view.
      let eye = at(0.0, 0.0, 1.0, 0.0).ok_or(CAMERA)?;
      let middle = sub(at(0.0, 0.0, 0.9, 1.0).ok_or(CAMERA)?, eye);
      let ray_x = sub(sub(at(1.0, 0.0, 0.9, 1.0).ok_or(CAMERA)?, eye), middle);
      let ray_y = sub(sub(at(0.0, 1.0, 0.9, 1.0).ok_or(CAMERA)?, eye), middle);
      let depth = dot(middle, middle).sqrt();
      let distance = dot(eye, eye).sqrt();
      let right = normalize(ray_x).ok_or(CAMERA)?;
      let up = normalize(ray_y).ok_or(CAMERA)?;
      let toward_viewer = normalize(middle.map(|value| -value)).ok_or(CAMERA)?;
      let light_view = normalize([0, 1, 2].map(|axis| f64::from(tuning::LIGHT_DIRECTION[axis]))).ok_or(CAMERA)?;
      if !(depth.is_finite() && distance > 1.0) { return Err(CAMERA); }
      let light: [f64; 3] = core::array::from_fn(|axis| {
         right[axis] * light_view[0] + up[axis] * light_view[1] + toward_viewer[axis] * light_view[2]
      });
      // Fade the halo out where the viewport cuts it, so no straight edge shows.
      let edge_gap = [ray_x, ray_y, ray_x.map(|v| -v), ray_y.map(|v| -v)].into_iter().map(|side| {
         let ray: [f64; 3] = core::array::from_fn(|axis| middle[axis] + side[axis]);
         let along = dot(eye, ray) / dot(ray, ray).sqrt();
         (distance * distance - along * along).max(0.0).sqrt() - 1.0
      }).fold(f64::INFINITY, f64::min);
      let halo = if edge_gap > 0.0 { (edge_gap as f32).min(HALO_REACH) } else { HALO_REACH };
      let width = (self.viewport.w * scale).max(1.0);
      let pixel = (distance - 1.0) * dot(ray_x, ray_x).sqrt() / depth * 2.0 / f64::from(width);
      let line = scale * (self.viewport.w.min(self.viewport.h) / FULL_LINE_VIEWPORT).clamp(0.55, 1.0);
      let vec4 = |[x, y, z]: [f64; 3], w: f32| [x as f32, y as f32, z as f32, w];
      let caps = self.pole_caps.unwrap_or(GlobeReliefPoleCaps { radius: 0.0, rgb: [0.0; 3] });
      let unit = |value: f32| value.clamp(0.0, 1.0);

      let mut regions = [GlobeReliefRegionUniform::default(); GLOBE_RELIEF_MAX_REGIONS];
      for ((out, region), style) in regions.iter_mut().zip(self.surface.regions).zip(&self.styles)
      {
         let with = |[x, y, z]: [f32; 3], w: f32| [x, y, z, w];
         *out = GlobeReliefRegionUniform {
            center_half: with(region.center, region.plane_half()),
            east_seed: with(region.east, region.light_seed),
            north_angle: with(region.north, region.light_angle),
            vivid: with(style.vivid_rgb, 0.0),
            seam: with(style.seam_rgb, 0.0),
         };
      }
      let mut area_colors = [[0.0; 4]; GLOBE_RELIEF_MAX_AREAS];
      for (out, &[r, g, b]) in area_colors.iter_mut().zip(self.area_colors) { *out = [r, g, b, 1.0]; }
      Ok(GlobeReliefUniform {
         eye_sphere: vec4(eye, if self.draw_sphere { 1.0 } else { 0.0 }),
         ray_count: vec4(middle.map(|v| v / depth), self.surface.regions.len() as f32),
         ray_x_pixel: vec4(ray_x.map(|v| v / depth), pixel as f32),
         ray_y_line: vec4(ray_y.map(|v| v / depth), line),
         right_cap: vec4(right, caps.radius.max(0.0)),
         up_halo: vec4(up, halo),
         toward_viewer: vec4(toward_viewer, self.surface.field_size as f32),
         light_encoded: vec4(light, if compositing == SdrCompositing::SrgbSourceOver { 1.0 } else { 0.0 }),
         look: [unit(self.look.rim_light), unit(self.look.raise), unit(self.look.neon), unit(self.look.polish)],
         cap_lights: [caps.rgb[0], caps.rgb[1], caps.rgb[2], unit(self.look.city_lights)],
         regions,
         area_colors,
      })
   }
}

impl GlobeReliefUniform
{
   /// The input as the consecutive 32-bit floats the shader reads.
   pub fn floats(&self) -> impl Iterator<Item = f32> + '_
   {
      [
         self.eye_sphere, self.ray_count, self.ray_x_pixel, self.ray_y_line, self.right_cap,
         self.up_halo, self.toward_viewer, self.light_encoded, self.look, self.cap_lights,
      ].into_iter()
         .chain(self.regions.iter().flat_map(|region| {
            [region.center_half, region.east_seed, region.north_angle, region.vivid, region.seam]
         }))
         .chain(self.area_colors.iter().copied())
         .flatten()
   }
}

impl GlobeReliefBakeUniform
{
   /// The input as the consecutive 32-bit floats the shader reads.
   pub fn floats(&self) -> impl Iterator<Item = f32> + '_
   {
      [self.center_half, self.east_size, self.north_sigma, self.step].into_iter().flatten()
   }
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3]
{
   [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn normalize(v: [f64; 3]) -> Option<[f64; 3]>
{
   let length = dot(v, v).sqrt();
   (length.is_finite() && length > 1.0e-9).then(|| v.map(|value| value / length))
}

fn narrow(v: [f64; 3]) -> [f32; 3] { v.map(|value| value as f32) }

/// Inverts a column-major matrix by Gauss-Jordan elimination with pivoting.
fn invert(matrix: [[f64; 4]; 4]) -> Option<[[f64; 4]; 4]>
{
   let mut rows: [[f64; 8]; 4] = core::array::from_fn(|row| {
      core::array::from_fn(|column| {
         if column < 4 { matrix[column][row] } else { f64::from(u8::from(column - 4 == row)) }
      })
   });
   for column in 0..4
   {
      let pivot = (column..4).max_by(|&a, &b| rows[a][column].abs().total_cmp(&rows[b][column].abs()))?;
      if !(rows[pivot][column].abs() > 1.0e-12) { return None; }
      rows.swap(column, pivot);
      let scale = rows[column][column];
      for value in &mut rows[column] { *value /= scale; }
      let source = rows[column];
      for (row, values) in rows.iter_mut().enumerate()
      {
         if row == column { continue; }
         let factor = values[column];
         for (value, from) in values.iter_mut().zip(source) { *value -= factor * from; }
      }
   }
   Some(core::array::from_fn(|column| core::array::from_fn(|row| rows[row][column + 4])))
}

#[cfg(test)]
mod tests
{
   use super::*;
   use crate::scene3d;

   fn vertices() -> Vec<GlobeReliefVertex>
   {
      [[0.0, 0.1, 1.0], [-0.1, -0.1, 1.0], [0.1, -0.1, 1.0]]
         .map(|position| GlobeReliefVertex { position, area: 1 }).to_vec()
   }

   /// A camera on the equator at `eye`, looking at the globe's center.
   fn pass<'a>(vertices: &'a [GlobeReliefVertex], regions: &'a [GlobeReliefRegion], eye: [f64; 3]) -> GlobeReliefPass<'a>
   {
      let back = normalize(eye).unwrap();
      let right = cross([0.0, 1.0, 0.0], back);
      let rows = [right, [0.0, 1.0, 0.0], back];
      let projection = scene3d::perspective(32.0_f32.to_radians(), 1.0, 0.05, 20.0);
      let model_to_clip = core::array::from_fn(|column| {
         let view: [f64; 4] = core::array::from_fn(|row| match (row, column)
         {
            (3, _) => f64::from(u8::from(column == 3)),
            (_, 3) => -dot(rows[row], eye),
            _ => rows[row][column],
         });
         core::array::from_fn(|row| (0..4).map(|k| projection[k][row] * view[k] as f32).sum())
      });
      GlobeReliefPass {
         viewport: RectF::new(0.0, 0.0, 300.0, 300.0),
         surface: GlobeReliefSurface { revision: 1, vertices, regions, field_size: 256 },
         model_to_clip,
         styles: [GlobeReliefRegionStyle::default(); GLOBE_RELIEF_MAX_REGIONS],
         area_colors: &[[0.0; 3], [1.0, 0.5, 0.25]],
         pole_caps: None,
         look: GlobeReliefLook::default(),
         draw_sphere: true,
      }
   }

   fn close(actual: &[f32], expected: &[f32])
   {
      for (a, b) in actual.iter().zip(expected) { assert!((a - b).abs() < 2.0e-3, "{actual:?} != {expected:?}"); }
   }

   #[test]
   fn uniform_recovers_the_camera_from_its_clip_transform()
   {
      let vertices = vertices();
      let regions = [GlobeReliefRegion::framed(&vertices, 0, 3).unwrap()];
      let uniform = pass(&vertices, &regions, [0.0, 0.0, 4.0]).uniform(2.0, SdrCompositing::SrgbSourceOver).unwrap();
      let slope = 16.0_f32.to_radians().tan();
      close(&uniform.eye_sphere, &[0.0, 0.0, 4.0, 1.0]);
      close(&uniform.ray_count, &[0.0, 0.0, -1.0, 1.0]);
      close(&uniform.ray_x_pixel, &[slope, 0.0, 0.0, 3.0 * slope * 2.0 / 600.0]);
      close(&uniform.ray_y_line[..3], &[0.0, slope, 0.0]);
      close(&uniform.toward_viewer[..3], &[0.0, 0.0, 1.0]);

      let side = pass(&vertices, &regions, [4.0, 0.0, 0.0]).uniform(2.0, SdrCompositing::SrgbSourceOver).unwrap();
      close(&side.eye_sphere, &[4.0, 0.0, 0.0, 1.0]);
      close(&side.right_cap[..3], &[0.0, 0.0, -1.0]);
      close(&side.up_halo[..3], &[0.0, 1.0, 0.0]);
   }

   #[test]
   fn uniform_floats_match_the_declared_layout()
   {
      let vertices = vertices();
      let regions = [GlobeReliefRegion::framed(&vertices, 0, 3).unwrap()];
      let uniform = pass(&vertices, &regions, [0.0, 0.0, 4.0]).uniform(1.0, SdrCompositing::SrgbSourceOver).unwrap();
      let floats = uniform.floats().collect::<Vec<_>>();
      assert_eq!(floats.len() * 4, core::mem::size_of::<GlobeReliefUniform>());
      assert!(floats.len() * 4 <= 4096, "Metal copies at most 4 KiB of inline shader data");
      assert_eq!(floats[floats.len() - GLOBE_RELIEF_MAX_AREAS * 4 + 4..][..4], [1.0, 0.5, 0.25, 1.0]);
      let bake = GlobeReliefBakeUniform::new(&regions[0], 256).with_jump(8);
      assert_eq!(bake.floats().count() * 4, core::mem::size_of::<GlobeReliefBakeUniform>());
   }

   #[test]
   fn a_region_frame_covers_its_outline_and_glow()
   {
      let vertices = vertices();
      let region = GlobeReliefRegion::framed(&vertices, 0, 3).unwrap();
      let center = region.center.map(f64::from);
      assert!(dot(center, region.east.map(f64::from)).abs() < 1.0e-6);
      assert!(dot(center, region.north.map(f64::from)).abs() < 1.0e-6);
      for vertex in &vertices
      {
         let angle = dot(normalize(vertex.position.map(f64::from)).unwrap(), center).acos();
         assert!(angle as f32 + REGION_MARGIN <= region.extent + 1.0e-4);
      }
   }

   #[test]
   fn invalid_passes_are_rejected()
   {
      let vertices = vertices();
      let region = GlobeReliefRegion::framed(&vertices, 0, 3).unwrap();
      let eye = [0.0, 0.0, 4.0];
      assert!(pass(&vertices, &[region], eye).validate().is_ok());
      assert!(pass(&vertices, &[], eye).validate().is_err());
      assert!(pass(&vertices, &[GlobeReliefRegion { vertex_count: 2, ..region }], eye).validate().is_err());
      assert!(pass(&vertices, &[GlobeReliefRegion { first_vertex: u32::MAX, ..region }], eye).validate().is_err());
      assert!(GlobeReliefRegion::framed(&vertices, 1, 3).is_none());
      let mut flat = pass(&vertices, &[], eye);
      flat.model_to_clip = [[0.0; 4]; 4];
      assert!(flat.uniform(1.0, SdrCompositing::SrgbSourceOver).is_err());
   }

   #[test]
   fn bake_rows_hold_every_texel_and_can_be_copied()
   {
      for size in [16, 31, 32, 33, 640, 2048]
      {
         let (cells, field) = (globe_relief_cell_stride(size), globe_relief_field_stride(size));
         assert!(cells >= size && field >= size * 8);
         assert!(cells % 256 == 0 && field % 256 == 0);
         // The shader computes the same row lengths.
         assert_eq!(cells, (size + 255) / 256 * 256);
         assert_eq!(field / 8, (size + 31) / 32 * 32);
      }
   }

   #[test]
   fn bake_steps_never_touch_a_texture()
   {
      let source = wgsl_source();
      let bake = &source[..source.find("struct GlobeReliefRegion").unwrap()];
      assert!(!bake.contains("texture_") && !bake.contains("textureLoad"), "Safari compiles each texture shader for about a quarter second");
      assert_eq!(bake.matches(&format!("@workgroup_size({GLOBE_RELIEF_WORKGROUP}, {GLOBE_RELIEF_WORKGROUP})")).count(), 5);
   }

   #[test]
   fn jumps_halve_down_to_one_texel()
   {
      assert_eq!(globe_relief_jumps(16).collect::<Vec<_>>(), [4, 2, 1]);
      assert_eq!(globe_relief_jumps(12).collect::<Vec<_>>(), [4, 2, 1]);
   }
}
