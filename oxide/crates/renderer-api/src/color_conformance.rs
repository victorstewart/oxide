//! One cross-backend color conformance scene.
//!
//! Every backend renders this scene at scale 1 and compares its sRGB RGBA8
//! readback with the one shared golden for the selected [`SdrCompositing`]
//! mode, within [`MAX_CHANNEL_ERROR`]. The probes restate the color contract
//! analytically so the golden itself is checked, not only reproduced.
//!
//! Rows 0..4 put every edge on a pixel boundary and sample every texture 1:1 at
//! texel centers, so they measure color, blending, image, and coverage
//! semantics without filtering differences. Row 4 holds antialiased pill edges
//! and fails if a backend renders them with anything but single-sample analytic
//! coverage ([`crate::FRAME_SAMPLE_COUNT`]).

use alloc::vec;
use alloc::vec::Vec;

use crate::{
   linear_to_srgb8, srgb8_to_linear, Color, DrawCmd, DrawList, GlyphRun, ImageHandle, IndexSpan,
   RectF, SdrCompositing, Vertex, VertexSpan,
};

pub const WIDTH: u32 = 128;
pub const HEIGHT: u32 = 80;
pub const PHOTO_WIDTH: u32 = 64;
pub const PHOTO_HEIGHT: u32 = 16;
pub const COVERAGE_WIDTH: u32 = 64;
pub const COVERAGE_HEIGHT: u32 = 16;

/// Largest per-channel difference any backend may show against the shared golden.
pub const MAX_CHANNEL_ERROR: u8 = 1;

pub const PAPER: [u8; 3] = [236, 232, 224];
pub const BRAND_PINK: [u8; 3] = [255, 57, 117];
pub const INK: [u8; 3] = [20, 24, 32];
pub const NIGHT: [u8; 3] = [28, 36, 52];

const DARK: [u8; 3] = [30, 40, 50];
const TEAL: [u8; 3] = [12, 200, 180];
const VIOLET: [u8; 3] = [90, 20, 160];
const BLUE: [u8; 3] = [40, 90, 200];
const AMBER: [u8; 3] = [250, 200, 30];
const SHADOW: [u8; 3] = [20, 20, 20];
const GRADIENT_LEFT: [u8; 3] = [255, 57, 117];
const GRADIENT_RIGHT: [u8; 3] = [20, 120, 230];
/// Dark end of the sRGB-authored pink-to-evening vertex gradient.
pub const EVENING: [u8; 3] = [35, 37, 44];

/// Golden file name under `goldens/snapshots/` for one compositing mode.
#[must_use]
pub const fn golden_file_name(mode: SdrCompositing) -> &'static str
{
   match mode
   {
      SdrCompositing::Linear => "color_conformance_linear.png",
      SdrCompositing::SrgbSourceOver => "color_conformance_srgb_source_over.png",
   }
}

/// Straight-alpha sRGBA8 "photo": smooth color fields with translucent columns 48..64.
#[must_use]
pub fn photo_srgba8() -> Vec<u8>
{
   let mut pixels = Vec::with_capacity((PHOTO_WIDTH * PHOTO_HEIGHT * 4) as usize);
   for y in 0 .. PHOTO_HEIGHT
   {
      for x in 0 .. PHOTO_WIDTH
      {
         pixels.extend_from_slice(&photo_pixel(x, y));
      }
   }
   pixels
}

#[must_use]
pub fn photo_pixel(x: u32, y: u32) -> [u8; 4]
{
   let alpha = if x >= 48 {64 + y * 8} else {255};
   [(x * 4) as u8, (y * 8 + x * 2) as u8, (255 - x * 3) as u8, alpha as u8]
}

/// A8 text coverage: a 0..255 ramp in columns 0..16, then stems with half-covered
/// edges and a crossbar, the coverage shapes a glyph atlas produces.
#[must_use]
pub fn coverage_a8() -> Vec<u8>
{
   let mut texels = Vec::with_capacity((COVERAGE_WIDTH * COVERAGE_HEIGHT) as usize);
   for y in 0 .. COVERAGE_HEIGHT
   {
      for x in 0 .. COVERAGE_WIDTH
      {
         texels.push(coverage(x, y));
      }
   }
   texels
}

