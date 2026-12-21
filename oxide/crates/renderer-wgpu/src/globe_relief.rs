//! Lit globe with raised regions for every wgpu renderer.
//!
//! The scene, tuning and shader belong to `oxide_renderer_api::globe_relief`;
//! this module creates the textures and encodes the passes.

use oxide_renderer_api as api;
use api::globe_relief::{
   globe_relief_jumps, wgsl_source, GlobeReliefBakeUniform, GlobeReliefPass, GlobeReliefSurface, GlobeReliefUniform,
   GlobeReliefVertex, GLOBE_RELIEF_OUTLINE_SCALE,
};
use wgpu::util::DeviceExt;

/// Render pipelines [`GlobeReliefRenderer::new`] creates.
pub const GLOBE_RELIEF_PIPELINES: u32 = 7;

const FIELD_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const AREA_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Uint;
const SEED_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Uint;
// Enough for a globe split over two passes to swap surfaces without rebaking.
const MAX_BAKED_SURFACES: usize = 4;
const BAKE_UNIFORM_BYTES: u64 = core::mem::size_of::<GlobeReliefBakeUniform>() as u64;
const GLOBE_UNIFORM_BYTES: u64 = core::mem::size_of::<GlobeReliefUniform>() as u64;
// Binding numbers in the shared shader.
const BAKE: u32 = 0;
const OUTLINE: u32 = 1;
const SEEDS: u32 = 2;
const FIELD: u32 = 3;
const GLOBE: u32 = 4;
const FIELDS: u32 = 5;
const AREAS: u32 = 6;
const FIELD_SAMPLER: u32 = 7;

type SurfaceKey = (u64, u32, usize);

struct Pipelines
{
   area: wgpu::RenderPipeline,
   close: wgpu::RenderPipeline,
   seed: wgpu::RenderPipeline,
   jump: wgpu::RenderPipeline,
   resolve: wgpu::RenderPipeline,
   smooth: wgpu::RenderPipeline,
   globe: wgpu::RenderPipeline,
   sampler: wgpu::Sampler,
}

/// Immutable distance fields of one surface revision, one layer per region.
struct BakedSurface
{
   key: SurfaceKey,
   fields: wgpu::Texture,
   areas: wgpu::Texture,
   last_used_frame: u64,
}

/// Uniform storage of the nth globe pass in a frame, reused every frame.
struct PassSlot
{
   uniform: wgpu::Buffer,
   bindings: Option<(SurfaceKey, wgpu::BindGroup)>,
}

/// Work one call added to the current frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GlobeReliefWork
{
   pub render_passes: u32,
   pub upload_bytes: u64,
}

pub struct GlobeReliefRenderer
{
   pipelines: Pipelines,
   surfaces: Vec<BakedSurface>,
   slots: Vec<PassSlot>,
   /// Viewports of this frame's passes; each uses the slot at its index.
   draws: Vec<api::RectF>,
   uniform_bytes: Vec<u8>,
   frame: u64,
}

