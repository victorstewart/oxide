use super::*;
use api::globe_relief::{
   globe_relief_jumps, GlobeReliefBakeUniform, GlobeReliefPass, GlobeReliefRegion, GlobeReliefSurface,
   GlobeReliefUniform, GlobeReliefVertex, GLOBE_RELIEF_OUTLINE_SCALE,
};

const FIELD_FORMAT: MTLPixelFormat = MTLPixelFormat::RGBA16Float;
const AREA_FORMAT: MTLPixelFormat = MTLPixelFormat::R8Uint;
const SEED_FORMAT: MTLPixelFormat = MTLPixelFormat::RGBA16Uint;
// Enough for a globe split over two passes to swap surfaces without rebaking.
const MAX_BAKED_SURFACES: usize = 4;
// Binding numbers in the shared shader; the build keeps them as Metal indices.
const BAKE: u64 = 0;
const VERTICES: u64 = 1;
const OUTLINE: u64 = 1;
const SEEDS: u64 = 2;
const FIELD: u64 = 3;
const GLOBE: u64 = 4;
const FIELDS: u64 = 5;
const AREAS: u64 = 6;
const FIELD_SAMPLER: u64 = 7;

const _: () = {
   assert!(core::mem::size_of::<GlobeReliefVertex>() == 16);
   assert!(core::mem::size_of::<GlobeReliefBakeUniform>() == 64);
   // `setFragmentBytes` copies at most 4 KiB.
   assert!(core::mem::size_of::<GlobeReliefUniform>() <= 4096);
};

pub(super) struct Pipelines
{
   area: RenderPipelineState,
   close: RenderPipelineState,
   seed: RenderPipelineState,
   jump: RenderPipelineState,
   resolve: RenderPipelineState,
   smooth: RenderPipelineState,
   globe: RenderPipelineState,
   sampler: SamplerState,
}

/// Immutable distance fields of one surface revision, one layer per region.
pub(super) struct BakedSurface
{
   key: (u64, u32, usize),
   pub(super) fields: Texture,
   pub(super) areas: Texture,
   last_used_frame: u64,
}

struct BakeTargets
{
   outline: [Texture; 2],
   seeds: [Texture; 2],
   field: [Texture; 2],
}

pub(super) fn build_pipelines(device: &Device, lib: &ShaderLibrary, fmt: MTLPixelFormat) -> Result<Pipelines, MetalInitError>
{
   let corners = VertexDescriptor::new();
   for (index, (format, offset)) in [(MTLVertexFormat::Float3, 0), (MTLVertexFormat::UInt, 12)].into_iter().enumerate()
   {
      let attribute = corners.attributes().object_at(index as u64).unwrap();
      attribute.set_format(format);
      attribute.set_offset(offset);
      attribute.set_buffer_index(VERTICES);
   }
   corners.layouts().object_at(VERTICES).unwrap().set_stride(core::mem::size_of::<GlobeReliefVertex>() as u64);
   let bake = |vertex: &str, fragment: &str, formats: &[MTLPixelFormat]| {
      let v = pipeline_function(lib, "globe_relief.vertex", vertex)?;
      let f = pipeline_function(lib, "globe_relief.fragment", fragment)?;
      let desc = RenderPipelineDescriptor::new();
      desc.set_vertex_function(Some(&v));
      desc.set_fragment_function(Some(&f));
      if vertex == "vs_globe_relief_area" { desc.set_vertex_descriptor(Some(corners)); }
      for (index, &format) in formats.iter().enumerate()
      {
         desc.color_attachments().object_at(index as u64).unwrap().set_pixel_format(format);
      }
      pipeline_state(device, fragment, &desc)
   };
   let v = pipeline_function(lib, "globe_relief.vertex", "vs_globe_relief")?;
   let f = pipeline_function(lib, "globe_relief.fragment", "fs_globe_relief")?;
   let desc = RenderPipelineDescriptor::new();
   desc.set_vertex_function(Some(&v));
   desc.set_fragment_function(Some(&f));
   let ca = desc.color_attachments().object_at(0).unwrap();
   ca.set_pixel_format(fmt);
   configure_straight_alpha_source_over_blend(ca);
   let filter = SamplerDescriptor::new();
   filter.set_min_filter(MTLSamplerMinMagFilter::Linear);
   filter.set_mag_filter(MTLSamplerMinMagFilter::Linear);
   filter.set_address_mode_s(MTLSamplerAddressMode::ClampToEdge);
   filter.set_address_mode_t(MTLSamplerAddressMode::ClampToEdge);
   Ok(Pipelines {
      area: bake("vs_globe_relief_area", "fs_globe_relief_area", &[AREA_FORMAT])?,
      close: bake("vs_globe_relief_field", "fs_globe_relief_close", &[AREA_FORMAT])?,
      seed: bake("vs_globe_relief_field", "fs_globe_relief_seed", &[SEED_FORMAT])?,
      jump: bake("vs_globe_relief_field", "fs_globe_relief_jump", &[SEED_FORMAT])?,
      resolve: bake("vs_globe_relief_field", "fs_globe_relief_resolve", &[FIELD_FORMAT, AREA_FORMAT])?,
      smooth: bake("vs_globe_relief_field", "fs_globe_relief_smooth", &[FIELD_FORMAT])?,
      globe: pipeline_state(device, "pso.globe_relief.create", &desc)?,
      sampler: device.new_sampler(&filter),
   })
}

