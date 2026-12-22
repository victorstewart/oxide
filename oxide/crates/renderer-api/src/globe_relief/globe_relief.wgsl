// Raised-region globe: the one shader source every renderer backend compiles.
//
// `wgsl_source` in ../globe_relief.rs puts the RELIEF_ constants of tuning.rs
// above this text. The WebGPU renderer compiles it as is, and the Metal
// renderer's build translates it. Layouts, light and camera inputs are owned by
// ../globe_relief.rs.

struct GlobeReliefBake {
   center_half: vec4f,
   east_size: vec4f,
   north_sigma: vec4f,
   step: vec4f,
};

struct GlobeReliefAreaRaster {
   @builtin(position) position: vec4f,
   @location(0) @interpolate(flat) area: u32,
};

// Seeds store outline positions in eighths of an outline subpixel.
const RELIEF_NO_SEED: u32 = 0xffffffffu;
const RELIEF_SEED_UNITS: f32 = 8.0;
const RELIEF_OUTLINE_SCALE: i32 = 2;

// Bake steps bind their inputs here; the globe pass binds its own set below.
//
// After the outline is rasterized, every bake step is a compute shader over
// storage buffers. Safari spends about 0.23 s compiling each shader that reads
// or writes a texture, and about 0.01 s on one that does not.
//
// `cells` hold one byte per outline subpixel or area texel, and `field` holds
// four half floats per texel. Both use the row padding a texture copy needs.
@group(0) @binding(0) var<uniform> bake: GlobeReliefBake;
@group(0) @binding(1) var<storage, read> cells_in: array<u32>;
@group(0) @binding(2) var<storage, read_write> cells_out: array<u32>;
@group(0) @binding(3) var<storage, read> seeds_in: array<vec2u>;
@group(0) @binding(4) var<storage, read_write> seeds_out: array<vec2u>;
@group(0) @binding(5) var<storage, read> field_in: array<vec2u>;
@group(0) @binding(6) var<storage, read_write> field_out: array<vec2u>;

fn relief_quad(vertex: u32) -> vec2f {
   return vec2f(f32((vertex << 1u) & 2u), f32(vertex & 2u)) * 2.0 - 1.0;
}

// Lambert's equal-area plane needs no trigonometry to look up.
fn relief_plane(p: vec3f, center: vec3f, east: vec3f, north: vec3f) -> vec2f {
   return vec2f(dot(p, east), dot(p, north)) * sqrt(2.0 / max(1.0 + dot(p, center), 1.0e-4));
}

@vertex
fn vs_globe_relief_area(@location(0) position: vec3f, @location(1) area: u32) -> GlobeReliefAreaRaster {
   let plane = relief_plane(normalize(position), bake.center_half.xyz, bake.east_size.xyz, bake.north_sigma.xyz) / bake.center_half.w;
   var out: GlobeReliefAreaRaster;
   out.position = vec4f(plane.x, -plane.y, 0.0, 1.0);
   out.area = area;
   return out;
}

@fragment
fn fs_globe_relief_area(in: GlobeReliefAreaRaster) -> @location(0) u32 {
   return in.area;
}

fn relief_field_size() -> i32 {
   return i32(bake.east_size.w);
}

// Bytes in one row of `size` cells.
fn relief_cell_stride(size: i32) -> i32 {
   return (size + 255) / 256 * 256;
}

fn relief_field_index(p: vec2i) -> i32 {
   return p.y * relief_field_size() + p.x;
}

fn relief_area_at(p: vec2i) -> u32 {
   let size = relief_field_size() * RELIEF_OUTLINE_SCALE;
   if (any(p < vec2i(0)) || any(p >= vec2i(size))) { return 0u; }
   let cell = p.y * relief_cell_stride(size) + p.x;
   return (cells_in[cell / 4] >> (u32(cell % 4) * 8u)) & 0xffu;
}

// Closes the hairline cracks that unmatched triangle edges leave in an outline.
fn relief_closed(p: vec2i) -> u32 {
   let own = relief_area_at(p);
   if (own != 0u) { return own; }
   var nearby = 0u;
   for (var y = -1; y <= 1; y++) {
      for (var x = -1; x <= 1; x++) { nearby = max(nearby, relief_area_at(p + vec2i(x, y))); }
   }
   if (nearby == 0u) { return 0u; }
   for (var y = -1; y <= 1; y++) {
      for (var x = -1; x <= 1; x++) {
         var reached = 0u;
         for (var v = -1; v <= 1; v++) {
            for (var u = -1; u <= 1; u++) { reached = max(reached, relief_area_at(p + vec2i(x + u, y + v))); }
         }
         if (reached == 0u) { return 0u; }
      }
   }
   return nearby;
}

// Each invocation writes the four cells of one word.
@compute @workgroup_size(8, 8)
fn cs_globe_relief_close(@builtin(global_invocation_id) id: vec3u) {
   let size = relief_field_size() * RELIEF_OUTLINE_SCALE;
   let first = vec2i(i32(id.x) * 4, i32(id.y));
   if (first.x >= size || first.y >= size) { return; }
   var word = 0u;
   for (var i = 0; i < 4; i++) { word |= relief_closed(first + vec2i(i, 0)) << (u32(i) * 8u); }
   cells_out[(first.y * relief_cell_stride(size) + first.x) / 4] = word;
}

