#pragma once

// Renderer API colors and sRGB texture samples are linear.  Normal pipelines
// write those values to an sRGB attachment, which performs the output
// conversion after linear blending.  Opt-in sRGB pipelines, specialized with
// oxide_srgb_compositing at pipeline creation, instead write encoded source RGB
// to an unorm attachment so source-over occurs in the same sRGB domain as the
// UIKit baseline.  Alpha is always linear.
constant bool oxide_srgb_compositing [[function_constant(0)]];

inline float oxide_linear_to_srgb(float value)
{
    float magnitude = abs(value);
    float encoded = magnitude <= 0.0031308
        ? magnitude * 12.92
        : 1.055 * pow(magnitude, 1.0 / 2.4) - 0.055;
    return copysign(encoded, value);
}

// RGBA image storage is premultiplied in linear light before filtering.
inline float4 straight_image_sample(float4 color)
{
    if (color.a > 1e-6) color.rgb /= color.a;
    else color.rgb = float3(0.0);
    return color;
}

inline float4 source_to_output(float4 color)
{
    if (oxide_srgb_compositing)
    {
        color.rgb = float3(
            oxide_linear_to_srgb(color.r),
            oxide_linear_to_srgb(color.g),
            oxide_linear_to_srgb(color.b)
        );
    }
    return color;
}

// Vertex::rgba arrives (UChar4Normalized) as sRGB-encoded RGB with linear alpha,
// which is already the sRGB compositing output domain; Linear decodes it.
inline float4 vertex_color_to_output(float4 color)
{
   if (!oxide_srgb_compositing)
   {
      float3 linear = select(pow((color.rgb + 0.055) / 1.055, float3(2.4)),
         color.rgb / 12.92, color.rgb <= float3(0.04045));
      color.rgb = linear;
   }
   return color;
}

// Effects sample output-domain render targets, but material/tint arithmetic
// keeps its linear-input contract before returning to the selected output space.
inline float4 output_to_source(float4 color)
{
   if (oxide_srgb_compositing)
   {
      float3 magnitude = abs(color.rgb);
      float3 linear = select(pow((magnitude + 0.055) / 1.055, float3(2.4)),
         magnitude / 12.92, magnitude <= float3(0.04045));
      color.rgb = copysign(linear, color.rgb);
   }
   return color;
}
