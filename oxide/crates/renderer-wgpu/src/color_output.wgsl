fn oxide_linear_to_srgb(value: f32) -> f32 {
   let magnitude = abs(value);
   let encoded = select(1.055 * pow(magnitude, 1.0 / 2.4) - 0.055, magnitude * 12.92, magnitude <= 0.0031308);
   return select(-encoded, encoded, value >= 0.0);
}

fn oxide_srgb_to_linear(value: f32) -> f32 {
   let magnitude = abs(value);
   let linear = select(pow((magnitude + 0.055) / 1.055, 2.4), magnitude / 12.92, magnitude <= 0.04045);
   return select(-linear, linear, value >= 0.0);
}

// 8-bit vertex and instance colors arrive as `Color::pack_srgba8`: RGB sRGB-encoded,
// alpha linear. Decoding here restores the linear source color Metal receives as floats.
fn oxide_vertex_color(packed: vec4<f32>) -> vec4<f32> {
   return vec4<f32>(
      oxide_srgb_to_linear(packed.r),
      oxide_srgb_to_linear(packed.g),
      oxide_srgb_to_linear(packed.b),
      packed.a,
   );
}

// Per-vertex colors that vary across a primitive (solid gradients) interpolate in
// the selected blend space: linear light for Linear, encoded values for
// SrgbSourceOver, as CSS and UIKit gradients do. The packed form is already sRGB.
fn oxide_vertex_color_to_output(packed: vec4<f32>) -> vec4<f32> {
   if (OXIDE_SRGB_COMPOSITING) {
      return packed;
   }
   return oxide_vertex_color(packed);
}

// RGBA image storage is premultiplied in linear light before filtering.
fn straight_image_sample(color: vec4<f32>) -> vec4<f32> {
   if (color.a > 1e-6) {
      return vec4<f32>(color.rgb / color.a, color.a);
   }
   return vec4<f32>(0.0, 0.0, 0.0, color.a);
}

fn source_to_output(color: vec4<f32>) -> vec4<f32> {
   if (OXIDE_SRGB_COMPOSITING) {
      return vec4<f32>(
         oxide_linear_to_srgb(color.r),
         oxide_linear_to_srgb(color.g),
         oxide_linear_to_srgb(color.b),
         color.a,
      );
   }
   return color;
}

// Effects sample output-domain render targets, but material and tint arithmetic
// keeps its linear-input contract before returning to the selected output space.
fn output_to_source(color: vec4<f32>) -> vec4<f32> {
   if (OXIDE_SRGB_COMPOSITING) {
      return vec4<f32>(
         oxide_srgb_to_linear(color.r),
         oxide_srgb_to_linear(color.g),
         oxide_srgb_to_linear(color.b),
         color.a,
      );
   }
   return color;
}