// A seed packs its two 16-bit coordinates into one word.
fn relief_seed(sum: vec3f) -> u32 {
   if (sum.z == 0.0) { return RELIEF_NO_SEED; }
   let at = vec2u(round(sum.xy / sum.z * RELIEF_SEED_UNITS));
   return at.x | (at.y << 16u);
}

fn relief_seed_position(seed: u32) -> vec2f {
   return vec2f(f32(seed & 0xffffu), f32(seed >> 16u));
}

// Seeds each texel with the mean outline and seam position inside it.
@compute @workgroup_size(8, 8)
fn cs_globe_relief_seed(@builtin(global_invocation_id) id: vec3u) {
   let texel = vec2i(id.xy);
   let size = relief_field_size();
   if (any(texel >= vec2i(size))) { return; }
   let base = texel * RELIEF_OUTLINE_SCALE;
   var coast = vec3f(0.0);
   var seam = vec3f(0.0);
   for (var y = 0; y < RELIEF_OUTLINE_SCALE; y++) {
      for (var x = 0; x < RELIEF_OUTLINE_SCALE; x++) {
         let p = base + vec2i(x, y);
         let own = relief_area_at(p);
         if (own == 0u) { continue; }
         for (var i = 0; i < 4; i++) {
            let side = (i & 1) * 2 - 1;
            let offset = select(vec2i(0, side), vec2i(side, 0), i < 2);
            let other = relief_area_at(p + offset);
            let edge = vec3f(vec2f(p) + 0.5 + vec2f(offset) * 0.5, 1.0);
            if (other == 0u) { coast += edge; }
            else if (other != own) { seam += edge; }
         }
      }
   }
   seeds_out[texel.y * size + texel.x] = vec2u(relief_seed(coast), relief_seed(seam));
}

fn relief_seed_distance(seed: u32, at: vec2f) -> f32 {
   if (seed == RELIEF_NO_SEED) { return 1.0e30; }
   let delta = relief_seed_position(seed) - at;
   return dot(delta, delta);
}

// Center of a field texel in seed units.
fn relief_seed_center(p: vec2i) -> vec2f {
   return (vec2f(p) + 0.5) * f32(RELIEF_OUTLINE_SCALE) * RELIEF_SEED_UNITS;
}

@compute @workgroup_size(8, 8)
fn cs_globe_relief_jump(@builtin(global_invocation_id) id: vec3u) {
   let p = vec2i(id.xy);
   let size = relief_field_size();
   if (any(p >= vec2i(size))) { return; }
   let jump = i32(bake.step.x);
   let at = relief_seed_center(p);
   var seeds = vec2u(RELIEF_NO_SEED);
   var nearest = vec2f(1.0e30);
   for (var y = -1; y <= 1; y++) {
      for (var x = -1; x <= 1; x++) {
         let q = p + vec2i(x, y) * jump;
         if (any(q < vec2i(0)) || any(q >= vec2i(size))) { continue; }
         let seed = seeds_in[q.y * size + q.x];
         let gaps = vec2f(relief_seed_distance(seed.x, at), relief_seed_distance(seed.y, at));
         if (gaps.x < nearest.x) { nearest.x = gaps.x; seeds.x = seed.x; }
         if (gaps.y < nearest.y) { nearest.y = gaps.y; seeds.y = seed.y; }
      }
   }
   seeds_out[p.y * size + p.x] = seeds;
}

// Position on the unit sphere in the region's own frame.
fn relief_unproject(plane: vec2f) -> vec3f {
   let r2 = min(dot(plane, plane), 4.0);
   return vec3f(plane * sqrt(max(1.0 - r2 * 0.25, 0.0)), 1.0 - r2 * 0.5);
}

fn relief_angle(seed: u32, at: vec2f, unit: f32, half_side: f32) -> f32 {
   if (seed == RELIEF_NO_SEED) { return 4.0; }
   let chord = distance(relief_unproject(at * unit - half_side), relief_unproject(relief_seed_position(seed) * unit - half_side));
   return chord * (1.0 + chord * chord / 24.0);
}

// A field texel packs the signed coast distance (positive on land), a copy of it
// for smoothing, and the seam distance, all in radians along the surface. Returns
// the texel's area.
fn relief_resolve(p: vec2i) -> u32 {
   let base = p * RELIEF_OUTLINE_SCALE;
   let half_side = bake.center_half.w;
   let at = relief_seed_center(p);
   let texel = 2.0 * half_side / bake.east_size.w;
   let unit = texel / (f32(RELIEF_OUTLINE_SCALE) * RELIEF_SEED_UNITS);
   let seed = seeds_in[p.y * relief_field_size() + p.x];
   var covered = 0.0;
   var area = 0u;
   var fallback = 0u;
   for (var y = -1; y <= 2; y++) {
      for (var x = -1; x <= 2; x++) {
         let value = relief_area_at(base + vec2i(x, y));
         if (value == 0u) { continue; }
         covered += 1.0 / 16.0;
         fallback = max(fallback, value);
         if (x >= 0 && x <= 1 && y >= 0 && y <= 1) { area = max(area, value); }
      }
   }
   var coast = relief_angle(seed.x, at, unit, half_side);
   if (covered == 0.0) { coast = -coast; }
   // Coverage places an outline inside its texel more finely than one seed can.
   else if (covered < 1.0) { coast = (covered - 0.5) * 2.0 * texel; }
   field_out[relief_field_index(p)] = vec2u(
      pack2x16float(vec2f(coast)), pack2x16float(vec2f(relief_angle(seed.y, at, unit, half_side), 0.0)));
   return select(fallback, area, area != 0u);
}

