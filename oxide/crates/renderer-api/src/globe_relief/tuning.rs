//! Every fixed choice behind the raised globe's look and cost, in one place.
//!
//! Change a number here and rebuild. The one globe shader compiles these
//! constants for every backend, so the platforms stay identical. The five layer strengths an
//! app sets per pass are in [`GlobeReliefLook`](super::GlobeReliefLook).
//!
//! Lengths are globe radii (equal to radians along the surface) unless noted.
//! Colors are linear light. View directions are x right, y up, z to the viewer.

/// One tunable as the shaders see it: its name and one, two or three values.
type Entry = (&'static str, &'static [f32]);

macro_rules! tuning
{
   ($($(#[$doc:meta])* $name:ident = [$($value:expr),+];)+) =>
   {
      $($(#[$doc])* pub const $name: &[f32] = &[$($value),+];)+
      /// Every tunable, in declaration order.
      pub const ALL: &[Entry] = &[$((stringify!($name), $name)),+];
   };
}

tuning!
{
   // Light
   /// Direction toward the key light, in view space.
   LIGHT_DIRECTION = [-0.50, 0.62, 0.62];

   // Region shape
   /// Height of a region at full raise.
   RAISE_HEIGHT = [0.034];
   /// Width of the rounded edge.
   BEVEL_WIDTH = [0.026];
   /// Share of the height that rises as a sheer wall below the rounded edge.
   WALL_SHARE = [0.42];
   /// Smoothing of the outline that shapes the rounded edge, as a deviation.
   BEVEL_SMOOTHING = [0.0094];

   // Rim light
   /// Screen direction the warm side of the rim light faces.
   RIM_AXIS = [-0.75, 0.66];
   RIM_WARM = [1.0, 0.13, 0.34];
   RIM_COOL = [0.12, 0.10, 0.85];
   /// Outside the globe: tight strength and falloff, then wide strength and falloff.
   HALO_TIGHT = [0.34, 42.0];
   HALO_WIDE = [0.075, 9.0];
   /// Rim brightness where the two colors meet, outside and inside the outline.
   RIM_WAIST = [0.35, 0.22];
   /// Inside the outline: broad strength and exponent, then edge strength and exponent.
   RIM_BROAD = [0.42, 3.2];
   RIM_EDGE = [0.90, 12.0];

   // Sea
   /// Base color, sRGB-encoded.
   SEA_COLOR = [0.031373, 0.039216, 0.047059];
   /// Soft highlight: encoded strength and exponent.
   SEA_SHEEN = [0.012, 6.0];
   /// Brightness facing away from the light, then the gain toward it.
   SEA_LIGHT = [0.55, 1.6];
   /// Extra cool light on the lit side.
   SEA_LIFT = [0.006, 0.007, 0.011];

   // Region shadow on the sea
   SHADOW_STRENGTH = [0.92];
   /// Distance over which a shadow fades out.
   SHADOW_REACH = [0.18];
   /// Width of a shadow's edge at the wall, and its growth with distance.
   SHADOW_SOFTNESS = [0.006, 0.10];
   /// Darkening at the foot of the wall: strength and falloff distance.
   SHADOW_CONTACT = [0.55, 0.012];

   // Neon on the sea: strength and falloff distance of each layer.
   NEON_CORE = [0.42, 0.013];
   NEON_MIDDLE = [0.17, 0.045];
   NEON_WIDE = [0.045, 0.15];
   /// Extra neon at full raise, and how far neon ignores the region's shadow there.
   NEON_RAISED = [0.90, 0.45];
   /// Distance over which neighboring coasts blend their colors.
   NEON_BLEND = [0.07];

   // Region surface
   /// Brightness facing away from the light, then the gain toward it.
   LAND_LIGHT = [0.30, 1.02];
   BEVEL_LIGHT = [0.45, 0.78];
   WALL_LIGHT = [0.30, 0.95];
   /// Width of the wall's color band, and its strength.
   WALL_BAND = [0.0045, 0.85];
   /// White highlight: strength and exponent, then colored highlight.
   GLINT_WHITE = [0.32, 70.0];
   GLINT_COLOR = [0.10, 12.0];
   /// Lit tube along the top edge: least half width, then width in line pixels.
   TUBE_WIDTH = [0.0024, 0.75];
   /// Tube color gain and lift, then its strength.
   TUBE_LIGHT = [1.35, 0.10, 0.90];
   /// Light the tube spills inward: strength and falloff distance.
   TUBE_SPILL = [0.22, 0.016];
   /// Neon strength at which the tube is fully lit is one over this.
   TUBE_GAIN = [1.9];
   /// Neon washing inward over the surface: near and broad strength and falloff.
   NEON_INNER = [0.62, 0.017];
   NEON_INNER_BROAD = [0.10, 0.06];
   /// Line between areas: soft and sharp strength, then widths in line pixels.
   SEAM_STRENGTH = [0.22, 0.62];
   SEAM_WIDTH = [1.6, 0.62];

   // City lights
   /// Block side, then avenue spacing in blocks along each street direction.
   STREET_BLOCK = [0.0092];
   STREET_AVENUES = [4.0, 7.0];
   STREET_WARMTH = [1.0, 0.72, 0.42];
   /// Share of blocks lit at full density.
   STREET_FILL = [0.80];
   /// Surface brightness kept under the lights.
   STREET_GROUND = [0.20];
   /// Street brightness everywhere, then its gain with density.
   STREET_GLOW = [0.03, 0.22];

   // Polish
   /// Reflection on the sea, then on the regions.
   POLISH_REFLECTION = [1.15, 0.75];
   POLISH_WARM = [0.275, 0.025, 0.08];
   POLISH_COOL = [0.075, 0.045, 0.465];
   /// Window-shaped highlights near the rim.
   POLISH_WINDOW = [0.17, 0.1224, 0.1428];
   POLISH_BOUNCE = [0.056, 0.0512, 0.16];
   /// Region colors mirrored at the shore: strength and falloff distance.
   POLISH_SHORE = [0.10, 0.022];

   // Output
   /// Encoded level where highlights start to compress, and by how much.
   HIGHLIGHT_KNEE = [0.88, 0.45];

   // Cost. Each trades sharpness for speed.
   /// Most outline-search samples per pixel, and the shortest advance in pixels.
   MARCH_STEPS = [40.0];
   MARCH_STEP = [0.35];
   /// Halvings that sharpen the outline once a sample crosses it.
   MARCH_REFINE = [4.0];
   /// Most shadow samples per sea pixel near a region, and their least spacing.
   SHADOW_STEPS = [14.0];
   SHADOW_STEP = [0.004];
}

/// The tunables as WGSL constants, each prefixed `RELIEF_`.
#[must_use]
pub fn wgsl_source() -> String
{
   ALL.iter().map(|(name, values)| {
      let list = values.iter().map(|value| format!("{value:?}")).collect::<Vec<_>>().join(", ");
      match values.len()
      {
         1 => format!("const RELIEF_{name}: f32 = {list};\n"),
         count => format!("const RELIEF_{name} = vec{count}f({list});\n"),
      }
   }).collect()
}

#[cfg(test)]
mod tests
{
   use super::*;

   #[test]
   fn the_shader_receives_every_tunable()
   {
      let source = wgsl_source();
      assert!(source.contains("const RELIEF_RAISE_HEIGHT: f32 = 0.034;"));
      assert!(source.contains("const RELIEF_NEON_CORE = vec2f(0.42, 0.013);"));
      assert_eq!(source.lines().count(), ALL.len());
      assert!(ALL.iter().all(|(_, values)| (1..=3).contains(&values.len()) && values.iter().all(|v| v.is_finite())));
   }
}