/// Runs one full-target bake step.
fn bake_step(
   cmd: &CommandBufferRef,
   pipeline: &RenderPipelineState,
   targets: &[(&TextureRef, u64)],
   inputs: &[(u64, &TextureRef)],
   uniform: &GlobeReliefBakeUniform,
)
{
   let enc = cmd.new_render_command_encoder(&bake_pass(targets));
   enc.set_render_pipeline_state(pipeline);
   for &(index, texture) in inputs { enc.set_fragment_texture(index, Some(texture)); }
   enc.set_fragment_bytes(BAKE, core::mem::size_of_val(uniform) as u64, core::ptr::from_ref(uniform).cast());
   enc.draw_primitives(MTLPrimitiveType::Triangle, 0, 3);
   enc.end_encoding();
}

fn bake_pass(targets: &[(&TextureRef, u64)]) -> RenderPassDescriptor
{
   let rpd = RenderPassDescriptor::new().to_owned();
   for (index, &(texture, slice)) in targets.iter().enumerate()
   {
      let ca = rpd.color_attachments().object_at(index as u64).unwrap();
      ca.set_texture(Some(texture));
      ca.set_slice(slice);
      ca.set_load_action(MTLLoadAction::Clear);
      ca.set_clear_color(MTLClearColor { red: 0.0, green: 0.0, blue: 0.0, alpha: 0.0 });
      ca.set_store_action(MTLStoreAction::Store);
   }
   rpd
}

