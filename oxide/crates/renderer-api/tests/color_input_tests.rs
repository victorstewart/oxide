use oxide_renderer_api::{
   color_conformance, linear_rgba8_to_srgba8, premultiply_srgba8_in_place, Color, SdrCompositing,
};

fn assert_close(actual: f32, expected: f32)
{
   assert!((actual - expected).abs() < 0.000_001, "expected {expected}, got {actual}");
}

#[test]
fn from_srgba_converts_standard_srgb_and_preserves_linear_alpha()
{
   let color = Color::from_srgba(0.04045, 0.5, 1.0, 1.25);

   assert_close(color.r, 0.04045 / 12.92);
   assert_close(color.g, 0.214_041_14);
   assert_close(color.b, 1.0);
   assert_eq!(color.a, 1.25);
}

#[test]
fn from_srgba_extends_finite_rgb_without_clamping()
{
   let color = Color::from_srgba(1.25, -0.5, -0.04045, -0.25);

   assert_close(color.r, ((1.25_f32 + 0.055) / 1.055).powf(2.4));
   assert_close(color.g, -0.214_041_14);
   assert_close(color.b, -(0.04045 / 12.92));
   assert_eq!(color.a, -0.25);
}

#[test]
fn from_srgba_preserves_non_finite_components()
{
   let color = Color::from_srgba(f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::NAN);

   assert!(color.r.is_nan());
   assert_eq!(color.g, f32::INFINITY);
   assert_eq!(color.b, f32::NEG_INFINITY);
   assert!(color.a.is_nan());
}

#[test]
fn from_srgba8_normalizes_srgb_and_linear_alpha()
{
   let color = Color::from_srgba8(0, 128, 255, 64);

   assert_eq!(color.r, 0.0);
   assert_close(color.g, 0.215_860_53);
   assert_eq!(color.b, 1.0);
   assert_close(color.a, 64.0 / 255.0);
}

#[test]
fn rgba_remains_linear_and_pack_rgba8_is_unchanged()
{
   let color = Color::rgba(0.25, 0.5, 0.75, 1.0);

   assert_eq!(color, Color { r: 0.25, g: 0.5, b: 0.75, a: 1.0 });
   assert_eq!(color.pack_rgba8(), 0xFFBF_8040);
}

#[test]
fn premultiply_srgba8_in_place_matches_scalar_linear_premultiplication()
{
   let decode = |value: u8| {
      let value = value as f32 / 255.0;
      if value <= 0.04045 {value / 12.92} else {((value + 0.055) / 1.055).powf(2.4)}
   };
   let encode = |value: f32| {
      let encoded = if value <= 0.0031308 {value * 12.92} else {1.055 * value.powf(1.0 / 2.4) - 0.055};
      (encoded * 255.0).round() as u8
   };
   let mut pixels = Vec::with_capacity(256 * 4 * 3 + 2);
   for alpha in [0_u8, 128, 255]
   {
      for channel in 0 ..= 255_u8
      {
         pixels.extend_from_slice(&[channel, 255 - channel, channel / 2, alpha]);
      }
   }
   pixels.extend_from_slice(&[7, 9]);
   let source = pixels.clone();
   premultiply_srgba8_in_place(&mut pixels);

   for (output, input) in pixels.chunks_exact(4).zip(source.chunks_exact(4))
   {
      let alpha = input[3] as f32 / 255.0;
      assert_eq!(output[3], input[3]);
      for index in 0 .. 3
      {
         assert_eq!(output[index], encode(decode(input[index]) * alpha), "{input:?}");
      }
   }
   assert_eq!(&pixels[pixels.len() - 2 ..], &[7, 9]);
}

#[test]
fn pack_srgba8_round_trips_every_srgb_byte_and_keeps_alpha_linear()
{
   for value in 0 ..= 255_u8
   {
      let packed = Color::from_srgba8(value, value, value, value).pack_srgba8();
      assert_eq!(packed.to_le_bytes(), [value; 4], "value {value}");
   }
   assert_eq!(Color::rgba(f32::NAN, 2.0, -1.0, 0.5).pack_srgba8(), 0x8000_FF00);
}

#[test]
fn linear_rgba8_to_srgba8_maps_each_linear_byte_to_its_nearest_srgb_byte()
{
   for value in 0 ..= 255_u32
   {
      let encoded = linear_rgba8_to_srgba8(value | (value << 8) | (value << 16) | 0x7f00_0000);
      let expected = Color::rgba(value as f32 / 255.0, 0.0, 0.0, 1.0).pack_srgba8() & 0xff;
      assert_eq!(encoded & 0xff, expected, "value {value}");
      assert_eq!(encoded >> 24, 0x7f);
      assert_eq!((encoded >> 8) & 0xff, expected);
   }
}

#[test]
fn color_conformance_scene_is_complete_and_its_probes_stay_inside_the_frame()
{
   assert_eq!(color_conformance::photo_srgba8().len(), (color_conformance::PHOTO_WIDTH * color_conformance::PHOTO_HEIGHT * 4) as usize);
   assert_eq!(color_conformance::coverage_a8().len(), (color_conformance::COVERAGE_WIDTH * color_conformance::COVERAGE_HEIGHT) as usize);
   let list = color_conformance::draw_list(oxide_renderer_api::ImageHandle(1), oxide_renderer_api::ImageHandle(2));
   assert_eq!(list.items.len(), 20);
   for mode in [SdrCompositing::Linear, SdrCompositing::SrgbSourceOver]
   {
      let probes = color_conformance::probes(mode);
      assert!(probes.iter().all(|probe| probe.x < color_conformance::WIDTH && probe.y < color_conformance::HEIGHT));
      assert!(probes.iter().any(|probe| probe.expected == [255, 57, 117, 255] && probe.tolerance <= 1));
   }
   assert_ne!(
      color_conformance::golden_file_name(SdrCompositing::Linear),
      color_conformance::golden_file_name(SdrCompositing::SrgbSourceOver),
   );
}

#[test]
fn sdr_compositing_output_rgb_encodes_only_for_srgb_source_over()
{
   let linear = Color::from_srgba8(219, 100, 5, 255);
   let rgb = [linear.r, linear.g, linear.b];
   assert_eq!(SdrCompositing::Linear.output_rgb(rgb), rgb);
   let encoded = SdrCompositing::SrgbSourceOver.output_rgb(rgb);
   for (channel, expected) in [219_u8, 100, 5].into_iter().enumerate()
   {
      assert_close(encoded[channel], f32::from(expected) / 255.0);
   }
   assert_close(SdrCompositing::SrgbSourceOver.output_rgb([-0.5, 0.0, 1.0])[0], -0.735_356_9);
}