@compute @workgroup_size(8, 8)
fn cs_globe_relief_resolve(@builtin(global_invocation_id) id: vec3u) {
   let size = relief_field_size();
   let first = vec2i(i32(id.x) * 4, i32(id.y));
   if (first.x >= size || first.y >= size) { return; }
   var word = 0u;
   for (var i = 0; i < 4 && first.x + i < size; i++) { word |= relief_resolve(first + vec2i(i, 0)) << (u32(i) * 8u); }
   cells_out[(first.y * relief_cell_stride(size) + first.x) / 4] = word;
}

@compute @workgroup_size(8, 8)
fn cs_globe_relief_smooth(@builtin(global_invocation_id) id: vec3u) {
   let p = vec2i(id.xy);
   let last = vec2i(relief_field_size() - 1);
   if (any(p > last)) { return; }
   let direction = vec2i(bake.step.yz);
   let sigma = max(bake.north_sigma.w, 0.25);
   let reach = min(i32(ceil(sigma * 2.6)), 32);
   var sum = 0.0;
   var weight = 0.0;
   for (var i = -reach; i <= reach; i++) {
      let w = exp(-f32(i * i) / (2.0 * sigma * sigma));
      sum += w * unpack2x16float(field_in[relief_field_index(clamp(p + direction * i, vec2i(0), last))].x).y;
      weight += w;
   }
   let index = relief_field_index(p);
   let texel = field_in[index];
   field_out[index] = vec2u(pack2x16float(vec2f(unpack2x16float(texel.x).x, sum / weight)), texel.y);
}

struct GlobeReliefRegion {
   center_half: vec4f,
   east_seed: vec4f,
   north_angle: vec4f,
   vivid: vec4f,
   seam: vec4f,
};

struct GlobeReliefParams {
   eye_sphere: vec4f,
   ray_count: vec4f,
   ray_x_pixel: vec4f,
   ray_y_line: vec4f,
   right_cap: vec4f,
   up_halo: vec4f,
   toward_viewer: vec4f,
   light_encoded: vec4f,
   look: vec4f,
   cap_lights: vec4f,
   regions: array<GlobeReliefRegion, 4>,
   area_colors: array<vec4f, 128>,
};

struct GlobeReliefRaster {
   @builtin(position) position: vec4f,
   @location(0) ndc: vec2f,
};

@group(0) @binding(7) var<uniform> g: GlobeReliefParams;
// The baked fields and areas of every region, one layer after another. They stay
// in buffers because Safari takes about 450 ms longer to compile this shader when
// it reads a texture.
@group(0) @binding(8) var<storage, read> fields: array<vec2u>;
@group(0) @binding(9) var<storage, read> area_cells: array<u32>;

const RELIEF_FAR: f32 = 0.38;

@vertex
fn vs_globe_relief(@builtin(vertex_index) vertex: u32) -> GlobeReliefRaster {
   var out: GlobeReliefRaster;
   out.ndc = relief_quad(vertex);
   out.position = vec4f(out.ndc, 0.0, 1.0);
   return out;
}

fn relief_encode(color: vec3f) -> vec3f {
   let c = max(color, vec3f(0.0));
   return select(1.055 * pow(c, vec3f(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3f(0.0031308));
}

fn relief_decode(c: vec3f) -> vec3f {
   return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045));
}

fn relief_hash(p: vec2f) -> f32 {
   var q = fract(vec3f(p.xyx) * 0.1031);
   q += dot(q, q.yzx + 33.33);
   return fract((q.x + q.y) * q.z);
}

fn relief_noise(p: vec2f) -> f32 {
   let i = floor(p);
   let t = fract(p);
   let f = t * t * (3.0 - 2.0 * t);
   return mix(mix(relief_hash(i), relief_hash(i + vec2f(1.0, 0.0)), f.x),
      mix(relief_hash(i + vec2f(0.0, 1.0)), relief_hash(i + vec2f(1.0, 1.0)), f.x), f.y);
}

// One word of a field texel, clamped to the field's edge.
fn relief_field_texel(p: vec2i, region: u32, word: u32) -> vec2f {
   let size = i32(g.toward_viewer.w);
   let at = clamp(p, vec2i(0), vec2i(size - 1));
   return unpack2x16float(fields[(i32(region) * size + at.y) * size + at.x][word]);
}

// One word of a region's field, blended between the four texels around `uv`.
fn relief_field(uv: vec2f, region: u32, word: u32) -> vec2f {
   let texel = uv * g.toward_viewer.w - 0.5;
   let corner = vec2i(floor(texel));
   let weight = fract(texel);
   return mix(
      mix(relief_field_texel(corner, region, word), relief_field_texel(corner + vec2i(1, 0), region, word), weight.x),
      mix(relief_field_texel(corner + vec2i(0, 1), region, word), relief_field_texel(corner + vec2i(1, 1), region, word), weight.x), weight.y);
}