#[must_use]
pub fn coverage(x: u32, y: u32) -> u8
{
   if x < 16
   {
      return (x * 17) as u8;
   }
   let in_rows = (2 .. 14).contains(&y);
   if (24 .. 40).contains(&x) && (7 .. 9).contains(&y)
   {
      return 255;
   }
   match x % 8
   {
      0 ..= 2 if in_rows => 255,
      3 if in_rows => 128,
      _ => 0,
   }
}

fn color(srgb: [u8; 3], alpha: u8) -> Color
{
   Color::from_srgba8(srgb[0], srgb[1], srgb[2], alpha)
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> RectF
{
   RectF::new(x, y, w, h)
}

/// Appends one axis-aligned quad with local indices `[0, 1, 2, 2, 1, 3]`.
fn quad(list: &mut DrawList, area: RectF, uv: [f32; 4], rgba: [u32; 4]) -> (VertexSpan, IndexSpan)
{
   let vertex_offset = list.vertices.len() as u32;
   let index_offset = list.indices.len() as u32;
   let corners = [
      (area.x, area.y, uv[0], uv[1]),
      (area.x + area.w, area.y, uv[2], uv[1]),
      (area.x, area.y + area.h, uv[0], uv[3]),
      (area.x + area.w, area.y + area.h, uv[2], uv[3]),
   ];
   for ((x, y, u, v), rgba) in corners.into_iter().zip(rgba)
   {
      list.vertices.push(Vertex {x, y, u, v, rgba});
   }
   list.indices.extend_from_slice(&[0, 1, 2, 2, 1, 3]);
   (VertexSpan {offset: vertex_offset, len: 4}, IndexSpan {offset: index_offset, len: 6})
}

fn solid(list: &mut DrawList, area: RectF, fill: Color)
{
   let (vb, ib) = quad(list, area, [0.0; 4], [0; 4]);
   list.items.push(DrawCmd::Solid {vb, ib, color: fill});
}

fn rrect(list: &mut DrawList, area: RectF, fill: Color)
{
   list.items.push(DrawCmd::RRect {rect: area, radii: [0.0; 4], color: fill});
}

fn pill(list: &mut DrawList, area: RectF, fill: Color)
{
   list.items.push(DrawCmd::RRect {rect: area, radii: [area.h * 0.5; 4], color: fill});
}

/// Pixel-aligned brand-pink pill on paper; its straight edges end on row boundaries.
const ALIGNED_PILL: [f32; 4] = [4.0, 66.0, 56.0, 12.0];
/// Brand-pink pill on evening whose edges fall a quarter pixel inside rows 66 and 77.
const FRACTIONAL_PILL: [f32; 4] = [68.25, 66.25, 55.5, 11.5];

/// Builds the scene. `photo` must hold [`photo_srgba8`] as an RGBA image and
/// `coverage` must hold [`coverage_a8`] as an A8 image.
#[must_use]
pub fn draw_list(photo: ImageHandle, coverage: ImageHandle) -> DrawList
{
   let mut list = DrawList::default();
   solid(&mut list, rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32), color(PAPER, 255));

   // Row 0: opaque sRGB-authored colors and solid-color blends.
   rrect(&mut list, rect(0.0, 0.0, 16.0, 16.0), color(BRAND_PINK, 255));
   solid(&mut list, rect(16.0, 0.0, 16.0, 16.0), color(BRAND_PINK, 255));
   solid(&mut list, rect(32.0, 0.0, 16.0, 16.0), color(DARK, 255));
   rrect(&mut list, rect(48.0, 0.0, 16.0, 16.0), color(TEAL, 255));
   let violet = color(VIOLET, 255).pack_srgba8();
   let (vb, ib) = quad(&mut list, rect(64.0, 0.0, 16.0, 16.0), [0.0; 4], [violet; 4]);
   list.items.push(DrawCmd::Solid {vb, ib, color: color(PAPER, 255)});
   solid(&mut list, rect(80.0, 0.0, 16.0, 16.0), color(BLUE, 255));
   rrect(&mut list, rect(80.0, 0.0, 16.0, 16.0), color(AMBER, 128));
   solid(&mut list, rect(96.0, 0.0, 16.0, 16.0), color(BRAND_PINK, 255));
   solid(&mut list, rect(96.0, 0.0, 16.0, 16.0), color(SHADOW, 128));
   solid(&mut list, rect(112.0, 0.0, 16.0, 16.0), color(DARK, 255));
   rrect(&mut list, rect(112.0, 0.0, 16.0, 16.0), Color::rgba(1.0, 1.0, 1.0, 64.0 / 255.0));

   // Row 1: the photo over paper, then at half opacity over brand pink.
   let photo_size = rect(0.0, 0.0, PHOTO_WIDTH as f32, PHOTO_HEIGHT as f32);
   list.items.push(DrawCmd::Image {tex: photo, dst: rect(0.0, 16.0, 64.0, 16.0), src: photo_size, alpha: 1.0});
   rrect(&mut list, rect(64.0, 16.0, 64.0, 16.0), color(BRAND_PINK, 255));
   list.items.push(DrawCmd::Image {tex: photo, dst: rect(64.0, 16.0, 64.0, 16.0), src: photo_size, alpha: 0.5});

   // Row 2: A8 text coverage, dark ink on paper and brand pink on night.
   let (vb, ib) = quad(&mut list, rect(0.0, 32.0, 64.0, 16.0), [0.0, 0.0, 1.0, 1.0], [0xffff_ffff; 4]);
   list.items.push(DrawCmd::GlyphRun {run: GlyphRun {
      atlas: coverage, atlas_revision: 0, vb, ib, sdf: false, color: color(INK, 255),
   }});
   solid(&mut list, rect(64.0, 32.0, 64.0, 16.0), color(NIGHT, 255));
   let (vb, ib) = quad(&mut list, rect(64.0, 32.0, 64.0, 16.0), [0.0, 0.0, 1.0, 1.0], [0xffff_ffff; 4]);
   list.items.push(DrawCmd::GlyphRun {run: GlyphRun {
      atlas: coverage, atlas_revision: 0, vb, ib, sdf: false, color: color(BRAND_PINK, 255),
   }});

   // Row 3: the photo as an image mesh, then sRGB per-vertex gradients: pink to
   // blue above, pink to evening below.
   let (vb, ib) = quad(&mut list, rect(0.0, 48.0, 64.0, 16.0), [0.0, 0.0, 1.0, 1.0], [0xffff_ffff; 4]);
   list.items.push(DrawCmd::ImageMesh {tex: photo, vb, ib, alpha: 1.0});
   let left = color(GRADIENT_LEFT, 255).pack_srgba8();
   let right = color(GRADIENT_RIGHT, 255).pack_srgba8();
   let (vb, ib) = quad(&mut list, rect(64.0, 48.0, 64.0, 8.0), [0.0; 4], [left, right, left, right]);
   list.items.push(DrawCmd::Solid {vb, ib, color: color(PAPER, 255)});
   let evening = color(EVENING, 255).pack_srgba8();
   let (vb, ib) = quad(&mut list, rect(64.0, 56.0, 64.0, 8.0), [0.0; 4], [left, evening, left, evening]);
   list.items.push(DrawCmd::Solid {vb, ib, color: color(PAPER, 255)});

   // Row 4: antialiased pill edges, the shape of a Nametag button.
   let [x, y, w, h] = ALIGNED_PILL;
   pill(&mut list, rect(x, y, w, h), color(BRAND_PINK, 255));
   solid(&mut list, rect(64.0, 64.0, 64.0, 16.0), color(EVENING, 255));
   let [x, y, w, h] = FRACTIONAL_PILL;
   pill(&mut list, rect(x, y, w, h), color(BRAND_PINK, 255));
   list
}

