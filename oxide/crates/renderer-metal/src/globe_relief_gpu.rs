use super::*;
use api::globe_relief::{
   globe_relief_cell_stride, globe_relief_field_stride, globe_relief_jumps, GlobeReliefBakeUniform, GlobeReliefPass,
   GlobeReliefRegion, GlobeReliefSurface, GlobeReliefUniform, GlobeReliefVertex, GLOBE_RELIEF_OUTLINE_SCALE,
   GLOBE_RELIEF_WORKGROUP,
};

const FIELD_FORMAT: MTLPixelFormat = MTLPixelFormat::RGBA16Float;
const AREA_FORMAT: MTLPixelFormat = MTLPixelFormat::R8Uint;
// Enough for a globe split over two passes to swap surfaces without rebaking.
const MAX_BAKED_SURFACES: usize = 4;
// Binding numbers in the shared shader; the build keeps them as Metal indices.
const BAKE: u64 = 0;
const CELLS_IN: u64 = 1;
const CELLS_OUT: u64 = 2;
const SEEDS_IN: u64 = 3;
const SEEDS_OUT: u64 = 4;
const FIELD_IN: u64 = 5;
const FIELD_OUT: u64 = 6;
const GLOBE: u64 = 7;
const FIELDS: u64 = 8;
const AREAS: u64 = 9;
const FIELD_SAMPLER: u64 = 10;
// The outline's vertex shader binds only the bake input beside its vertices.
const VERTICES: u64 = 1;

const _: () = {
   assert!(core::mem::size_of::<GlobeReliefVertex>() == 16);
   assert!(core::mem::size_of::<GlobeReliefBakeUniform>() == 64);
   // `setFragmentBytes` copies at most 4 KiB.
   assert!(core::mem::size_of::<GlobeReliefUniform>() <= 4096);
};

pub(super) struct Pipelines
{
   area: RenderPipelineState,
   close: ComputePipelineState,
   seed: ComputePipelineState,
   jump: ComputePipelineState,
   resolve: ComputePipelineState,
   smooth: ComputePipelineState,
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

/// Working storage of a bake, reused for each region.
struct BakeStorage
{
   outline_texture: Texture,
   outline: Buffer,
   closed: Buffer,
   seeds: [Buffer; 2],
   area: Buffer,
   field: Buffer,
   half_smoothed: Buffer,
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
   let area = RenderPipelineDescriptor::new();
   let v = pipeline_function(lib, "globe_relief.vertex", "vs_globe_relief_area")?;
   let f = pipeline_function(lib, "globe_relief.fragment", "fs_globe_relief_area")?;
   area.set_vertex_function(Some(&v));
   area.set_fragment_function(Some(&f));
   area.set_vertex_descriptor(Some(corners));
   area.color_attachments().object_at(0).unwrap().set_pixel_format(AREA_FORMAT);
   let step = |name: &str| {
      let function = pipeline_function(lib, "globe_relief.compute", name)?;
      device.new_compute_pipeline_state_with_function(&function)
         .map_err(|error| pipeline_error(name, error))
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
      area: pipeline_state(device, "pso.globe_relief.area", &area)?,
      close: step("cs_globe_relief_close")?,
      seed: step("cs_globe_relief_seed")?,
      jump: step("cs_globe_relief_jump")?,
      resolve: step("cs_globe_relief_resolve")?,
      smooth: step("cs_globe_relief_smooth")?,
      globe: pipeline_state(device, "pso.globe_relief.create", &desc)?,
      sampler: device.new_sampler(&filter),
   })
}

/// Runs one bake step over `columns` by `lines` invocations.
fn bake_step(
   enc: &ComputeCommandEncoderRef,
   pipeline: &ComputePipelineState,
   uniform: &GlobeReliefBakeUniform,
   [columns, lines]: [u32; 2],
   buffers: &[(u64, &BufferRef)],
)
{
   enc.set_compute_pipeline_state(pipeline);
   enc.set_bytes(BAKE, core::mem::size_of_val(uniform) as u64, core::ptr::from_ref(uniform).cast());
   for &(index, buffer) in buffers { enc.set_buffer(index, Some(buffer), 0); }
   let group = u64::from(GLOBE_RELIEF_WORKGROUP);
   let groups = |items: u32| u64::from(items.div_ceil(GLOBE_RELIEF_WORKGROUP));
   enc.dispatch_thread_groups(
      MTLSize { width: groups(columns), height: groups(lines), depth: 1 },
      MTLSize { width: group, height: group, depth: 1 },
   );
}