fn relief_area(p: vec2i, region: i32) -> u32 {
   let size = i32(g.toward_viewer.w);
   let cell = (region * size + p.y) * relief_cell_stride(size) + p.x;
   return (area_cells[cell / 4] >> (u32(cell % 4) * 8u)) & 0xffu;
}

// Raw and smoothed signed coast distance of one region.
fn relief_region(i: u32, p: vec3f) -> vec2f {
   let center = g.regions[i].center_half;
   let uv = relief_plane(p, center.xyz, g.regions[i].east_seed.xyz, g.regions[i].north_angle.xyz) / center.w;
   if (max(abs(uv.x), abs(uv.y)) >= 0.995) { return vec2f(-RELIEF_FAR); }
   return relief_field(uv * 0.5 + 0.5, i, 0u);
}

fn relief_cap(p: vec3f) -> f32 {
   let radius = g.right_cap.w;
   return select(-4.0, radius - acos(min(abs(p.y), 1.0)), radius > 0.0);
}

// Nearest coast among the caps (bit 8) and regions whose bit is set in `mask`.
fn relief_land(mask: u32, p: vec3f) -> vec2f {
   var land = vec2f(-4.0);
   if ((mask & 256u) != 0u) { land = vec2f(relief_cap(p)); }
   for (var i = 0u; i < 4u; i++) {
      if ((mask & (1u << i)) == 0u) { continue; }
      let d = relief_region(i, p);
      if (d.x > land.x) { land = d; }
   }
   return land;
}

fn relief_height(land: vec2f, height: f32) -> f32 {
   if (land.x <= 0.0) { return -1.0; }
   let x = 1.0 - saturate((land.y + 0.004) / RELIEF_BEVEL_WIDTH);
   return height * mix(RELIEF_WALL_SHARE, 1.0, sqrt(1.0 - x * x));
}

fn relief_rim_color(direction: vec2f) -> vec3f {
   return mix(RELIEF_RIM_COOL, RELIEF_RIM_WARM, smoothstep(-0.9, 0.9, dot(direction, normalize(RELIEF_RIM_AXIS))));
}

fn relief_star(p: vec2f, scale: f32, threshold: f32) -> f32 {
   let i = floor(p * scale);
   let r = relief_hash(i);
   if (r < threshold) { return 0.0; }
   let jitter = vec2f(relief_hash(i + 7.3), relief_hash(i + 3.1)) - 0.5;
   let d = length(fract(p * scale) - 0.5 - jitter * 0.7);
   return (1.0 - smoothstep(0.0, 0.09 * (0.4 + r * 0.6), d)) * (0.35 + 0.65 * relief_hash(i + 9.0));
}

// Surroundings the polished surface reflects, in view space.
fn relief_surroundings(r: vec3f) -> vec3f {
   var c = RELIEF_POLISH_WARM * exp(-3.2 * (1.0 - dot(r, normalize(vec3f(-0.95, 0.25, -0.1)))))
      + RELIEF_POLISH_COOL * exp(-2.6 * (1.0 - dot(r, normalize(vec3f(0.8, -0.5, 0.0)))));
   let front = smoothstep(0.1, 0.5, r.z);
   if (front > 0.0) {
      let s = vec2f(atan2(r.x, r.z), asin(clamp(r.y, -1.0, 1.0)));
      c += vec3f(0.9, 0.9, 1.0) * relief_star(s * vec2f(cos(s.y), 1.0) + 4.0, 7.0, 0.80) * 3.0 * front;
   }
   return c;
}

// Rolls highlights off, then dithers away the banding of 8-bit targets.
fn relief_finish_encoded(encoded: vec3f, at: vec2f) -> vec3f {
   return encoded - max(encoded - RELIEF_HIGHLIGHT_KNEE.x, vec3f(0.0)) * RELIEF_HIGHLIGHT_KNEE.y + (relief_hash(at) - 0.5) / 255.0;
}

// Straight-alpha source that adds `light` to a dim backdrop scaled by `shade`.
// Blend-space addition overshoots linear light, so brighter light hides more.
fn relief_over_backdrop(light: vec3f, shade: f32) -> vec4f {
   let encoded = min(relief_encode(light), vec3f(1.0));
   let peak = max(encoded.r, max(encoded.g, encoded.b));
   return vec4f(encoded, 1.0 - shade * (1.0 - peak / (peak + 0.1)));
}

// Every fragment color is sRGB-encoded until this returns it to the output space.
fn relief_output(encoded: vec4f) -> vec4f {
   if (g.light_encoded.w > 0.5) { return encoded; }
   return vec4f(relief_decode(encoded.rgb), encoded.a);
}

// Clearance between a point and the raised land, in globe radii: exact beside a
// wall, slightly long over the bevel, negative inside.
fn relief_clearance(mask: u32, p: vec3f, height: f32) -> f32 {
   let r = length(p);
   let land = relief_land(mask, p / r);
   let above = r - 1.0 - relief_height(land, height);
   if (land.x > 0.0) { return above; }
   return length(vec2f(land.x, max(r - 1.0 - height * RELIEF_WALL_SHARE, 0.0)));
}