/// One analytic expectation inside the scene, in sRGB-encoded RGBA8.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Probe
{
   pub label: &'static str,
   pub x: u32,
   pub y: u32,
   pub expected: [u8; 4],
   pub tolerance: u8,
}

fn over(source: [u8; 3], alpha: f32, backdrop: [u8; 3], mode: SdrCompositing) -> [u8; 4]
{
   let mut out = [255_u8; 4];
   for channel in 0 .. 3
   {
      out[channel] = match mode
      {
         SdrCompositing::SrgbSourceOver =>
         {
            let value = f32::from(source[channel]) * alpha + f32::from(backdrop[channel]) * (1.0 - alpha);
            value.round().clamp(0.0, 255.0) as u8
         }
         SdrCompositing::Linear => linear_to_srgb8(
            srgb8_to_linear(source[channel]) * alpha + srgb8_to_linear(backdrop[channel]) * (1.0 - alpha),
         ),
      };
   }
   out
}

/// Per-vertex gradient value at horizontal fraction `t`. Vertex colors are packed
/// linear bytes; the gradient interpolates in the selected blend space.
fn gradient(left: [u8; 3], right: [u8; 3], t: f32, mode: SdrCompositing) -> [u8; 4]
{
   let mut out = [255_u8; 4];
   for channel in 0 .. 3
   {
      out[channel] = match mode
      {
         SdrCompositing::Linear =>
         {
            let [left, right] = [left[channel], right[channel]].map(srgb8_to_linear);
            linear_to_srgb8(left + (right - left) * t)
         }
         SdrCompositing::SrgbSourceOver =>
         {
            let [left, right] = [left[channel], right[channel]].map(f32::from);
            (left + (right - left) * t).round().clamp(0.0, 255.0) as u8
         }
      };
   }
   out
}

