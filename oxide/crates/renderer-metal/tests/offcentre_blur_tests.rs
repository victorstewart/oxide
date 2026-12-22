#![cfg(all(
   feature = "snapshot-tests",
   any(target_os = "macos", all(target_os = "ios", not(target_abi = "sim")))
))]

use oxide_renderer_api::{self as api, Renderer};
use oxide_renderer_metal::scene3d::{self, Instance3d, Mesh3dData, Pass3d, Vertex3d};
use oxide_renderer_metal::{CameraTextureSource, MetalRenderer};

const WIDTH: u32 = 1320;
const HEIGHT: u32 = 2868;
const SCALE: f32 = 3.0;
const WHITE: api::Color = api::Color::rgba(1.0, 1.0, 1.0, 1.0);

struct Image
{
   width: u32,
   bgra: Vec<u8>,
}

impl Image
{
   fn pixel(&self, x: u32, y: u32) -> [u8; 4]
   {
      let offset = ((y * self.width + x) * 4) as usize;
      self.bgra[offset .. offset + 4].try_into().expect("pixel")
   }
}

fn readback(renderer: &mut MetalRenderer) -> Image
{
   let (width, _, bgra) = renderer.readback_bgra8().expect("readback");
   Image {width, bgra}
}

fn render(renderer: &mut MetalRenderer, items: Vec<api::DrawCmd>) -> Image
{
   let token = renderer.begin_frame(&api::FrameTarget, None);
   renderer.encode_pass(&api::DrawList {items, ..api::DrawList::default()});
   renderer.submit(token).expect("submit");
   readback(renderer)
}

fn fill(rect: api::RectF, color: api::Color) -> api::DrawCmd
{
   api::DrawCmd::RRect {rect, radii: [0.0; 4], color}
}