// Light every surface shares: polish, then the rim light. `normal` is the lit
// normal, `n` the globe's.
fn relief_finish(color: vec3f, ray: vec3f, normal: vec3f, n: vec3f, reflection: f32, shade: f32) -> vec3f {
   let rim = g.look.x;
   let polish = g.look.w;
   let v = -ray;
   let ndv = max(dot(n, v), 0.0);
   var surface = color;
   let disc = vec2f(dot(n, g.right_cap.xyz), dot(n, g.up_halo.xyz));
   let radius = length(disc);
   let around = disc / max(radius, 1.0e-4);
   if (polish > 0.0)
   {
      let mirrored = reflect(ray, normal);
      let r = vec3f(dot(mirrored, g.right_cap.xyz), dot(mirrored, g.up_halo.xyz), dot(mirrored, g.toward_viewer.xyz));
      let fresnel = 0.05 + 0.95 * pow(1.0 - max(dot(normal, v), 0.0), 5.0);
      surface += polish * relief_surroundings(r) * fresnel * reflection * mix(1.0, shade, 0.6);
      // Window light: a crisp outer edge that melts inward, with a faint bounce opposite.
      if (radius > 0.77)
      {
         let key = 1.0 - smoothstep(0.55, 1.02, acos(clamp(dot(around, normalize(vec2f(-0.72, 0.69))), -1.0, 1.0)));
         let bounce = 1.0 - smoothstep(0.25, 0.62, acos(clamp(dot(around, normalize(vec2f(0.72, -0.69))), -1.0, 1.0)));
         surface += polish * (RELIEF_POLISH_WINDOW * key * (1.0 - smoothstep(0.915, 0.925, radius)) * smoothstep(0.9249 - 0.14 * key, 0.925, radius)
            + RELIEF_POLISH_BOUNCE * bounce * (1.0 - smoothstep(0.938, 0.945, radius)) * smoothstep(0.9449 - 0.07 * bounce, 0.945, radius));
      }
   }
   if (rim > 0.0)
   {
      let grazing = 1.0 - ndv;
      let side = mix(RELIEF_RIM_WAIST.y, 1.0, pow(abs(dot(around, normalize(RELIEF_RIM_AXIS))), 1.5));
      surface += rim * relief_rim_color(around) * side * (pow(grazing, RELIEF_RIM_BROAD.y) * RELIEF_RIM_BROAD.x + pow(grazing, RELIEF_RIM_EDGE.y) * RELIEF_RIM_EDGE.x);
   }
   return surface;
}

// The sea at `q`, with the regions' shadow and glow. `coast` is the nearest
// signed coast distance.
fn relief_sea(q: vec3f, ray: vec3f, coast: f32, cap: f32, region_land: array<vec2f, 4>, shadow_mask: u32, height: f32) -> vec4f {
   let rim = g.look.x;
   let raise = g.look.y;
   let neon = g.look.z;
   let polish = g.look.w;
   let lights = g.cap_lights.w;
   let light = g.light_encoded.xyz;
   let count = u32(g.ray_count.w);
   let n = normalize(q);
   let ndl = max(dot(n, light), 0.0);
   var shade = 1.0;
   let e = max(-coast, 0.0);
   if (raise > 0.0)
   {
      if (shadow_mask != 0u)
      {
         // Advance by the clearance, so samples gather where light grazes land.
         var hidden = 0.0;
         var t = RELIEF_SHADOW_STEP;
         for (var i = 0; i < i32(RELIEF_SHADOW_STEPS); i++) {
            let clearance = relief_clearance(shadow_mask, q + light * t, height);
            hidden = max(hidden, (1.0 - smoothstep(-0.5, 1.0, clearance / (RELIEF_SHADOW_SOFTNESS.x + RELIEF_SHADOW_SOFTNESS.y * t))) * (1.0 - t / RELIEF_SHADOW_REACH));
            t += max(clearance, RELIEF_SHADOW_STEP);
            if (t >= RELIEF_SHADOW_REACH) { break; }
         }
         shade = mix(1.0, 1.0 - RELIEF_SHADOW_STRENGTH * hidden, raise);
      }
      shade *= mix(1.0, 1.0 - RELIEF_SHADOW_CONTACT.x * exp(-e / RELIEF_SHADOW_CONTACT.y), raise);
   }
   // Glow from every entry_tby coast, weighted by distance.
   var glow = vec3f(0.0);
   if (neon > 0.0 || polish > 0.0 || lights > 0.0)
   {
      var weights = 1.0e-5;
      if (g.right_cap.w > 0.0)
      {
         let w = exp(min(cap, 0.0) / RELIEF_NEON_BLEND) * 0.6;
         weights += w;
         glow += w * g.cap_lights.rgb * 1.1;
      }
      for (var i = 0u; i < count; i++)
      {
         let w = exp(min(region_land[i].x, 0.0) / RELIEF_NEON_BLEND);
         weights += w;
         glow += w * g.regions[i].vivid.rgb;
      }
      glow /= weights;
   }
   let added = glow * (neon * mix(shade, 1.0, RELIEF_NEON_RAISED.y * raise) * (1.0 + RELIEF_NEON_RAISED.x * raise)
      * (exp(-e / RELIEF_NEON_CORE.y) * RELIEF_NEON_CORE.x + exp(-e / RELIEF_NEON_MIDDLE.y) * RELIEF_NEON_MIDDLE.x
         + exp(-e / RELIEF_NEON_WIDE.y) * RELIEF_NEON_WIDE.x)
      + lights * (exp(-e / 0.03) * 0.10 + exp(-e / 0.12) * 0.03)
      + polish * exp(-e / RELIEF_POLISH_SHORE.y) * RELIEF_POLISH_SHORE.x);
   if (g.eye_sphere.w <= 0.5) { return relief_over_backdrop(added, shade); }
   let view = vec3f(dot(n, g.right_cap.xyz), dot(n, g.up_halo.xyz), dot(n, g.toward_viewer.xyz));
   var surface = relief_decode(RELIEF_SEA_COLOR
      + RELIEF_SEA_SHEEN.x * pow(max(dot(view, normalize(vec3f(-0.1, 0.15, 1.0))), 0.0), RELIEF_SEA_SHEEN.y));
   surface *= mix(1.0, RELIEF_SEA_LIGHT.x + RELIEF_SEA_LIGHT.y * ndl, max(rim, raise) * 0.9) * shade;
   surface += raise * RELIEF_SEA_LIFT * ndl * ndl * shade + added;
   return vec4f(relief_encode(relief_finish(surface, ray, n, n, RELIEF_POLISH_REFLECTION.x, shade)), 1.0);
}