impl MetalRenderer
{
   /// Draws a lit globe with raised regions over the current frame content.
   ///
   /// The first pass with a new surface revision also bakes its distance fields;
   /// later passes only shade the viewport.
   pub fn encode_globe_relief(&mut self, pass: &GlobeReliefPass<'_>) -> Result<(), api::RenderError>
   {
      if self.frame_backpressure_skipped { return Ok(()); }
      if self.sample_count != 1
      {
         return Err(api::RenderError::Unsupported("globe relief requires MetalRenderer sample_count == 1"));
      }
      pass.validate()?;
      let uniform = pass.uniform(self.target_scale.max(1.0), self.sdr_compositing)?;
      self.ensure_target();
      let slot = self.current_frame_slot();
      let cmd = self.ensure_frame_command_buffer(slot);
      let Some(target) = self.target_tex.as_ref().map(Texture::to_owned) else
      {
         return Err(api::RenderError::InvalidOperation("globe relief target texture unavailable"));
      };
      let index = self.baked_globe_surface(&cmd, &pass.surface);

      let rpd = RenderPassDescriptor::new();
      configure_frame_color_attachment(
         rpd.color_attachments().object_at(0).unwrap(),
         &target,
         self.frame_color_initialized && self.persistent_target_valid,
      );
      let enc = cmd.new_render_command_encoder(&rpd);
      set_viewport_and_scissor_dp(&enc, self, pass.viewport);
      enc.set_render_pipeline_state(&self.globe_relief_pipelines.globe);
      enc.set_fragment_bytes(GLOBE, core::mem::size_of_val(&uniform) as u64, core::ptr::from_ref(&uniform).cast());
      let baked = &self.globe_relief_surfaces[index];
      enc.set_fragment_texture(FIELDS, Some(&baked.fields));
      enc.set_fragment_texture(AREAS, Some(&baked.areas));
      enc.set_fragment_sampler_state(FIELD_SAMPLER, Some(&self.globe_relief_pipelines.sampler));
      enc.draw_primitives(MTLPrimitiveType::Triangle, 0, 3);
      enc.end_encoding();

      self.acc_render_passes = self.acc_render_passes.saturating_add(1);
      self.acc_draws = self.acc_draws.saturating_add(1);
      self.frame_color_initialized = true;
      self.persistent_target_valid = true;
      if let Some(started) = self.frame_encode_started_at
      {
         self.last_stats.encode_ms = started.elapsed().as_secs_f64() * 1000.0;
      }
      self.last_stats.draws = self.acc_draws;
      Ok(())
   }

   /// Releases every baked globe surface; the next globe pass bakes again.
   pub fn purge_globe_relief_surfaces(&mut self)
   {
      self.globe_relief_surfaces.clear();
   }

   fn baked_globe_surface(&mut self, cmd: &CommandBufferRef, surface: &GlobeReliefSurface<'_>) -> usize
   {
      let key = (surface.revision, surface.field_size, surface.regions.len());
      let frame = self.frame_id;
      if let Some(index) = self.globe_relief_surfaces.iter().position(|baked| baked.key == key)
      {
         self.globe_relief_surfaces[index].last_used_frame = frame;
         return index;
      }
      if self.globe_relief_surfaces.len() >= MAX_BAKED_SURFACES
      {
         let oldest = self.globe_relief_surfaces.iter().enumerate()
            .min_by_key(|(_, baked)| baked.last_used_frame).map_or(0, |(index, _)| index);
         // Command buffers retain the textures they reference until they finish.
         self.globe_relief_surfaces.swap_remove(oldest);
      }
      let size = surface.field_size;
      let layers = surface.regions.len() as u64;
      let baked = BakedSurface {
         key,
         fields: self.globe_relief_texture(FIELD_FORMAT, size, Some(layers)),
         areas: self.globe_relief_texture(AREA_FORMAT, size, Some(layers)),
         last_used_frame: frame,
      };
      let pair = |format, side| [self.globe_relief_texture(format, side, None), self.globe_relief_texture(format, side, None)];
      let targets = BakeTargets {
         outline: pair(AREA_FORMAT, size * GLOBE_RELIEF_OUTLINE_SCALE),
         seeds: pair(SEED_FORMAT, size),
         field: pair(FIELD_FORMAT, size),
      };
      let vertices = self.device.new_buffer_with_data(
         surface.vertices.as_ptr().cast(),
         core::mem::size_of_val(surface.vertices) as u64,
         MTLResourceOptions::StorageModeShared,
      );
      let mut passes = 0_u32;
      for (layer, region) in surface.regions.iter().enumerate()
      {
         passes += self.bake_globe_region(cmd, region, size, layer as u64, &vertices, &targets, &baked);
      }
      self.acc_render_passes = self.acc_render_passes.saturating_add(passes);
      self.acc_draws = self.acc_draws.saturating_add(passes);
      self.acc_resource_creates = self.acc_resource_creates.saturating_add(9);
      self.globe_relief_surfaces.push(baked);
      self.globe_relief_surfaces.len() - 1
   }

   fn bake_globe_region(&self, cmd: &CommandBufferRef, region: &GlobeReliefRegion, size: u32, layer: u64, vertices: &BufferRef, targets: &BakeTargets, baked: &BakedSurface) -> u32
   {
      let pipelines = &self.globe_relief_pipelines;
      let uniform = GlobeReliefBakeUniform::new(region, size);
      let [outline, closed] = &targets.outline;
      let enc = cmd.new_render_command_encoder(&bake_pass(&[(outline, 0)]));
      enc.set_render_pipeline_state(&pipelines.area);
      enc.set_vertex_buffer(VERTICES, Some(vertices), 0);
      enc.set_vertex_bytes(BAKE, core::mem::size_of_val(&uniform) as u64, core::ptr::from_ref(&uniform).cast());
      enc.draw_primitives(MTLPrimitiveType::Triangle, u64::from(region.first_vertex), u64::from(region.vertex_count));
      enc.end_encoding();

      bake_step(cmd, &pipelines.close, &[(closed, 0)], &[(OUTLINE, outline)], &uniform);
      bake_step(cmd, &pipelines.seed, &[(&targets.seeds[0], 0)], &[(OUTLINE, closed)], &uniform);
      let mut current = 0;
      let mut passes = 6;
      for jump in globe_relief_jumps(size)
      {
         bake_step(cmd, &pipelines.jump, &[(&targets.seeds[1 - current], 0)], &[(SEEDS, &targets.seeds[current])], &uniform.with_jump(jump));
         current = 1 - current;
         passes += 1;
      }
      bake_step(cmd, &pipelines.resolve, &[(&targets.field[0], 0), (&baked.areas, layer)], &[(OUTLINE, closed), (SEEDS, &targets.seeds[current])], &uniform);
      bake_step(cmd, &pipelines.smooth, &[(&targets.field[1], 0)], &[(FIELD, &targets.field[0])], &uniform.with_blur(1.0, 0.0));
      bake_step(cmd, &pipelines.smooth, &[(&baked.fields, layer)], &[(FIELD, &targets.field[1])], &uniform.with_blur(0.0, 1.0));
      passes
   }

   fn globe_relief_texture(&self, format: MTLPixelFormat, side: u32, layers: Option<u64>) -> Texture
   {
      let desc = TextureDescriptor::new();
      desc.set_pixel_format(format);
      desc.set_texture_type(if layers.is_some() { MTLTextureType::D2Array } else { MTLTextureType::D2 });
      desc.set_width(u64::from(side));
      desc.set_height(u64::from(side));
      desc.set_array_length(layers.unwrap_or(1));
      desc.set_storage_mode(MTLStorageMode::Private);
      desc.set_usage(MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead);
      self.device.new_texture(&desc)
   }
}
