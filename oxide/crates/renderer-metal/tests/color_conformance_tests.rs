#![cfg(all(
   feature = "snapshot-tests",
   any(target_os = "macos", all(target_os = "ios", not(target_abi = "sim")))
))]

//! Metal runner for the shared cross-backend color conformance scene. Set
//! `OXIDE_UPDATE_COLOR_CONFORMANCE=1` to rewrite the shared goldens after the
//! analytic probes pass.

use std::path::PathBuf;

use oxide_renderer_api::{self as api, color_conformance as scene, Renderer};
use oxide_renderer_metal::{MetalRenderer, MetalRendererConfig, SdrCompositing};

fn golden_path(mode: SdrCompositing) -> PathBuf
{
   PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../goldens/snapshots").join(scene::golden_file_name(mode))
}

fn render(mode: SdrCompositing) -> Vec<u8>
{
   let mut renderer = MetalRenderer::new_with_config_and_sdr_compositing(MetalRendererConfig::default(), mode).expect("renderer");
   renderer.resize(scene::WIDTH, scene::HEIGHT, 1.0).expect("resize");
   let photo = renderer.image_create_rgba8(scene::PHOTO_WIDTH, scene::PHOTO_HEIGHT, &scene::photo_srgba8(), scene::PHOTO_WIDTH as usize * 4);
   let coverage = renderer.image_create_a8(scene::COVERAGE_WIDTH, scene::COVERAGE_HEIGHT, &scene::coverage_a8(), scene::COVERAGE_WIDTH as usize);
   let token = renderer.begin_frame(&api::FrameTarget, None);
   renderer.encode_pass(&scene::draw_list(photo, coverage));
   renderer.submit(token).expect("submit");
   let (width, height, bgra) = renderer.readback_bgra8().expect("readback");
   assert_eq!((width, height), (scene::WIDTH, scene::HEIGHT));
   let mut rgba = bgra;
   for pixel in rgba.chunks_exact_mut(4)
   {
      pixel.swap(0, 2);
   }
   rgba
}

fn pixel(rgba: &[u8], x: u32, y: u32) -> [u8; 4]
{
   let offset = ((y * scene::WIDTH + x) * 4) as usize;
   [rgba[offset], rgba[offset + 1], rgba[offset + 2], rgba[offset + 3]]
}

fn read_png(path: &PathBuf) -> Vec<u8>
{
   let decoder = png::Decoder::new(std::fs::File::open(path).unwrap_or_else(|error| {
      panic!("{}: {error}; run with OXIDE_UPDATE_COLOR_CONFORMANCE=1 to create it", path.display())
   }));
   let mut reader = decoder.read_info().expect("png header");
   let mut pixels = vec![0; reader.output_buffer_size()];
   let info = reader.next_frame(&mut pixels).expect("png frame");
   assert_eq!((info.width, info.height), (scene::WIDTH, scene::HEIGHT), "{}", path.display());
   assert_eq!(info.color_type, png::ColorType::Rgba, "{}", path.display());
   pixels.truncate(info.buffer_size());
   pixels
}

fn write_png(path: &PathBuf, rgba: &[u8])
{
   let file = std::fs::File::create(path).expect("create golden");
   let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), scene::WIDTH, scene::HEIGHT);
   encoder.set_color(png::ColorType::Rgba);
   encoder.set_depth(png::BitDepth::Eight);
   encoder.write_header().expect("png header").write_image_data(rgba).expect("png data");
}

fn check(mode: SdrCompositing)
{
   let rgba = render(mode);
   for probe in scene::probes(mode)
   {
      let actual = pixel(&rgba, probe.x, probe.y);
      for channel in 0 .. 4
      {
         assert!(
            actual[channel].abs_diff(probe.expected[channel]) <= probe.tolerance,
            "{mode:?} {}: {actual:?}, expected {:?} ±{}", probe.label, probe.expected, probe.tolerance,
         );
      }
   }
   let path = golden_path(mode);
   if std::env::var_os("OXIDE_UPDATE_COLOR_CONFORMANCE").is_some()
   {
      write_png(&path, &rgba);
   }
   let golden = read_png(&path);
   let mut worst = (0_u8, 0_u32, 0_u32);
   for (index, (actual, expected)) in rgba.iter().zip(&golden).enumerate()
   {
      let error = actual.abs_diff(*expected);
      if error > worst.0
      {
         let texel = index as u32 / 4;
         worst = (error, texel % scene::WIDTH, texel / scene::WIDTH);
      }
   }
   assert!(
      worst.0 <= scene::MAX_CHANNEL_ERROR,
      "{mode:?}: max channel error {} at ({}, {}) exceeds {}", worst.0, worst.1, worst.2, scene::MAX_CHANNEL_ERROR,
   );
}

#[test]
fn metal_matches_shared_color_conformance_golden_linear()
{
   check(SdrCompositing::Linear);
}

#[test]
fn metal_matches_shared_color_conformance_golden_srgb_source_over()
{
   check(SdrCompositing::SrgbSourceOver);
}