// The raised land seen at `q`.
fn relief_land_color(q: vec3f, ray: vec3f, mask: u32, height: f32) -> vec3f {
   let rim = g.look.x;
   let raise = g.look.y;
   let neon = g.look.z;
   let lights = g.cap_lights.w;
   let light = g.light_encoded.xyz;
   let pixel = g.ray_x_pixel.w;
   let count = u32(g.ray_count.w);
   let n = normalize(q);
   let v = -ray;
   var best = vec2f(relief_cap(n));
   var region = -1i;
   for (var i = 0u; i < count; i++) {
      if ((mask & (1u << i)) == 0u) { continue; }
      let d = relief_region(i, n);
      if (d.x > best.x) { best = d; region = i32(i); }
   }
   let ndv = max(dot(n, v), 0.0);
   let ndl = max(dot(n, light), 0.0);
   let volume = max(raise, 0.85 * rim);
   var normal = n;
   var surface: vec3f;
   // Lay lines out by their on-screen width, which shrinks toward the limb.
   let a1 = normalize(cross(select(vec3f(1.0, 0.0, 0.0), vec3f(0.0, 1.0, 0.0), abs(n.y) < 0.9), n));
   let b1 = cross(n, a1);
   let own = select(1u << u32(max(region, 0)), 256u, region < 0);
   let reach = 0.004;
   let slope = (a1 * (relief_land(own, normalize(n + a1 * reach)).y - relief_land(own, normalize(n - a1 * reach)).y)
      + b1 * (relief_land(own, normalize(n + b1 * reach)).y - relief_land(own, normalize(n - b1 * reach)).y)) / (2.0 * reach);
   let foreshorten = dot(normalize(slope + 1.0e-5), normalize(v - n * dot(v, n) + 1.0e-5));
   let px = pixel * g.ray_y_line.w / sqrt(max(1.0 - foreshorten * foreshorten * (1.0 - ndv * ndv), 0.03));

   var vivid = g.cap_lights.rgb * 1.15 + 0.02;
   var fill = g.cap_lights.rgb;
   var seam_color = fill;
   var seam = 9.0;
   var grid = vec2f(0.0);
   if (region >= 0)
   {
      let r = g.regions[region];
      vivid = r.vivid.rgb;
      seam_color = r.seam.rgb;
      let uv = relief_plane(n, r.center_half.xyz, r.east_seed.xyz, r.north_angle.xyz) / r.center_half.w * 0.5 + 0.5;
      seam = relief_field(uv, u32(region), 1u).x;
      // Blend the four entry_test area colors, skipping texels off the land.
      let texel = uv * g.toward_viewer.w - 0.5;
      let weight = fract(texel);
      let corner = vec2i(floor(texel));
      let last = vec2i(i32(g.toward_viewer.w) - 1);
      var blended = vec4f(0.0);
      for (var i = 0; i < 4; i++)
      {
         let o = vec2i(i & 1, i >> 1u);
         let area = relief_area(clamp(corner + o, vec2i(0), last), region);
         let w = mix(1.0 - weight, weight, vec2f(o));
         if (area != 0u) { blended += g.area_colors[min(area, 127u)] * (w.x * w.y); }
      }
      fill = select(vivid, blended.rgb / max(blended.a, 0.02), blended.a > 0.02);
      let x = dot(n, r.east_seed.xyz);
      let y = dot(n, r.north_angle.xyz);
      let l = length(vec2f(x, y));
      grid = vec2f(x, y) * select(1.0, atan2(l, dot(n, r.center_half.xyz)) / max(l, 1.0e-6), l > 1.0e-6);
   }

   let din = max(best.x, 0.0);
   if (raise > 0.0)
   {
      let x = 1.0 - clamp((best.y + 0.004) / RELIEF_BEVEL_WIDTH, 0.0, 0.999);
      normal = normalize(n - slope * min(height * (1.0 - RELIEF_WALL_SHARE) / RELIEF_BEVEL_WIDTH * x / sqrt(max(1.0 - x * x, 0.02)), 2.0));
   }
   let dl = max(dot(normal, light), 0.0);
   let body = mix(1.0, RELIEF_LAND_LIGHT.x + RELIEF_LAND_LIGHT.y * ndl, volume);
   surface = fill * body * mix(1.0, RELIEF_BEVEL_LIGHT.x + RELIEF_BEVEL_LIGHT.y * dl / max(ndl, 0.25), raise);
   if (region >= 0)
   {
      if (neon > 0.0)
      {
         let inner = max(mix(din, best.y, 0.75), 0.0);
         let broad = exp(-inner / RELIEF_NEON_INNER_BROAD.y);
         let wash = exp(-inner / RELIEF_NEON_INNER.y) * RELIEF_NEON_INNER.x + broad * RELIEF_NEON_INNER_BROAD.x;
         surface = mix(surface, surface * (0.30 + 0.55 * broad) + vivid * wash, neon);
      }
      if (lights > 0.0)
      {
         let seed = g.regions[region].east_seed.w;
         let angle = g.regions[region].north_angle.w;
         let c = cos(angle);
         let s = sin(angle);
         let at = vec2f(c * grid.x + s * grid.y, c * grid.y - s * grid.x);
         let density = smoothstep(0.15, 0.95, 0.62 * relief_noise(at * 11.0 + seed * 9.0) + 0.45 * relief_noise(at * 30.0 + 4.0)) * 1.25 + 0.10;
         let warm = mix(vivid, RELIEF_STREET_WARMTH, 0.55);
         let cell = floor(at / RELIEF_STREET_BLOCK);
         let within = fract(at / RELIEF_STREET_BLOCK) - 0.5;
         let pick = relief_hash(cell + seed * 31.0);
         var dots = 0.0;
         if (pick >= 1.0 - RELIEF_STREET_FILL * density)
         {
            let jitter = (vec2f(relief_hash(cell + 1.7), relief_hash(cell + 5.1)) - 0.5) * 0.25;
            let d = length(within - jitter) * RELIEF_STREET_BLOCK / px;
            let size = mix(0.55, 1.35, pow(pick, 6.0)) * clamp(0.0032 / px * 0.35, 0.6, 2.6);
            dots = exp(-d * d / (2.0 * size * size)) * (0.35 + 1.9 * pow(relief_hash(cell + 2.2), 4.0))
               + exp(-d * d / (28.0 * size * size)) * 0.10 * density;
         }
         let avenue = RELIEF_STREET_BLOCK * RELIEF_STREET_AVENUES;
         let road = abs(fract(at / avenue) - 0.5) * avenue / px;
         let streets = exp(-road.x * road.x * 1.4) + 0.7 * exp(-road.y * road.y * 1.4);
         let night = fill * RELIEF_STREET_GROUND * body + vivid * exp(-din / 0.014) * 0.22 + warm * dots
            + mix(vivid, warm, 0.5) * streets * (RELIEF_STREET_GLOW.x + RELIEF_STREET_GLOW.y * density);
         surface = mix(surface, night, lights);
      }
      let width = seam / px;
      let across = width / RELIEF_SEAM_WIDTH;
      let lines = RELIEF_SEAM_STRENGTH * exp(-0.5 * across * across);
      let line = max(lines.x, lines.y);
      surface = mix(surface, mix(seam_color * body, surface + vivid * 0.30, neon * 0.5), saturate(line * (1.0 - 0.35 * lights)));
   }
   if (raise > 0.0)
   {
      let glint = max(dot(normal, normalize(light + v)), 0.0);
      surface += raise * (pow(glint, RELIEF_GLINT_WHITE.y) * RELIEF_GLINT_WHITE.x + vivid * pow(glint, RELIEF_GLINT_COLOR.y) * RELIEF_GLINT_COLOR.x);
      surface = mix(surface, vivid * (RELIEF_WALL_LIGHT.x + RELIEF_WALL_LIGHT.y * dl), (1.0 - smoothstep(0.0, RELIEF_WALL_BAND.x, din)) * RELIEF_WALL_BAND.y * raise);
      // The coast glows as a lit tube along the top edge.
      let tube = max(RELIEF_TUBE_WIDTH.x, px * RELIEF_TUBE_WIDTH.y);
      let t = (din - tube * 1.1) / tube;
      let lit = min(neon * RELIEF_TUBE_GAIN, 1.0) * raise;
      surface = mix(surface, vivid * RELIEF_TUBE_LIGHT.x + RELIEF_TUBE_LIGHT.y, exp(-t * t * 0.5) * lit * RELIEF_TUBE_LIGHT.z);
      surface += vivid * exp(-din / RELIEF_TUBE_SPILL.y) * lit * RELIEF_TUBE_SPILL.x;
   }
   return relief_encode(relief_finish(surface, ray, normal, n, RELIEF_POLISH_REFLECTION.y, 1.0));
}

