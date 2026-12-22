#![cfg(all(
   feature = "snapshot-tests",
   any(target_os = "macos", all(target_os = "ios", not(target_abi = "sim")))
))]

//! Metal runner for the shared cross-backend color conformance scene. Set
//! `OXIDE_UPDATE_COLOR_CONFORMANCE=1` to rewrite the shared goldens after the
//! analytic probes pass.

use std::path::PathBuf;

use metal::{foreign_types::ForeignTypeRef, MTLPixelFormat};
use oxide_renderer_api::{self as api, color_conformance as scene, Renderer};
use oxide_renderer_metal::{
   HdrPixelFormat, MetalRenderer, MetalRendererConfig, MetalSnapshotColorFormat, OutputColorSpace, SdrCompositing,
};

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
   check_shared_rows(mode, &render(mode), true, 0);
}

/// `slack` widens every probe for extended-range readback, whose 1/510 steps
/// keep half-levels that an 8-bit view rounds once more.
fn check_shared_rows(mode: SdrCompositing, rgba: &[u8], update: bool, slack: u8)
{
   for probe in scene::probes(mode)
   {
      let actual = pixel(rgba, probe.x, probe.y);
      let tolerance = probe.tolerance.max(slack);
      for channel in 0 .. 4
      {
         assert!(
            actual[channel].abs_diff(probe.expected[channel]) <= tolerance,
            "{mode:?} {}: {actual:?}, expected {:?} ±{tolerance}", probe.label, probe.expected,
         );
      }
   }
   let path = golden_path(mode);
   if update && std::env::var_os("OXIDE_UPDATE_COLOR_CONFORMANCE").is_some()
   {
      write_png(&path, rgba);
   }
   let golden = read_png(&path);
   let mut worst = (0_u8, 0_u32, 0_u32);
   for (index, (actual, expected)) in rgba[.. golden.len()].iter().zip(&golden).enumerate()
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

/// Renders the extended-range scene to BGRA10_XR and returns output-domain RGB
/// floats plus straight alpha per pixel, row-major over `WIDTH x HDR_HEIGHT`.
fn render_hdr(mode: SdrCompositing) -> Vec<[f32; 4]>
{
   render_hdr_to(mode, HdrPixelFormat::Bgra10Xr)
}

/// As [`render_hdr`] into `pixels`; BGR10_XR has no alpha and reports 1.
fn render_hdr_to(mode: SdrCompositing, pixels: HdrPixelFormat) -> Vec<[f32; 4]>
{
   let config = MetalRendererConfig {wants_hdr: true, ..MetalRendererConfig::default()};
   let mut renderer = MetalRenderer::new_with_config_and_hdr_pixel_format(config, mode, pixels).expect("renderer");
   assert!(renderer.hdr_enabled(), "test device must expose Metal BGRA10_XR EDR");
   assert_eq!(renderer.sdr_compositing(), mode);
   let space = match mode
   {
      SdrCompositing::Linear => OutputColorSpace::ExtendedLinearSrgb,
      SdrCompositing::SrgbSourceOver => OutputColorSpace::ExtendedSrgb,
   };
   assert_eq!(renderer.output_color_space(), space);
   renderer.resize(scene::WIDTH, scene::HDR_HEIGHT, 1.0).expect("resize");
   let photo = renderer.image_create_rgba8(scene::PHOTO_WIDTH, scene::PHOTO_HEIGHT, &scene::photo_srgba8(), scene::PHOTO_WIDTH as usize * 4);
   let coverage = renderer.image_create_a8(scene::COVERAGE_WIDTH, scene::COVERAGE_HEIGHT, &scene::coverage_a8(), scene::COVERAGE_WIDTH as usize);
   let token = renderer.begin_frame(&api::FrameTarget, None);
   renderer.encode_pass(&scene::hdr_draw_list(photo, coverage));
   renderer.submit(token).expect("submit");
   let readback = renderer.readback_color_snapshot().expect("readback");
   assert_eq!((readback.width, readback.height), (scene::WIDTH, scene::HDR_HEIGHT));
   if pixels == HdrPixelFormat::Bgr10Xr
   {
      assert_eq!(readback.format, MetalSnapshotColorFormat::Bgr10Xr);
      return readback.bytes.chunks_exact(4).map(|texel| {
         let packed = u32::from_le_bytes([texel[0], texel[1], texel[2], texel[3]]);
         let channel = |shift: u32| ((packed >> shift & 0x3ff) as f32 - 384.0) / 510.0;
         [channel(20), channel(10), channel(0), 1.0]
      }).collect();
   }
   assert_eq!(readback.format, MetalSnapshotColorFormat::Bgra10Xr);
   // BGRA10_XR: each channel is the top 10 bits of a little-endian u16, and
   // value = (stored - 384) / 510, so every 8-bit level k is stored as 384 + 2k.
   readback.bytes.chunks_exact(8).map(|texel| {
      let channel = |offset: usize| {
         (f32::from(u16::from_le_bytes([texel[offset], texel[offset + 1]]) >> 6) - 384.0) / 510.0
      };
      [channel(4), channel(2), channel(0), channel(6)]
   }).collect()
}

#[test]
fn four_byte_hdr_output_stores_the_same_colors_as_eight_byte_output()
{
   for mode in [SdrCompositing::Linear, SdrCompositing::SrgbSourceOver]
   {
      let wide = render_hdr_to(mode, HdrPixelFormat::Bgra10Xr);
      let packed = render_hdr_to(mode, HdrPixelFormat::Bgr10Xr);
      let worst = wide.iter().zip(&packed).flat_map(|(wide, packed)| (0 .. 3).map(|channel| ((wide[channel] - packed[channel]) * 510.0).abs().round() as u32)).max();
      assert_eq!(worst, Some(0), "{mode:?}: largest difference in 10-bit steps");
   }
}

#[test]
fn hdr_output_defaults_to_four_bytes_and_rejects_a_drawable_of_another_format()
{
   let config = MetalRendererConfig {wants_hdr: true, ..MetalRendererConfig::default()};
   let mut renderer = MetalRenderer::new_with_config_and_sdr_compositing(config, SdrCompositing::SrgbSourceOver).expect("renderer");
   assert_eq!(renderer.color_pixel_format(), MTLPixelFormat::BGR10_XR);
   renderer.resize(64, 64, 1.0).expect("resize");
   for (format, accepted) in [(MTLPixelFormat::BGR10_XR, true), (MTLPixelFormat::BGRA10_XR, false), (MTLPixelFormat::BGRA8Unorm, false)]
   {
      let layer = metal::MetalLayer::new();
      layer.set_device(&metal::Device::system_default().expect("device"));
      layer.set_pixel_format(format);
      let mut size = layer.drawable_size();
      size.width = 64.0;
      size.height = 64.0;
      layer.set_drawable_size(size);
      let drawable = layer.next_drawable().expect("drawable");
      let prepared = unsafe {renderer.prepare_present_drawable(drawable.as_ptr().cast())};
      assert_eq!(prepared.is_ok(), accepted, "{format:?}: {prepared:?}");
      if accepted
      {
         let token = renderer.begin_frame(&api::FrameTarget, None);
         renderer.encode_pass(&api::DrawList::default());
         renderer.submit(token).expect("submit");
      }
   }
}

/// Cached layers keep an alpha format, so their draws need pipelines of their own.
#[test]
fn four_byte_hdr_output_composites_layers_like_eight_byte_output()
{
   let render = |pixels: HdrPixelFormat| {
      let config = MetalRendererConfig {wants_hdr: true, ..MetalRendererConfig::default()};
      let mut renderer = MetalRenderer::new_with_config_and_hdr_pixel_format(config, SdrCompositing::SrgbSourceOver, pixels).expect("renderer");
      renderer.resize(256, 256, 1.0).expect("resize");
      let rrect = |rect: api::RectF, color: api::Color| api::DrawCmd::RRect {rect, radii: [20.0; 4], color};
      let mut list = api::DrawList::default();
      list.items.extend([
         rrect(api::RectF::new(0.0, 0.0, 256.0, 256.0), api::Color::from_srgba(0.2, 0.3, 0.4, 1.0)),
         api::DrawCmd::LayerBeginWithOpacity {id: 1, rect: api::RectF::new(20.0, 20.0, 220.0, 220.0), dirty: true, opacity: 0.6},
         rrect(api::RectF::new(30.0, 30.0, 180.0, 180.0), api::Color::from_srgba(0.2, 0.9, 1.7, 1.0)),
         rrect(api::RectF::new(60.0, 60.0, 180.0, 180.0), api::Color::from_srgba(1.5, 0.4, 0.9, 0.7)),
         api::DrawCmd::LayerEnd,
      ]);
      let token = renderer.begin_frame(&api::FrameTarget, None);
      renderer.encode_pass(&list);
      renderer.submit(token).expect("submit");
      assert!(renderer.last_stats().layer_offscreen_draws > 0, "{pixels:?}: the layer must render offscreen");
      renderer.readback_color_snapshot().expect("readback").bytes
   };
   let wide = render(HdrPixelFormat::Bgra10Xr);
   let packed = render(HdrPixelFormat::Bgr10Xr);
   for (index, (wide, packed)) in wide.chunks_exact(8).zip(packed.chunks_exact(4)).enumerate()
   {
      let channel = |offset: usize| u32::from(u16::from_le_bytes([wide[offset], wide[offset + 1]]) >> 6);
      let packed = u32::from_le_bytes([packed[0], packed[1], packed[2], packed[3]]);
      assert_eq!(packed & 0x3fff_ffff, channel(4) << 20 | channel(2) << 10 | channel(0), "pixel ({}, {})", index % 256, index / 256);
   }
}

fn check_hdr(mode: SdrCompositing)
{
   let texels = render_hdr(mode);
   let at = |x: u32, y: u32| texels[(y * scene::WIDTH + x) as usize];
   assert!((at(0, 0)[3] - 1.0).abs() < 1e-3, "{mode:?}: opaque alpha decodes to {}", at(0, 0)[3]);
   // Shared rows: an 8-bit view of the extended values must match the SDR golden.
   let rgba: Vec<u8> = texels[.. (scene::WIDTH * scene::HEIGHT) as usize].iter().flat_map(|texel| {
      let encoded = match mode
      {
         SdrCompositing::SrgbSourceOver => [texel[0], texel[1], texel[2]],
         SdrCompositing::Linear => SdrCompositing::SrgbSourceOver.output_rgb([texel[0], texel[1], texel[2]]),
      };
      let byte = |value: f32| (value * 255.0).round().clamp(0.0, 255.0) as u8;
      [byte(encoded[0]), byte(encoded[1]), byte(encoded[2]), byte(texel[3])]
   }).collect();
   check_shared_rows(mode, &rgba, false, 1);
   for probe in scene::hdr_probes(mode)
   {
      let actual = at(probe.x, probe.y);
      for channel in 0 .. 3
      {
         assert!(
            (actual[channel] - probe.expected[channel]).abs() <= probe.tolerance,
            "{mode:?} {}: {actual:?}, expected {:?} ±{}", probe.label, probe.expected, probe.tolerance,
         );
      }
   }
   assert!(at(32, scene::HEIGHT + 8)[0] > 1.0, "{mode:?}: headroom above 1.0 was clipped");
}

#[test]
fn metal_hdr_srgb_source_over_matches_shared_golden_and_keeps_headroom()
{
   check_hdr(SdrCompositing::SrgbSourceOver);
}

#[test]
fn metal_hdr_srgb_source_over_stores_brand_pink_on_exact_xr_levels()
{
   let texels = render_hdr(SdrCompositing::SrgbSourceOver);
   let pink = texels[(8 * scene::WIDTH + 8) as usize];
   for (channel, byte) in scene::BRAND_PINK.into_iter().enumerate()
   {
      assert_eq!((pink[channel] * 510.0).round(), f32::from(byte) * 2.0, "brand pink channel {channel}: {pink:?}");
   }
}