/// Single-sample rounded-rect coverage at a pixel center `distance` pixels from
/// a straight edge (negative inside), where the shaders' `fwidth` is exactly 1:
/// `1 - smoothstep(-1, 1, distance)`.
fn edge_coverage(distance: f32) -> f32
{
   let t = ((distance + 1.0) * 0.5).clamp(0.0, 1.0);
   1.0 - t * t * (3.0 - 2.0 * t)
}

fn opaque(srgb: [u8; 3]) -> [u8; 4]
{
   [srgb[0], srgb[1], srgb[2], 255]
}

fn rgb(pixel: [u8; 4]) -> [u8; 3]
{
   [pixel[0], pixel[1], pixel[2]]
}

/// Analytic expectations for one compositing mode. Image and coverage blends
/// allow one extra level for premultiplied 8-bit storage.
#[must_use]
pub fn probes(mode: SdrCompositing) -> Vec<Probe>
{
   let exact = MAX_CHANNEL_ERROR;
   let stored = MAX_CHANNEL_ERROR + 1;
   let photo = photo_pixel(10, 5);
   let translucent = photo_pixel(56, 8);
   let probe = |label, x, y, expected, tolerance| Probe {label, x, y, expected, tolerance};
   vec![
      probe("rrect brand pink", 8, 8, opaque(BRAND_PINK), exact),
      probe("solid brand pink", 24, 8, opaque(BRAND_PINK), exact),
      probe("solid dark", 40, 8, opaque(DARK), exact),
      probe("rrect teal", 56, 8, opaque(TEAL), exact),
      probe("per-vertex sRGB color", 72, 8, opaque(VIOLET), 0),
      probe("half-alpha amber over blue", 88, 8, over(AMBER, 128.0 / 255.0, BLUE, mode), exact),
      probe("half-alpha shadow over pink", 104, 8, over(SHADOW, 128.0 / 255.0, BRAND_PINK, mode), exact),
      probe("quarter white over dark", 120, 8, over([255; 3], 64.0 / 255.0, DARK, mode), exact),
      probe("opaque photo texel", 10, 21, photo, exact),
      probe(
         "translucent photo texel over paper", 56, 24,
         over(rgb(translucent), f32::from(translucent[3]) / 255.0, PAPER, mode), stored,
      ),
      probe("half-opacity photo over pink", 74, 21, over(rgb(photo), 0.5, BRAND_PINK, mode), stored),
      probe("full-coverage ink", 16, 40, opaque(INK), exact),
      probe("half-coverage ink over paper", 19, 40, over(INK, 128.0 / 255.0, PAPER, mode), stored),
      probe("full-coverage pink on night", 80, 40, opaque(BRAND_PINK), exact),
      probe("image mesh photo texel", 10, 53, photo, exact),
      probe("vertex gradient midpoint", 96, 52, gradient(GRADIENT_LEFT, GRADIENT_RIGHT, 32.5 / 64.0, mode), exact),
      probe("vertex gradient quarter", 80, 52, gradient(GRADIENT_LEFT, GRADIENT_RIGHT, 16.5 / 64.0, mode), exact),
      probe("pink-evening gradient start", 64, 60, gradient(GRADIENT_LEFT, EVENING, 0.5 / 64.0, mode), 0),
      probe("pink-evening gradient quarter", 80, 60, gradient(GRADIENT_LEFT, EVENING, 16.5 / 64.0, mode), 0),
      probe("pink-evening gradient midpoint", 96, 60, gradient(GRADIENT_LEFT, EVENING, 32.5 / 64.0, mode), 0),
      probe("pink-evening gradient end", 127, 60, gradient(GRADIENT_LEFT, EVENING, 63.5 / 64.0, mode), 0),
      probe("pill interior", 32, 72, opaque(BRAND_PINK), exact),
      probe("aligned pill top edge row", 32, 66, over(BRAND_PINK, edge_coverage(-0.5), PAPER, mode), exact),
      probe("aligned pill bottom edge row", 32, 77, over(BRAND_PINK, edge_coverage(-0.5), PAPER, mode), exact),
      probe("no fringe above aligned pill", 32, 65, opaque(PAPER), 0),
      probe("no fringe below aligned pill", 32, 78, opaque(PAPER), 0),
      probe("fractional pill top edge row", 96, 66, over(BRAND_PINK, edge_coverage(-0.25), EVENING, mode), exact),
      probe("fractional pill bottom edge row", 96, 77, over(BRAND_PINK, edge_coverage(-0.25), EVENING, mode), exact),
      probe("no fringe above fractional pill", 96, 65, opaque(EVENING), 0),
      probe("no fringe below fractional pill", 96, 78, opaque(EVENING), 0),
   ]
}

