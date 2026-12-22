//! Lit globe with raised regions for every wgpu renderer.
//!
//! The scene, tuning and shader belong to `oxide_renderer_api::globe_relief`;
//! this module creates the textures and encodes the passes.

use oxide_renderer_api as api;
use api::globe_relief::{
   globe_relief_cell_stride, globe_relief_field_stride, globe_relief_jumps, wgsl_source, GlobeReliefBakeUniform, GlobeReliefPass, GlobeReliefSurface, GlobeReliefUniform,
   GlobeReliefVertex, GLOBE_RELIEF_OUTLINE_SCALE, GLOBE_RELIEF_WORKGROUP,
};
use wgpu::util::DeviceExt;

/// Render and compute pipelines [`GlobeReliefRenderer::new`] creates.
pub const GLOBE_RELIEF_PIPELINES: u32 = 7;

const FIELD_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const AREA_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Uint;
// Enough for a globe split over two passes to swap surfaces without rebaking.
const MAX_BAKED_SURFACES: usize = 4;
const BAKE_UNIFORM_BYTES: u64 = core::mem::size_of::<GlobeReliefBakeUniform>() as u64;
const GLOBE_UNIFORM_BYTES: u64 = core::mem::size_of::<GlobeReliefUniform>() as u64;
// Binding numbers in the shared shader.
const BAKE: u32 = 0;
const CELLS_IN: u32 = 1;
const CELLS_OUT: u32 = 2;
const SEEDS_IN: u32 = 3;
const SEEDS_OUT: u32 = 4;
const FIELD_IN: u32 = 5;
const FIELD_OUT: u32 = 6;
const GLOBE: u32 = 7;
const FIELDS: u32 = 8;
const AREAS: u32 = 9;
const FIELD_SAMPLER: u32 = 10;

type SurfaceKey = (u64, u32, usize);