/// Material tints are neutral, so each effect returns only its blurred background.
fn effects(rect: api::RectF) -> [(&'static str, api::DrawCmd); 4]
{
   let backdrop = |sigma| api::DrawCmd::Backdrop {rect, sigma, tint: WHITE, alpha: 1.0};
   let visual = |blur_intensity| api::DrawCmd::VisualEffect {
      rect,
      effect: api::VisualEffect::DarkPopup {blur_intensity, tint: api::Color::rgba(0.0, 0.0, 0.0, 0.0)},
   };
   [
      ("backdrop sigma 4", backdrop(4.0)),
      ("backdrop sigma 18", backdrop(18.0)),
      ("visual effect quarter", visual(0.5)),
      ("visual effect eighth", visual(1.0)),
   ]
}

fn panels() -> [(&'static str, api::RectF); 4]
{
   [
      ("top", api::RectF::new(40.0, 26.0, 360.0, 80.0)),
      ("bottom", api::RectF::new(40.0, 850.0, 360.0, 80.0)),
      ("top edge", api::RectF::new(0.0, 0.0, 440.0, 61.0)),
      ("bottom edge", api::RectF::new(13.0, 895.0, 427.0, 61.0)),
   ]
}

#[test]
fn offcentre_effects_return_a_flat_background_unchanged()
{
   // Overscan keeps the fill's antialiased edge off the screen edge.
   let screen = api::RectF::new(-8.0, -8.0, WIDTH as f32 / SCALE + 16.0, HEIGHT as f32 / SCALE + 16.0);
   let mut renderer = MetalRenderer::new_default().expect("metal");
   renderer.resize(WIDTH, HEIGHT, SCALE).expect("resize");
   for (position, rect) in panels()
   {
      for (name, effect) in effects(rect)
      {
         let background = fill(screen, api::Color::from_srgba8(40, 160, 90, 255));
         let image = render(&mut renderer, vec![background, effect]);
         let (x0, y0) = ((rect.x * SCALE) as u32, (rect.y * SCALE) as u32);
         let (x1, y1) = (((rect.x + rect.w) * SCALE) as u32, ((rect.y + rect.h) * SCALE) as u32);
         for y in y0 .. y1
         {
            for x in x0 .. x1
            {
               let pixel = image.pixel(x, y);
               assert!(
                  pixel.iter().zip([90_u8, 160, 40, 255]).all(|(actual, expected)| actual.abs_diff(expected) <= 2),
                  "{name}, {position} panel: ({x}, {y}) is {pixel:?}",
               );
            }
         }
      }
   }
}

#[test]
fn offcentre_effects_keep_the_background_upright()
{
   let mut renderer = MetalRenderer::new_default().expect("metal");
   renderer.resize(WIDTH, HEIGHT, SCALE).expect("resize");
   let (width, height) = (WIDTH as f32 / SCALE, HEIGHT as f32 / SCALE);
   for (position, rect) in panels()
   {
      let middle = rect.y + rect.h * 0.5;
      for (name, effect) in effects(rect)
      {
         let image = render(&mut renderer, vec![
            fill(api::RectF::new(0.0, 0.0, width, middle), api::Color::from_srgba8(230, 20, 20, 255)),
            fill(api::RectF::new(0.0, middle, width, height - middle), api::Color::from_srgba8(20, 20, 230, 255)),
            effect,
         ]);
         let x = ((rect.x + rect.w * 0.5) * SCALE) as u32;
         let above = image.pixel(x, (rect.y * SCALE) as u32 + 2);
         let below = image.pixel(x, ((rect.y + rect.h) * SCALE) as u32 - 3);
         assert!(above[2] > above[0], "{name}, {position} panel: red half is not on top, {above:?}");
         assert!(below[0] > below[2], "{name}, {position} panel: blue half is not below, {below:?}");
      }
   }
}

#[test]
fn camera_blur_covers_the_frame_upright()
{
   let (width, height) = (192_u32, 192_u32);
   let camera = |blur| vec![api::DrawCmd::CameraBg {
      rect: api::RectF::new(0.0, 0.0, width as f32, height as f32),
      tint: WHITE,
      alpha: 1.0,
      grayscale: false,
      blur,
      sigma: 6.0,
   }];
   let mut renderer = MetalRenderer::new_default().expect("metal");
   renderer.set_camera_texture_source(CameraTextureSource::SyntheticBenchmark);
   renderer.resize(width, height, 1.0).expect("resize");
   let sharp = render(&mut renderer, camera(false));
   let _ = render(&mut renderer, camera(true));
   // The first blurred frames fade in from the sharp camera over 120 ms.
   std::thread::sleep(std::time::Duration::from_millis(200));
   let blurred = render(&mut renderer, camera(true));

   // Compare 16 px cell means, which the blur moves far less than a vertical flip does.
   let cell = |image: &Image, cx: u32, cy: u32, channel: usize| -> f32 {
      (0 .. 256_u32).map(|i| f32::from(image.pixel(cx * 16 + i % 16, cy * 16 + i / 16)[channel])).sum::<f32>() / 256.0
   };
   let (mut upright, mut mirrored) = (0.0_f32, 0.0_f32);
   for (cx, cy) in (0 .. 144_u32).map(|i| (i % 12, i / 12))
   {
      for channel in 0 .. 3
      {
         let (expected, actual) = (cell(&sharp, cx, cy, channel), cell(&blurred, cx, cy, channel));
         assert!((expected - actual).abs() < 24.0, "cell ({cx}, {cy}) channel {channel}: sharp {expected}, blurred {actual}");
         upright += (expected - actual).abs();
         mirrored += (expected - cell(&blurred, cx, 11 - cy, channel)).abs();
      }
   }
   assert!(upright * 3.0 < mirrored, "camera blur is not upright: error {upright} upright, {mirrored} mirrored");
}

#[test]
fn scene3d_bloom_surrounds_an_offcentre_emitter()
{
   let (width, height) = (128_u32, 256_u32);
   let identity: scene3d::Mat4 =
      [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
   let mut renderer = MetalRenderer::new_default().expect("metal");
   renderer.resize(width, height, 1.0).expect("resize");
   // A 32 px square centred on (64, 64), in the upper half of the target.
   let vertices = [
      Vertex3d {position: [-0.25, 0.375, 0.0]},
      Vertex3d {position: [0.25, 0.375, 0.0]},
      Vertex3d {position: [0.25, 0.625, 0.0]},
      Vertex3d {position: [-0.25, 0.625, 0.0]},
   ];
   let mesh = renderer.mesh3d_create(&Mesh3dData {
      vertices: &vertices,
      indices: &[0, 1, 2, 0, 2, 3],
      topology: scene3d::MeshTopology::Triangles,
   }).expect("create emitter");
   let mut emitter = Instance3d::new(mesh, identity, WHITE);
   emitter.cull = scene3d::CullMode3d::None;
   emitter.material = scene3d::Material3d::Emissive;
   emitter.params[0] = 2.0;
   for viewport in [None, Some(api::RectF::new(0.0, 0.0, 128.0, 128.0))]
   {
      // Inside the half-height viewport the square spans y 24..40.
      let (emitter_y, reach) = if viewport.is_some() {(32_u32, 14_u32)} else {(64, 22)};
      let token = renderer.begin_frame(&api::FrameTarget, None);
      renderer.encode_scene3d(&Pass3d {
         viewport,
         clear_color: Some(api::Color::rgba(0.0, 0.0, 0.0, 1.0)),
         clear_depth: true,
         view_proj: identity,
         instances: &[emitter],
         bloom: Some(scene3d::Bloom3d {
            emissive_instances: &[emitter],
            layers: &[scene3d::BloomLayer3d {sigma_px: 8.0, strength: 0.5}],
            downsample_divisor: 2,
         }),
      }).expect("encode bloom");
      renderer.submit(token).expect("submit bloom");
      let image = readback(&mut renderer);
      let above = image.pixel(64, emitter_y - reach)[1];
      let below = image.pixel(64, emitter_y + reach - 1)[1];
      let mirrored = image.pixel(64, emitter_y * 3)[1];
      assert!(above > 20 && below > 20, "bloom misses its emitter: above {above}, below {below}");
      assert!(above.abs_diff(below) <= 4, "bloom is off its emitter: above {above}, below {below}");
      assert!(mirrored < 4, "bloom is mirrored: {mirrored}");
   }
}