/// Height of the extended-range variant: the shared scene, then one headroom row.
pub const HDR_HEIGHT: u32 = HEIGHT + 16;

/// Linear light above 1.0 in the headroom row; an HDR target must keep it.
pub const HEADROOM: [f32; 3] = [1.5, 1.0, 0.25];

/// The shared scene for an extended-range target. Rows `0..HEIGHT` are
/// [`draw_list`] and must match the shared golden; the row below draws
/// [`HEADROOM`] opaque on the left and at half alpha over paper on the right.
#[must_use]
pub fn hdr_draw_list(photo: ImageHandle, coverage: ImageHandle) -> DrawList
{
   let mut list = draw_list(photo, coverage);
   let headroom = Color::rgba(HEADROOM[0], HEADROOM[1], HEADROOM[2], 1.0);
   let y = HEIGHT as f32;
   solid(&mut list, rect(0.0, y, WIDTH as f32, 16.0), color(PAPER, 255));
   rrect(&mut list, rect(0.0, y, 64.0, 16.0), headroom);
   rrect(&mut list, rect(64.0, y, 64.0, 16.0), Color {a: 0.5, ..headroom});
   list
}

/// One expectation in the headroom row, as output-domain values: linear light
/// for `Linear`, extended sRGB encoding for `SrgbSourceOver`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HdrProbe
{
   pub label: &'static str,
   pub x: u32,
   pub y: u32,
   pub expected: [f32; 3],
   pub tolerance: f32,
}

/// Headroom-row expectations. The tolerance is two steps of a 10-bit
/// extended-range target (1/510 each).
#[must_use]
pub fn hdr_probes(mode: SdrCompositing) -> Vec<HdrProbe>
{
   let headroom = mode.output_rgb(HEADROOM);
   let paper = mode.output_rgb(PAPER.map(srgb8_to_linear));
   let y = HEIGHT + 8;
   vec![
      HdrProbe {label: "opaque headroom", x: 32, y, expected: headroom, tolerance: 2.0 / 510.0},
      HdrProbe {
         label: "half-alpha headroom over paper", x: 96, y,
         expected: [0, 1, 2].map(|channel| (headroom[channel] + paper[channel]) * 0.5),
         tolerance: 2.0 / 510.0,
      },
   ]
}