impl GlobeReliefRenderer
{
   #[must_use]
   pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self
   {
      let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
         label: Some("oxide-globe-relief"),
         source: wgpu::ShaderSource::Wgsl(wgsl_source().into()),
      });
      let corners = [wgpu::VertexBufferLayout {
         array_stride: core::mem::size_of::<GlobeReliefVertex>() as u64,
         step_mode: wgpu::VertexStepMode::Vertex,
         attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Uint32],
      }];
      let pipeline = |vertex: &str, fragment: &str, targets: &[Option<wgpu::ColorTargetState>]| {
         device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(fragment),
            layout: None,
            vertex: wgpu::VertexState {
               module: &shader,
               entry_point: Some(vertex),
               compilation_options: wgpu::PipelineCompilationOptions::default(),
               buffers: if vertex == "vs_globe_relief_area" { &corners } else { &[] },
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
               module: &shader,
               entry_point: Some(fragment),
               compilation_options: wgpu::PipelineCompilationOptions::default(),
               targets,
            }),
            multiview: None,
            cache: None,
         })
      };
      let field = |fragment: &str, formats: &[wgpu::TextureFormat]| {
         let targets = formats.iter().map(|&format| Some(format.into())).collect::<Vec<_>>();
         pipeline(if fragment == "fs_globe_relief_area" { "vs_globe_relief_area" } else { "vs_globe_relief_field" }, fragment, &targets)
      };
      Self {
         pipelines: Pipelines {
            area: field("fs_globe_relief_area", &[AREA_FORMAT]),
            close: field("fs_globe_relief_close", &[AREA_FORMAT]),
            seed: field("fs_globe_relief_seed", &[SEED_FORMAT]),
            jump: field("fs_globe_relief_jump", &[SEED_FORMAT]),
            resolve: field("fs_globe_relief_resolve", &[FIELD_FORMAT, AREA_FORMAT]),
            smooth: field("fs_globe_relief_smooth", &[FIELD_FORMAT]),
            globe: pipeline("vs_globe_relief", "fs_globe_relief", &[Some(wgpu::ColorTargetState {
               format: target_format,
               blend: Some(wgpu::BlendState::ALPHA_BLENDING),
               write_mask: wgpu::ColorWrites::ALL,
            })]),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
               label: Some("oxide-globe-relief"),
               mag_filter: wgpu::FilterMode::Linear,
               min_filter: wgpu::FilterMode::Linear,
               ..wgpu::SamplerDescriptor::default()
            }),
         },
         surfaces: Vec::new(),
         slots: Vec::new(),
         draws: Vec::new(),
         uniform_bytes: Vec::with_capacity(GLOBE_UNIFORM_BYTES as usize),
         frame: 0,
      }
   }

   pub fn begin_frame(&mut self)
   {
      self.draws.clear();
      self.frame = self.frame.wrapping_add(1);
   }

   /// Whether the current frame draws no globe.
   #[must_use]
   pub fn is_empty(&self) -> bool { self.draws.is_empty() }

   /// Releases every baked surface; the next globe pass bakes again.
   pub fn purge(&mut self)
   {
      self.surfaces.clear();
      for slot in &mut self.slots { slot.bindings = None; }
   }

   /// GPU bytes of the baked surfaces.
   #[must_use]
   pub fn texture_bytes(&self) -> u64
   {
      self.surfaces.iter().map(|baked| {
         let size = baked.fields.size();
         u64::from(size.width) * u64::from(size.height) * u64::from(size.depth_or_array_layers) * 9
      }).sum()
   }

   /// Queues one globe for the current frame. The first pass with a new surface
   /// revision also submits the work that bakes its distance fields.
   pub fn encode(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, pass: &GlobeReliefPass<'_>, scale: f32, compositing: api::SdrCompositing) -> Result<GlobeReliefWork, api::RenderError>
   {
      pass.validate()?;
      let uniform = pass.uniform(scale, compositing)?;
      let mut work = GlobeReliefWork { render_passes: 0, upload_bytes: GLOBE_UNIFORM_BYTES };
      let surface = self.baked_surface(device, queue, &pass.surface, &mut work);
      let index = self.draws.len();
      if index == self.slots.len()
      {
         self.slots.push(PassSlot {
            uniform: device.create_buffer(&wgpu::BufferDescriptor {
               label: Some("oxide-globe-relief"),
               size: GLOBE_UNIFORM_BYTES,
               usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
               mapped_at_creation: false,
            }),
            bindings: None,
         });
      }
      let slot = &mut self.slots[index];
      self.uniform_bytes.clear();
      self.uniform_bytes.extend(uniform.floats().flat_map(f32::to_ne_bytes));
      queue.write_buffer(&slot.uniform, 0, &self.uniform_bytes);
      let baked = &self.surfaces[surface];
      if slot.bindings.as_ref().is_none_or(|(key, _)| *key != baked.key)
      {
         let layers = wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..wgpu::TextureViewDescriptor::default()
         };
         slot.bindings = Some((baked.key, device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("oxide-globe-relief"),
            layout: &self.pipelines.globe.get_bind_group_layout(0),
            entries: &[
               wgpu::BindGroupEntry { binding: GLOBE, resource: slot.uniform.as_entire_binding() },
               wgpu::BindGroupEntry { binding: FIELDS, resource: wgpu::BindingResource::TextureView(&baked.fields.create_view(&layers)) },
               wgpu::BindGroupEntry { binding: AREAS, resource: wgpu::BindingResource::TextureView(&baked.areas.create_view(&layers)) },
               wgpu::BindGroupEntry { binding: FIELD_SAMPLER, resource: wgpu::BindingResource::Sampler(&self.pipelines.sampler) },
            ],
         })));
      }
      self.draws.push(pass.viewport);
      Ok(work)
   }

   /// Draws the frame's globes in one render pass. `place` sets the viewport and
   /// scissor for a rectangle in logical pixels. Returns the number of draws.
   pub fn render(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, load: wgpu::LoadOp<wgpu::Color>, timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>, place: impl Fn(&mut wgpu::RenderPass<'_>, api::RectF)) -> u32
   {
      let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
         label: Some("oxide-globe-relief"),
         color_attachments: &[Some(attachment(target, load))],
         timestamp_writes,
         ..wgpu::RenderPassDescriptor::default()
      });
      pass.set_pipeline(&self.pipelines.globe);
      for (viewport, slot) in self.draws.iter().zip(&self.slots)
      {
         let Some((_, bindings)) = &slot.bindings else { continue };
         place(&mut pass, *viewport);
         pass.set_bind_group(0, bindings, &[]);
         pass.draw(0..3, 0..1);
      }
      self.draws.len() as u32
   }

   fn baked_surface(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, surface: &GlobeReliefSurface<'_>, work: &mut GlobeReliefWork) -> usize
   {
      let key = (surface.revision, surface.field_size, surface.regions.len());
      if let Some(index) = self.surfaces.iter().position(|baked| baked.key == key)
      {
         self.surfaces[index].last_used_frame = self.frame;
         return index;
      }
      if self.surfaces.len() >= MAX_BAKED_SURFACES
      {
         let oldest = self.surfaces.iter().enumerate()
            .min_by_key(|(_, baked)| baked.last_used_frame).map_or(0, |(index, _)| index);
         // Queued passes keep their textures through their bind groups.
         self.surfaces.swap_remove(oldest);
      }
      let baked = self.bake(device, queue, surface, key, work);
      self.surfaces.push(baked);
      self.surfaces.len() - 1
   }

   fn bake(&self, device: &wgpu::Device, queue: &wgpu::Queue, surface: &GlobeReliefSurface<'_>, key: SurfaceKey, work: &mut GlobeReliefWork) -> BakedSurface
   {
      let size = surface.field_size;
      let layers = surface.regions.len() as u32;
      let texture = |format, side, layers| device.create_texture(&wgpu::TextureDescriptor {
         label: Some("oxide-globe-relief"),
         size: wgpu::Extent3d { width: side, height: side, depth_or_array_layers: layers },
         mip_level_count: 1,
         sample_count: 1,
         dimension: wgpu::TextureDimension::D2,
         format,
         usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
         view_formats: &[],
      });
      let pair = |format, side| [0, 1].map(|_| texture(format, side, 1).create_view(&wgpu::TextureViewDescriptor::default()));
      let [outline, closed] = pair(AREA_FORMAT, size * GLOBE_RELIEF_OUTLINE_SCALE);
      let seeds = pair(SEED_FORMAT, size);
      let [field, half_smoothed] = pair(FIELD_FORMAT, size);
      let baked = BakedSurface {
         key,
         fields: texture(FIELD_FORMAT, size, layers),
         areas: texture(AREA_FORMAT, size, layers),
         last_used_frame: self.frame,
      };
      let corners = surface.vertices.iter().flat_map(|vertex| {
         let [x, y, z] = vertex.position.map(f32::to_bits);
         [x, y, z, vertex.area]
      }).collect::<Vec<u32>>();
      let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
         label: Some("oxide-globe-relief"),
         contents: bytemuck::cast_slice(&corners),
         usage: wgpu::BufferUsages::VERTEX,
      });

      // Each step reads its own aligned slice of one uniform buffer.
      let stride = BAKE_UNIFORM_BYTES.next_multiple_of(u64::from(device.limits().min_uniform_buffer_offset_alignment));
      let jumps = globe_relief_jumps(size).collect::<Vec<_>>();
      let steps_per_region = jumps.len() + 3;
      let mut uniforms = vec![0_u8; stride as usize * steps_per_region * surface.regions.len()];
      let mut slices = uniforms.chunks_exact_mut(stride as usize);
      for region in surface.regions
      {
         let base = GlobeReliefBakeUniform::new(region, size);
         let steps = [base].into_iter().chain(jumps.iter().map(|&jump| base.with_jump(jump)))
            .chain([base.with_blur(1.0, 0.0), base.with_blur(0.0, 1.0)]);
         for (step, slice) in steps.zip(&mut slices)
         {
            for (value, out) in step.floats().zip(slice.chunks_exact_mut(4)) { out.copy_from_slice(&value.to_ne_bytes()); }
         }
      }
      let uniforms = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
         label: Some("oxide-globe-relief"),
         contents: &uniforms,
         usage: wgpu::BufferUsages::UNIFORM,
      });

      let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("oxide-globe-relief-bake") });
      let mut step = |pipeline: &wgpu::RenderPipeline, targets: &[&wgpu::TextureView], inputs: &[(u32, &wgpu::TextureView)], uniform: usize, corners: core::ops::Range<u32>| {
         let entries = [wgpu::BindGroupEntry {
            binding: BAKE,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
               buffer: &uniforms,
               offset: stride * uniform as u64,
               size: core::num::NonZeroU64::new(BAKE_UNIFORM_BYTES),
            }),
         }].into_iter().chain(inputs.iter().map(|&(binding, view)| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
         })).collect::<Vec<_>>();
         let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("oxide-globe-relief-bake"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
         });
         let targets = targets.iter().map(|view| Some(attachment(view, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)))).collect::<Vec<_>>();
         let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("oxide-globe-relief-bake"),
            color_attachments: &targets,
            ..wgpu::RenderPassDescriptor::default()
         });
         pass.set_pipeline(pipeline);
         pass.set_bind_group(0, &bindings, &[]);
         pass.set_vertex_buffer(0, vertices.slice(..));
         pass.draw(corners, 0..1);
         work.render_passes += 1;
      };
      let pipelines = &self.pipelines;
      for (layer, region) in surface.regions.iter().enumerate()
      {
         let view = |texture: &wgpu::Texture| texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2),
            base_array_layer: layer as u32,
            array_layer_count: Some(1),
            ..wgpu::TextureViewDescriptor::default()
         });
         let first = layer * steps_per_region;
         step(&pipelines.area, &[&outline], &[], first, region.first_vertex..region.first_vertex + region.vertex_count);
         step(&pipelines.close, &[&closed], &[(OUTLINE, &outline)], first, 0..3);
         step(&pipelines.seed, &[&seeds[0]], &[(OUTLINE, &closed)], first, 0..3);
         let mut current = 0;
         for jump in 0..jumps.len()
         {
            step(&pipelines.jump, &[&seeds[1 - current]], &[(SEEDS, &seeds[current])], first + 1 + jump, 0..3);
            current = 1 - current;
         }
         step(&pipelines.resolve, &[&field, &view(&baked.areas)], &[(OUTLINE, &closed), (SEEDS, &seeds[current])], first, 0..3);
         step(&pipelines.smooth, &[&half_smoothed], &[(FIELD, &field)], first + steps_per_region - 2, 0..3);
         step(&pipelines.smooth, &[&view(&baked.fields)], &[(FIELD, &half_smoothed)], first + steps_per_region - 1, 0..3);
      }
      queue.submit([encoder.finish()]);
      work.upload_bytes += uniforms.size() + vertices.size();
      baked
   }
}

fn attachment(view: &wgpu::TextureView, load: wgpu::LoadOp<wgpu::Color>) -> wgpu::RenderPassColorAttachment<'_>
{
   wgpu::RenderPassColorAttachment {
      view,
      depth_slice: None,
      resolve_target: None,
      ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
   }
}