@fragment
fn fs_globe_relief(in: GlobeReliefRaster) -> @location(0) vec4f {
   let rim = g.look.x;
   let raise = g.look.y;
   let neon = g.look.z;
   let polish = g.look.w;
   let lights = g.cap_lights.w;
   let eye = g.eye_sphere.xyz;
   let ray = normalize(g.ray_count.xyz + g.ray_x_pixel.xyz * in.ndc.x + g.ray_y_line.xyz * in.ndc.y);
   let count = u32(g.ray_count.w);
   let sphere = g.eye_sphere.w > 0.5;
   let pixel = g.ray_x_pixel.w;
   let height = RELIEF_RAISE_HEIGHT * raise;
   let b = dot(eye, ray);
   let closest = eye - ray * b;
   let m2 = dot(closest, closest);
   let m = sqrt(m2);
   let toward = normalize(vec2f(dot(closest, g.right_cap.xyz), dot(closest, g.up_halo.xyz)) + 1.0e-6);

   // Rim light around the outline, over the scene behind the globe.
   var halo = vec4f(0.0);
   if (sphere && rim > 0.0 && m > 1.0 - 2.0 * pixel)
   {
      let s = max(m - 1.0, 0.0);
      let side = mix(RELIEF_RIM_WAIST.x, 1.0, pow(abs(dot(toward, normalize(RELIEF_RIM_AXIS))), 1.5));
      let fade = 1.0 - smoothstep(g.up_halo.w * 0.45, g.up_halo.w, s);
      let strength = exp(-s * RELIEF_HALO_TIGHT.y) * RELIEF_HALO_TIGHT.x + exp(-s * RELIEF_HALO_WIDE.y) * RELIEF_HALO_WIDE.x;
      halo = relief_over_backdrop(rim * fade * side * strength * relief_rim_color(toward), 1.0);
   }
   let outer = 1.0 + height;
   let on_sphere = m2 < 1.0;
   if (m2 >= outer * outer) { return relief_output(halo); }

   // Regions the ray can reach inside the raised shell.
   let shell = sqrt(outer * outer - m2);
   let entry_t = -b - shell;
   let far = select(shell, -sqrt(max(1.0 - m2, 0.0)), on_sphere) - b;
   var q = eye + ray * far;
   let entry = (eye + ray * entry_t) / outer;
   let foot = select(closest / m, q, on_sphere);
   var travel = distance(entry, foot) * select(2.0, 1.0, on_sphere);
   travel = travel * (1.0 + travel * travel / 24.0) + 0.002;
   let shadow_reach = RELIEF_SHADOW_REACH;
   var region_land: array<vec2f, 4>;
   var mask = 0u;
   var shadow_mask = 0u;
   let cap = vec2f(relief_cap(foot));
   if (cap.x > -travel) { mask |= 256u; }
   if (cap.x > -shadow_reach) { shadow_mask |= 256u; }
   var best = cap;
   var region = -1i;
   for (var i = 0u; i < 4u; i++)
   {
      region_land[i] = vec2f(-4.0);
      if (i < count) { region_land[i] = relief_region(i, foot); }
      if (region_land[i].x > -travel) { mask |= 1u << i; }
      if (region_land[i].x > -shadow_reach) { shadow_mask |= 1u << i; }
      if (region_land[i].x > best.x) { best = region_land[i]; region = i32(i); }
   }

   // How much of the pixel the raised land covers, and where the ray meets it.
   var cover = 0.0;
   var met = q;
   if (height > 0.0 && mask != 0u) {
      // Clearance bounds how far the ray can go without touching land. The least
      // clearance of a ray that misses antialiases the land's outline.
      let least = pixel * RELIEF_MARCH_STEP;
      var nearest = pixel;
      var before = entry_t;
      var t = entry_t;
      for (var i = 0; i < i32(RELIEF_MARCH_STEPS); i++) {
         let clearance = relief_clearance(mask, eye + ray * t, height);
         if (clearance <= 0.1 * least) {
            var a = before;
            var z = t;
            for (var j = 0; j < i32(RELIEF_MARCH_REFINE); j++) {
               let middle = 0.5 * (a + z);
               if (relief_clearance(mask, eye + ray * middle, height) <= 0.0) { z = middle; }
               else { a = middle; }
            }
            met = eye + ray * z;
            cover = 1.0;
            break;
         }
         if (clearance < nearest) { nearest = clearance; met = eye + ray * t; cover = 1.0 - clearance / pixel; }
         before = t;
         if (t >= far) { break; }
         t = min(t + max(clearance, least), far);
      }
   }
   else if (height <= 0.0 && on_sphere) {
      cover = smoothstep(-0.5, 0.5, best.x / pixel);
   }

   var color = halo;
   if (on_sphere && cover < 1.0) {
      let sea = relief_sea(q, ray, best.x, cap.x, region_land, shadow_mask, height);
      let edge = select(1.0, smoothstep(0.0, 1.0, (1.0 - m) / (pixel * 0.95) + 0.5), sphere);
      color = vec4f(mix(halo.rgb, sea.rgb, edge), mix(halo.a, sea.a, edge));
   }
   if (cover > 0.0) {
      let land = relief_land_color(met, ray, mask, height);
      let alpha = mix(color.a, 1.0, cover);
      color = vec4f(mix(color.rgb * color.a, land, cover) / alpha, alpha);
   }
   if (on_sphere || cover > 0.0) { color = vec4f(relief_finish_encoded(color.rgb, in.position.xy), color.a); }
   return relief_output(color);
}
