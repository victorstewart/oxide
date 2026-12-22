#![cfg(all(
   feature = "snapshot-tests",
   any(target_os = "macos", all(target_os = "ios", not(target_abi = "sim")))
))]

use oxide_renderer_api::{self as api, Renderer};
use oxide_renderer_metal::{MetalRenderer, MetalRendererConfig, SdrCompositing};

/// Largest alpha below one: it keeps the single blended quad and rounds to the same 8-bit output.
const REFERENCE_ALPHA: f32 = 1.0 - f32::EPSILON / 2.0;

struct Random(u64);

impl Random
{
   fn unit(&mut self) -> f32
   {
      self.0 ^= self.0 << 13;
      self.0 ^= self.0 >> 7;
      self.0 ^= self.0 << 17;
      (self.0 >> 40) as f32 / (1_u64 << 24) as f32
   }

   fn range(&mut self, low: f32, high: f32) -> f32 {low + (high - low) * self.unit()}
}

fn renderer(mode: SdrCompositing, width: u32, height: u32, scale: f32) -> MetalRenderer
{
   let mut renderer = MetalRenderer::new_with_config_and_sdr_compositing(MetalRendererConfig::default(), mode).expect("create renderer");
   renderer.resize(width, height, scale).expect("resize");
   renderer
}

fn render(renderer: &mut MetalRenderer, items: &[api::DrawCmd]) -> (Vec<u8>, u32)
{
   let token = renderer.begin_frame(&api::FrameTarget, None);
   renderer.encode_pass(&api::DrawList {items: items.to_vec(), ..api::DrawList::default()});
   renderer.submit(token).expect("submit");
   let draws = renderer.last_stats().draws;
   (renderer.readback_bgra8().expect("readback").2, draws)
}

fn with_reference_alpha(items: &[api::DrawCmd]) -> Vec<api::DrawCmd>
{
   items.iter().cloned().map(|mut item|
   {
      if let api::DrawCmd::RRect {color, ..} = &mut item
      {
         if color.a == 1.0 {color.a = REFERENCE_ALPHA;}
      }
      item
   }).collect()
}

fn rrect(rect: [f32; 4], radii: [f32; 4], color: [f32; 4]) -> api::DrawCmd
{
   api::DrawCmd::RRect {
      rect: api::RectF::new(rect[0], rect[1], rect[2], rect[3]),
      radii,
      color: api::Color::from_srgba(color[0], color[1], color[2], color[3]),
   }
}

/// Overlapping rects in random paint order: every size around the split threshold, fractional
/// origins, mixed and oversized radii, translucent neighbours, clips and off-screen parts.
fn random_scene(random: &mut Random, width: f32, height: f32) -> Vec<api::DrawCmd>
{
   let mut items = vec![rrect([0.0, 0.0, width, height], [0.0; 4], [random.unit(), random.unit(), random.unit(), 1.0])];
   for index in 0 .. 14
   {
      let snap = random.unit() < 0.5;
      let mut rect = [random.range(-0.2, 0.8) * width, random.range(-0.2, 0.8) * height, random.range(0.02, 0.9) * width, random.range(0.02, 0.9) * height];
      if snap {rect = rect.map(f32::round);}
      let radius = random.range(0.0, 60.0);
      let radii = match index % 4
      {
         0 => [0.0; 4],
         1 => [radius; 4],
         2 => [radius, 0.0, radius * 0.5, 3.0],
         _ => [1000.0; 4],
      };
      let alpha = if random.unit() < 0.25 {random.unit()} else {1.0};
      let clipped = random.unit() < 0.2;
      if clipped
      {
         items.push(api::DrawCmd::ClipPush {rect: api::RectI::new((width * 0.2) as i32, (height * 0.1) as i32, (width * 0.5) as i32, (height * 0.6) as i32)});
      }
      items.push(rrect(rect, radii, [random.unit(), random.unit(), random.unit(), alpha]));
      if clipped {items.push(api::DrawCmd::ClipPop);}
   }
   items
}

#[test]
fn opaque_rrects_match_the_single_blended_quad()
{
   let mut random = Random(0x4F58_4944_4531_u64);
   for (mode, width, height, scale) in [
      (SdrCompositing::SrgbSourceOver, 660, 900, 3.0),
      (SdrCompositing::SrgbSourceOver, 517, 389, 1.0),
      (SdrCompositing::Linear, 640, 480, 2.0),
   ]
   {
      let mut renderer = renderer(mode, width, height, scale);
      for scene in 0 .. 40
      {
         let items = random_scene(&mut random, width as f32 / scale, height as f32 / scale);
         let (split, split_draws) = render(&mut renderer, &items);
         let (whole, whole_draws) = render(&mut renderer, &with_reference_alpha(&items));
         assert!(split_draws > whole_draws, "scene {scene} at {scale}x never split: {split_draws} vs {whole_draws} draws");
         let differing = split.iter().zip(&whole).filter(|(left, right)| left != right).count();
         let largest = split.iter().zip(&whole).map(|(left, right)| left.abs_diff(*right)).max().unwrap();
         // The ring interpolates positions across smaller triangles, which can round a few
         // antialiased bytes differently, by up to two levels after sRGB encoding.
         assert!(largest <= 2 && differing * 5_000 <= split.len(), "scene {scene} at {scale}x {mode:?}: {differing} bytes differ, by up to {largest}");
      }
   }
}

#[test]
fn edges_on_pixel_centres_always_draw_their_left_and_top_line()
{
   let (width, height, scale) = (660_u32, 900_u32, 3.0_f32);
   let mut renderer = renderer(SdrCompositing::SrgbSourceOver, width, height, scale);
   let mut random = Random(77);
   for case in 0 .. 60
   {
      let [x, y, w, h] = [random.range(5.0, 100.0), random.range(5.0, 100.0), random.range(30.0, 300.0), random.range(30.0, 250.0)].map(f32::floor);
      for alpha in [1.0, REFERENCE_ALPHA]
      {
         let rect = [(x + 0.5) / scale, (y + 0.5) / scale, w / scale, h / scale];
         let bytes = render(&mut renderer, &[rrect(rect, [0.0; 4], [1.0, 1.0, 1.0, alpha])]).0;
         let drawn = |x: f32, y: f32| bytes[((y as u32 * width + x as u32) * 4) as usize] > 20;
         let edges = [drawn(x, y + 10.0), drawn(x + 10.0, y), drawn(x + w, y + 10.0), drawn(x + 10.0, y + h)];
         assert_eq!(edges, [true, true, false, false], "case {case} at {rect:?}, alpha {alpha}");
      }
   }
}

#[test]
fn small_and_translucent_rrects_keep_one_draw()
{
   let mut renderer = renderer(SdrCompositing::SrgbSourceOver, 600, 600, 3.0);
   let items = [
      rrect([10.0, 10.0, 30.0, 20.0], [4.0; 4], [0.2, 0.4, 0.6, 1.0]),
      rrect([20.0, 40.0, 150.0, 120.0], [8.0; 4], [0.7, 0.1, 0.3, 0.5]),
   ];
   assert_eq!(render(&mut renderer, &items).1, 1);
}