fn square(side: u32) -> MTLSize
{
   MTLSize { width: u64::from(side), height: u64::from(side), depth: 1 }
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
         fields: self.globe_relief_texture(FIELD_FORMAT, size, Some(layers), MTLTextureUsage::ShaderRead),
         areas: self.globe_relief_texture(AREA_FORMAT, size, Some(layers), MTLTextureUsage::ShaderRead),
         last_used_frame: frame,
      };
      let outline_size = size * GLOBE_RELIEF_OUTLINE_SCALE;
      let buffer = |bytes: u32| self.device.new_buffer(u64::from(bytes), MTLResourceOptions::StorageModePrivate);
      let cells = |side: u32| buffer(globe_relief_cell_stride(side) * side);
      let storage = BakeStorage {
         outline_texture: self.globe_relief_texture(AREA_FORMAT, outline_size, None, MTLTextureUsage::RenderTarget),
         outline: cells(outline_size),
         closed: cells(outline_size),
         seeds: [buffer(size * size * 8), buffer(size * size * 8)],
         area: cells(size),
         field: buffer(globe_relief_field_stride(size) * size),
         half_smoothed: buffer(globe_relief_field_stride(size) * size),
      };
      let vertices = self.device.new_buffer_with_data(
         surface.vertices.as_ptr().cast(),
         core::mem::size_of_val(surface.vertices) as u64,
         MTLResourceOptions::StorageModeShared,
      );
      for (layer, region) in surface.regions.iter().enumerate()
      {
         self.bake_globe_region(cmd, region, size, layer as u64, &vertices, &storage, &baked);
      }
      let passes = surface.regions.len() as u32;
      self.acc_render_passes = self.acc_render_passes.saturating_add(passes);
      self.acc_draws = self.acc_draws.saturating_add(passes);
      self.acc_resource_creates = self.acc_resource_creates.saturating_add(11);
      self.globe_relief_surfaces.push(baked);
      self.globe_relief_surfaces.len() - 1
   }

   fn bake_globe_region(&self, cmd: &CommandBufferRef, region: &GlobeReliefRegion, size: u32, layer: u64, vertices: &BufferRef, storage: &BakeStorage, baked: &BakedSurface)
   {
      let pipelines = &self.globe_relief_pipelines;
      let uniform = GlobeReliefBakeUniform::new(region, size);
      let outline_size = size * GLOBE_RELIEF_OUTLINE_SCALE;
      let origin = MTLOrigin { x: 0, y: 0, z: 0 };
      let rpd = RenderPassDescriptor::new();
      let ca = rpd.color_attachments().object_at(0).unwrap();
      ca.set_texture(Some(&storage.outline_texture));
      ca.set_load_action(MTLLoadAction::Clear);
      ca.set_clear_color(MTLClearColor { red: 0.0, green: 0.0, blue: 0.0, alpha: 0.0 });
      ca.set_store_action(MTLStoreAction::Store);
      let enc = cmd.new_render_command_encoder(rpd);
      enc.set_render_pipeline_state(&pipelines.area);
      enc.set_vertex_buffer(VERTICES, Some(vertices), 0);
      enc.set_vertex_bytes(BAKE, core::mem::size_of_val(&uniform) as u64, core::ptr::from_ref(&uniform).cast());
      enc.draw_primitives(MTLPrimitiveType::Triangle, u64::from(region.first_vertex), u64::from(region.vertex_count));
      enc.end_encoding();

      let stride = u64::from(globe_relief_cell_stride(outline_size));
      let blit = cmd.new_blit_command_encoder();
      blit.copy_from_texture_to_buffer(
         &storage.outline_texture, 0, 0, origin, square(outline_size),
         &storage.outline, 0, stride, stride * u64::from(outline_size), MTLBlitOption::empty(),
      );
      blit.end_encoding();

      let enc = cmd.new_compute_command_encoder();
      let texels = [size, size];
      // Steps that write cells handle four of them per invocation.
      bake_step(enc, &pipelines.close, &uniform, [outline_size.div_ceil(4), outline_size], &[(CELLS_IN, &storage.outline), (CELLS_OUT, &storage.closed)]);
      bake_step(enc, &pipelines.seed, &uniform, texels, &[(CELLS_IN, &storage.closed), (SEEDS_OUT, &storage.seeds[0])]);
      let mut current = 0;
      for jump in globe_relief_jumps(size)
      {
         bake_step(enc, &pipelines.jump, &uniform.with_jump(jump), texels, &[(SEEDS_IN, &storage.seeds[current]), (SEEDS_OUT, &storage.seeds[1 - current])]);
         current = 1 - current;
      }
      bake_step(enc, &pipelines.resolve, &uniform, [size.div_ceil(4), size], &[
         (CELLS_IN, &storage.closed), (CELLS_OUT, &storage.area), (SEEDS_IN, &storage.seeds[current]), (FIELD_OUT, &storage.field),
      ]);
      bake_step(enc, &pipelines.smooth, &uniform.with_blur(1.0, 0.0), texels, &[(FIELD_IN, &storage.field), (FIELD_OUT, &storage.half_smoothed)]);
      bake_step(enc, &pipelines.smooth, &uniform.with_blur(0.0, 1.0), texels, &[(FIELD_IN, &storage.half_smoothed), (FIELD_OUT, &storage.field)]);
      enc.end_encoding();

      let blit = cmd.new_blit_command_encoder();
      for (buffer, stride, texture) in [
         (&storage.field, globe_relief_field_stride(size), &baked.fields),
         (&storage.area, globe_relief_cell_stride(size), &baked.areas),
      ]
      {
         let stride = u64::from(stride);
         blit.copy_from_buffer_to_texture(
            buffer, 0, stride, stride * u64::from(size), square(size), texture, layer, 0, origin, MTLBlitOption::empty(),
         );
      }
      blit.end_encoding();
   }

   fn globe_relief_texture(&self, format: MTLPixelFormat, side: u32, layers: Option<u64>, usage: MTLTextureUsage) -> Texture
   {
      let desc = TextureDescriptor::new();
      desc.set_pixel_format(format);
      desc.set_texture_type(if layers.is_some() { MTLTextureType::D2Array } else { MTLTextureType::D2 });
      desc.set_width(u64::from(side));
      desc.set_height(u64::from(side));
      desc.set_array_length(layers.unwrap_or(1));
      desc.set_storage_mode(MTLStorageMode::Private);
      desc.set_usage(usage);
      self.device.new_texture(&desc)
   }
}