struct Pipelines
{
   area: wgpu::RenderPipeline,
   close: wgpu::ComputePipeline,
   seed: wgpu::ComputePipeline,
   jump: wgpu::ComputePipeline,
   resolve: wgpu::ComputePipeline,
   smooth: wgpu::ComputePipeline,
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
      let step = |entry: &str| device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
         label: Some(entry),
         layout: None,
         module: &shader,
         entry_point: Some(entry),
         compilation_options: wgpu::PipelineCompilationOptions::default(),
         cache: None,
      });
      Self {
         pipelines: Pipelines {
            area: pipeline("vs_globe_relief_area", "fs_globe_relief_area", &[Some(AREA_FORMAT.into())]),
            close: step("cs_globe_relief_close"),
            seed: step("cs_globe_relief_seed"),
            jump: step("cs_globe_relief_jump"),
            resolve: step("cs_globe_relief_resolve"),
            smooth: step("cs_globe_relief_smooth"),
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
      let outline_size = size * GLOBE_RELIEF_OUTLINE_SCALE;
      let (outline_stride, area_stride) = (globe_relief_cell_stride(outline_size), globe_relief_cell_stride(size));
      let field_stride = globe_relief_field_stride(size);
      let texture = |format, side, layers, usage| device.create_texture(&wgpu::TextureDescriptor {
         label: Some("oxide-globe-relief"),
         size: wgpu::Extent3d { width: side, height: side, depth_or_array_layers: layers },
         mip_level_count: 1,
         sample_count: 1,
         dimension: wgpu::TextureDimension::D2,
         format,
         usage,
         view_formats: &[],
      });
      let storage = |bytes: u32, copies| device.create_buffer(&wgpu::BufferDescriptor {
         label: Some("oxide-globe-relief-bake"),
         size: u64::from(bytes),
         usage: wgpu::BufferUsages::STORAGE | copies,
         mapped_at_creation: false,
      });
      let unread = wgpu::BufferUsages::empty();
      let outline_texture = texture(AREA_FORMAT, outline_size, 1, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
      let outline_view = outline_texture.create_view(&wgpu::TextureViewDescriptor::default());
      let outline = storage(outline_stride * outline_size, wgpu::BufferUsages::COPY_DST);
      let closed = storage(outline_stride * outline_size, unread);
      let seeds = [0, 1].map(|_| storage(size * size * 8, unread));
      let area = storage(area_stride * size, wgpu::BufferUsages::COPY_SRC);
      let field = storage(field_stride * size, wgpu::BufferUsages::COPY_SRC);
      let half_smoothed = storage(field_stride * size, unread);
      let layers = surface.regions.len() as u32;
      let layered = wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING;
      let baked = BakedSurface {
         key,
         fields: texture(FIELD_FORMAT, size, layers, layered),
         areas: texture(AREA_FORMAT, size, layers, layered),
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
      let bindings = |layout: wgpu::BindGroupLayout, uniform: usize, buffers: &[(u32, &wgpu::Buffer)]| {
         let entries = [wgpu::BindGroupEntry {
            binding: BAKE,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
               buffer: &uniforms,
               offset: stride * uniform as u64,
               size: core::num::NonZeroU64::new(BAKE_UNIFORM_BYTES),
            }),
         }].into_iter().chain(buffers.iter().map(|&(binding, buffer)| wgpu::BindGroupEntry {
            binding,
            resource: buffer.as_entire_binding(),
         })).collect::<Vec<_>>();
         device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("oxide-globe-relief-bake"),
            layout: &layout,
            entries: &entries,
         })
      };
      let pipelines = &self.pipelines;
      for (layer, region) in surface.regions.iter().enumerate()
      {
         let first = layer * steps_per_region;
         {
            let bindings = bindings(pipelines.area.get_bind_group_layout(0), first, &[]);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
               label: Some("oxide-globe-relief-bake"),
               color_attachments: &[Some(attachment(&outline_view, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)))],
               ..wgpu::RenderPassDescriptor::default()
            });
            pass.set_pipeline(&pipelines.area);
            pass.set_bind_group(0, &bindings, &[]);
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.draw(region.first_vertex..region.first_vertex + region.vertex_count, 0..1);
            work.render_passes += 1;
         }
         encoder.copy_texture_to_buffer(outline_texture.as_image_copy(), rows(&outline, outline_stride), square(outline_size));
         {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
               label: Some("oxide-globe-relief-bake"),
               timestamp_writes: None,
            });
            let mut step = |pipeline: &wgpu::ComputePipeline, uniform: usize, columns: u32, lines: u32, buffers: &[(u32, &wgpu::Buffer)]| {
               pass.set_pipeline(pipeline);
               pass.set_bind_group(0, &bindings(pipeline.get_bind_group_layout(0), uniform, buffers), &[]);
               pass.dispatch_workgroups(columns.div_ceil(GLOBE_RELIEF_WORKGROUP), lines.div_ceil(GLOBE_RELIEF_WORKGROUP), 1);
            };
            // Steps that write cells handle four of them per invocation.
            step(&pipelines.close, first, outline_size.div_ceil(4), outline_size, &[(CELLS_IN, &outline), (CELLS_OUT, &closed)]);
            step(&pipelines.seed, first, size, size, &[(CELLS_IN, &closed), (SEEDS_OUT, &seeds[0])]);
            let mut current = 0;
            for jump in 0..jumps.len()
            {
               step(&pipelines.jump, first + 1 + jump, size, size, &[(SEEDS_IN, &seeds[current]), (SEEDS_OUT, &seeds[1 - current])]);
               current = 1 - current;
            }
            step(&pipelines.resolve, first, size.div_ceil(4), size, &[
               (CELLS_IN, &closed), (CELLS_OUT, &area), (SEEDS_IN, &seeds[current]), (FIELD_OUT, &field),
            ]);
            step(&pipelines.smooth, first + steps_per_region - 2, size, size, &[(FIELD_IN, &field), (FIELD_OUT, &half_smoothed)]);
            step(&pipelines.smooth, first + steps_per_region - 1, size, size, &[(FIELD_IN, &half_smoothed), (FIELD_OUT, &field)]);
         }
         for (buffer, row, texture) in [(&field, field_stride, &baked.fields), (&area, area_stride, &baked.areas)]
         {
            encoder.copy_buffer_to_texture(rows(buffer, row), wgpu::TexelCopyTextureInfo {
               origin: wgpu::Origin3d { x: 0, y: 0, z: layer as u32 },
               ..texture.as_image_copy()
            }, square(size));
         }
      }
      queue.submit([encoder.finish()]);
      work.upload_bytes += uniforms.size() + vertices.size();
      baked
   }
}

fn rows(buffer: &wgpu::Buffer, bytes_per_row: u32) -> wgpu::TexelCopyBufferInfo<'_>
{
   wgpu::TexelCopyBufferInfo {
      buffer,
      layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes_per_row), rows_per_image: None },
   }
}

fn square(side: u32) -> wgpu::Extent3d
{
   wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 }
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
