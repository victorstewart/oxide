//! Oxide side of the Apple benchmark battery.
//!
//! The shared Swift driver owns every scene description and per-frame mutation.
//! This runtime only turns those items into Oxide elements and Metal frames, so
//! the Oxide and UIKit/AppKit apps perform identical application work.

use std::ffi::{c_char, c_void, CStr, OsStr};
use std::io::Cursor;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::sync::{Arc, Mutex};

use oxide_renderer_api as gfx;
use oxide_renderer_api::Renderer;
use oxide_renderer_metal as metal;
use oxide_text as text;
use oxide_ui_core as ui;
use ui::elements::{Button, ButtonState, ButtonStyle, ImageFit, ImageView, ImageZoomState, Label, ProgressBar, Slider, SliderState, TextCtx, Toggle, ToggleState};

mod host;

const IMAGE_BYTES: [&[u8]; 4] = [
   include_bytes!("../../fixtures/image-0.png"), include_bytes!("../../fixtures/image-1.png"),
   include_bytes!("../../fixtures/image-2.png"), include_bytes!("../../fixtures/image-3.png"),
];

const TEXT_COLOR: [f32; 4] = [0.12, 0.16, 0.2, 1.0];
const PANEL_COLOR: [f32; 4] = [0.94, 0.95, 0.97, 1.0];
const ACCENT_COLOR: [f32; 4] = [0.0, 0.48, 1.0, 1.0];
const TRACK_COLOR: [f32; 4] = [0.89, 0.89, 0.91, 1.0];
const SWITCH_ON_COLOR: [f32; 4] = [0.2, 0.78, 0.35, 1.0];
const CONTROL_FONT: f32 = 13.0;

/// One scene element. The layout is shared with `BenchItem` in Swift.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Item
{
   pub x: f32,
   pub y: f32,
   pub w: f32,
   pub h: f32,
   pub r: f32,
   pub g: f32,
   pub b: f32,
   pub a: f32,
   pub radius: f32,
   pub value: f32,
   pub scale: f32,
   pub tx: f32,
   pub ty: f32,
   pub opacity: f32,
   pub font: f32,
   pub image: u32,
   pub flags: u32,
}

impl Item
{
   fn rect(&self) -> gfx::RectF {gfx::RectF::new(self.x, self.y, self.w, self.h)}
   fn color(&self) -> gfx::Color {gfx::Color::from_srgba(self.r, self.g, self.b, self.a)}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {Rects, Text, Controls, Images, Animation, Scroll, Churn}

impl Kind
{
   fn from_raw(raw: u32) -> Option<Self>
   {
      Some(match raw
      {
         0 => Self::Rects, 1 => Self::Text, 2 => Self::Controls, 3 => Self::Images,
         4 => Self::Animation, 5 => Self::Scroll, 6 => Self::Churn,
         _ => return None,
      })
   }

   fn uses_text(self) -> bool {!matches!(self, Self::Rects | Self::Images)}
}

struct Image
{
   handle: gfx::ImageHandle,
   width: u32,
   height: u32,
}

struct Scene
{
   kind: Kind,
   items: Vec<Item>,
   labels: Vec<Label>,
   buttons: Vec<ButtonState>,
   toggles: Vec<ToggleState>,
   sliders: Vec<SliderState>,
   collection: ui::collection::CollectionView,
   columns: usize,
   column_width: f32,
   row_height: f32,
   scroll: f32,
   /// Retained card chunks and their property slots, built on the first frame;
   /// later frames rewrite the slot values in place.
   animation: Option<gfx::RenderSnapshot>,
   properties: Vec<gfx::RenderPropertySlot>,
   revision: u64,
   last_time: Option<f64>,
}

struct Runtime
{
   width: f32,
   height: f32,
   scale: f32,
   renderer: metal::MetalRenderer,
   builder: ui::DrawListBuilder,
   coalesced: Vec<gfx::DrawCmd>,
   text: TextCtx,
   font: usize,
   images: Vec<Image>,
   button: Button,
   toggle: Toggle,
   slider: Slider,
   scene: Option<Scene>,
}

static RUNTIME: Mutex<Option<Runtime>> = Mutex::new(None);

/// Renderer and images built before the surface exists, so device, shader
/// and pipeline creation overlap the host's own launch work.
enum Prewarm
{
   Idle,
   Ready(metal::MetalRenderer, Vec<Image>),
   Taken,
}

static PREWARM: Mutex<Prewarm> = Mutex::new(Prewarm::Idle);

struct Uploader<'a>
{
   renderer: &'a mut metal::MetalRenderer,
}

impl ui::elements::ImageUploader for Uploader<'_>
{
   fn create_a8(&mut self, w: u32, h: u32, data: &[u8], row_bytes: usize) -> gfx::ImageHandle {self.renderer.image_create_a8(w, h, data, row_bytes)}
   fn update_a8(&mut self, handle: gfx::ImageHandle, x: u32, y: u32, w: u32, h: u32, data: &[u8], row_bytes: usize) {self.renderer.image_update_a8(handle, x, y, w, h, data, row_bytes)}
   fn append_a8(&mut self, handle: gfx::ImageHandle, x: u32, y: u32, w: u32, h: u32, data: &[u8], row_bytes: usize) {self.renderer.image_append_a8(handle, x, y, w, h, data, row_bytes)}
   fn release_a8(&mut self, handle: gfx::ImageHandle) {self.renderer.image_release(handle)}
}

fn with_runtime<T>(fallback: T, body: impl FnOnce(&mut Runtime) -> T) -> T
{
   let mut slot = RUNTIME.lock().unwrap_or_else(|poison| poison.into_inner());
   match slot.as_mut()
   {
      Some(runtime) => body(runtime),
      None => fallback,
   }
}

fn srgb(value: [f32; 4]) -> gfx::Color {gfx::Color::from_srgba(value[0], value[1], value[2], value[3])}

fn clip(rect: gfx::RectF) -> gfx::RectI
{
   gfx::RectI::new(rect.x.round() as i32, rect.y.round() as i32, rect.w.round() as i32, rect.h.round() as i32)
}

fn extent(points: f32, scale: f32) -> u32 {(points * scale).round().max(1.0) as u32}

/// Encodes `label` clipped to `rect`; Oxide labels leave overflow to the parent,
/// and UIKit/AppKit labels clip to their bounds.
fn clipped<U: ui::elements::ImageUploader>(label: &Label, rect: gfx::RectF, scale: f32, text: &mut TextCtx, uploader: &mut U, builder: &mut ui::DrawListBuilder)
{
   builder.clip_push(clip(rect));
   label.encode(rect, scale, text, uploader, builder);
   builder.clip_pop();
}

fn label(font: usize, font_px: f32) -> Label
{
   Label {text: String::new(), color: srgb(TEXT_COLOR), align: ui::elements::Align::Left, wrap: false, font_id: font, font_px}
}

/// Returns the byte size of `Item`; the Swift host checks it against its own layout.
#[no_mangle]
pub extern "C" fn oxb_item_size() -> usize {std::mem::size_of::<Item>()}

/// Maps the font file read-only for the life of the process, as Core Text maps
/// a bundled font: its pages stay clean and shared instead of copied into the
/// binary or the heap.
fn map_font(path: &CStr) -> Option<&'static [u8]>
{
   let file = std::fs::File::open(OsStr::from_bytes(path.to_bytes())).ok()?;
   let length = usize::try_from(file.metadata().ok()?.len()).ok().filter(|length| *length > 0)?;
   let address = unsafe {libc::mmap(std::ptr::null_mut(), length, libc::PROT_READ, libc::MAP_PRIVATE, file.as_raw_fd(), 0)};
   if address == libc::MAP_FAILED {return None;}
   Some(unsafe {std::slice::from_raw_parts(address as *const u8, length)})
}

/// Creates the renderer and uploads the bundled images.
fn build_renderer() -> Result<(metal::MetalRenderer, Vec<Image>), i32>
{
   let mut renderer = metal::MetalRenderer::new_with_config_and_sdr_compositing(metal::MetalRendererConfig::visible_host(), metal::SdrCompositing::SrgbSourceOver).map_err(|_| -2)?;
   let mut images = Vec::with_capacity(IMAGE_BYTES.len());
   for bytes in IMAGE_BYTES
   {
      let (pixels, width, height) = decode_png(bytes).ok_or(-4)?;
      let handle = renderer.image_create_rgba8_immutable(width, height, &pixels, width as usize * 4, true);
      if handle.0 == 0 {return Err(-4);}
      images.push(Image {handle, width, height});
   }
   Ok((renderer, images))
}

/// Builds the renderer ahead of `oxb_init`, typically on a background thread
/// at process start. `oxb_init` waits for a prewarm in progress and builds the
/// renderer itself when none ran. Returns 0, or 1 when `oxb_init` came first.
#[no_mangle]
pub extern "C" fn oxb_prewarm() -> i32
{
   let mut state = PREWARM.lock().unwrap_or_else(|poison| poison.into_inner());
   if !matches!(*state, Prewarm::Idle) {return 1;}
   match build_renderer()
   {
      Ok((renderer, images)) => *state = Prewarm::Ready(renderer, images),
      Err(status) => {*state = Prewarm::Taken; return status;}
   }
   0
}

/// Creates the runtime for a `width` x `height` point surface at `scale`,
/// shaping text with the font file at `font_path`.
#[no_mangle]
pub unsafe extern "C" fn oxb_init(width: f32, height: f32, scale: f32, font_path: *const c_char) -> i32
{
   if !(width > 0.0 && height > 0.0 && scale > 0.0) || font_path.is_null() {return -1;}
   let Some(font_bytes) = map_font(unsafe {CStr::from_ptr(font_path)}) else {return -5;};
   let mut slot = RUNTIME.lock().unwrap_or_else(|poison| poison.into_inner());
   if slot.is_some() {return 0;}
   let prewarmed = std::mem::replace(&mut *PREWARM.lock().unwrap_or_else(|poison| poison.into_inner()), Prewarm::Taken);
   let (mut renderer, images) = match prewarmed
   {
      Prewarm::Ready(renderer, images) => (renderer, images),
      Prewarm::Idle | Prewarm::Taken => match build_renderer() {Ok(built) => built, Err(status) => return status},
   };
   if renderer.resize(extent(width, scale), extent(height, scale), scale).is_err() {return -3;}
   let mut text = TextCtx::default();
   let font = text.fonts.add_font(text::Font::from_static_bytes(font_bytes));
   let button = Button {text: "Send".into(), style: ButtonStyle {text_px: CONTROL_FONT, color: srgb(ACCENT_COLOR), color_pressed: srgb(ACCENT_COLOR), press_animation_ms: 0, ..Default::default()}};
   let mut toggle = Toggle::default();
   toggle.style.track_on = srgb(SWITCH_ON_COLOR);
   toggle.style.corner = 15.5;
   let mut slider = Slider::default();
   slider.style.fill = srgb(ACCENT_COLOR);
   slider.style.track = srgb(TRACK_COLOR);
   *slot = Some(Runtime {width, height, scale, renderer, builder: ui::DrawListBuilder::new(), coalesced: Vec::new(), text, font, images, button, toggle, slider, scene: None});
   0
}

/// Mounts a scene. `columns` and `row_height` describe the scroll grid; other
/// kinds ignore them. Labels start empty until `oxb_set_text` fills them.
#[no_mangle]
pub unsafe extern "C" fn oxb_begin(kind: u32, items: *const Item, count: usize, columns: u32, column_width: f32, row_height: f32) -> i32
{
   let Some(kind) = Kind::from_raw(kind) else {return -1;};
   if items.is_null() && count != 0 {return -1;}
   let items = if count == 0 {Vec::new()} else {unsafe {std::slice::from_raw_parts(items, count)}.to_vec()};
   with_runtime(-2, |runtime|
   {
      let labels = if kind.uses_text() {items.iter().map(|item| label(runtime.font, item.font)).collect()} else {Vec::new()};
      let controls = if kind == Kind::Controls {items.len()} else {0};
      let mut toggles: Vec<ToggleState> = (0..controls).map(|_| ToggleState::default()).collect();
      let mut sliders: Vec<SliderState> = (0..controls).map(|_| SliderState::default()).collect();
      for (index, item) in items.iter().take(controls).enumerate()
      {
         toggles[index].set_on(item.flags & 1 != 0);
         for _ in 0..40 {toggles[index].step(50);}
         sliders[index].set(item.value, None);
      }
      let columns = columns.max(1) as usize;
      end_scene(runtime);
      runtime.scene = Some(Scene {
         kind, labels, toggles, sliders,
         buttons: (0..controls).map(|_| ButtonState::default()).collect(),
         collection: ui::collection::CollectionView::new(ui::collection::CollectionMode::VerticalGrid {col_width: column_width, spacing: 0.0}),
         columns, column_width, row_height, scroll: 0.0, animation: None,
         properties: Vec::with_capacity(items.len() * 2), revision: 0, last_time: None, items,
      });
      0
   })
}

/// Replaces the label text of item `index`.
#[no_mangle]
pub unsafe extern "C" fn oxb_set_text(index: usize, utf8: *const u8, len: usize) -> i32
{
   if utf8.is_null() && len != 0 {return -1;}
   let bytes = if len == 0 {&[][..]} else {unsafe {std::slice::from_raw_parts(utf8, len)}};
   let Ok(value) = std::str::from_utf8(bytes) else {return -1;};
   with_runtime(-2, |runtime|
   {
      let Some(scene) = runtime.scene.as_mut() else {return -3;};
      let Some(label) = scene.labels.get_mut(index) else {return -4;};
      label.text.clear();
      label.text.push_str(value);
      scene.animation = None;
      0
   })
}

/// Copies the dirty items from the driver's full item array. Churn scenes drop
/// and recreate the element state of every dirty item.
#[no_mangle]
pub unsafe extern "C" fn oxb_update(items: *const Item, count: usize, dirty: *const u32, dirty_count: usize) -> i32
{
   if items.is_null() || (dirty.is_null() && dirty_count != 0) {return -1;}
   let items = unsafe {std::slice::from_raw_parts(items, count)};
   let dirty = if dirty_count == 0 {&[][..]} else {unsafe {std::slice::from_raw_parts(dirty, dirty_count)}};
   with_runtime(-2, |runtime|
   {
      let font = runtime.font;
      let Some(scene) = runtime.scene.as_mut() else {return -3;};
      if items.len() != scene.items.len() {return -4;}
      for &index in dirty
      {
         let index = index as usize;
         let Some(item) = items.get(index) else {return -5;};
         scene.items[index] = *item;
         match scene.kind
         {
            Kind::Churn => scene.labels[index] = label(font, item.font),
            Kind::Controls =>
            {
               scene.toggles[index].set_on(item.flags & 1 != 0);
               scene.sliders[index].set(item.value, None);
            }
            _ => {}
         }
      }
      0
   })
}

/// Sets the vertical offset of the scroll grid.
#[no_mangle]
pub extern "C" fn oxb_scroll(offset: f32)
{
   with_runtime((), |runtime| if let Some(scene) = runtime.scene.as_mut() {scene.scroll = offset.max(0.0);});
}

/// Draws the scene at `time` seconds. A null drawable renders offscreen for capture.
#[no_mangle]
pub unsafe extern "C" fn oxb_draw(drawable: *mut c_void, time: f64) -> i32
{
   if !time.is_finite() {return -1;}
   with_runtime(-2, |runtime| draw(runtime, drawable, time))
}

/// Draws the scene offscreen and writes the frame to `path` as an sRGB PNG.
#[no_mangle]
pub unsafe extern "C" fn oxb_capture(path: *const c_char, time: f64) -> i32
{
   if path.is_null() {return -1;}
   let Ok(path) = unsafe {CStr::from_ptr(path)}.to_str() else {return -1;};
   with_runtime(-2, |runtime|
   {
      let result = draw(runtime, std::ptr::null_mut(), time);
      if result != 0 {return result;}
      let Some((width, height, pixels)) = runtime.renderer.readback_bgra8() else {return -10;};
      match write_png(std::path::Path::new(path), width, height, pixels)
      {
         Ok(()) => 0,
         Err(_) => -11,
      }
   })
}

/// Unmounts the scene and releases its element state.
#[no_mangle]
pub extern "C" fn oxb_end()
{
   with_runtime((), end_scene);
}

/// Drops the scene. Retained card chunks reuse ids in every animation scene, so
/// their prepared geometry is purged with the scene, as native views are.
fn end_scene(runtime: &mut Runtime)
{
   if runtime.scene.take().is_some_and(|scene| scene.animation.is_some()) {runtime.renderer.purge_prepared_chunks();}
}

/// Returns the most recent completed command-buffer GPU time and its frame id.
#[no_mangle]
pub unsafe extern "C" fn oxb_gpu_ms(frame: *mut u64) -> f64
{
   with_runtime(f64::NAN, |runtime|
   {
      let stats = runtime.renderer.last_stats();
      if !frame.is_null() {unsafe {*frame = stats.gpu_frame_id;}}
      stats.gpu_ms
   })
}

fn draw(runtime: &mut Runtime, drawable: *mut c_void, time: f64) -> i32
{
   let Some(kind) = runtime.scene.as_ref().map(|scene| scene.kind) else {return -3;};
   if kind == Kind::Animation
   {
      if runtime.scene.as_ref().is_some_and(|scene| scene.animation.is_none()) && prepare_animation(runtime).is_err() {return -6;}
      return submit_animation(runtime, drawable);
   }
   encode(runtime, time);
   ui::coalesce_adjacent_draws_reuse(runtime.builder.drawlist_mut(), &mut runtime.coalesced);
   if unsafe {runtime.renderer.prepare_present_drawable(drawable)}.is_err() {return -4;}
   let token = runtime.renderer.begin_frame(&gfx::FrameTarget, None);
   runtime.renderer.encode_pass(runtime.builder.drawlist());
   if runtime.renderer.submit(token).is_err() {return -5;}
   0
}

fn encode(runtime: &mut Runtime, time: f64)
{
   let Runtime {width, height, scale, renderer, builder, text, images, button, toggle, slider, scene, ..} = runtime;
   let scene = scene.as_mut().unwrap();
   let scale = *scale;
   let dt_ms = scene.last_time.map_or(0, |last| ((time - last).max(0.0) * 1_000.0).round() as u32);
   scene.last_time = Some(time);
   builder.clear();
   builder.rrect(gfx::RectF::new(0.0, 0.0, *width, *height), [0.0; 4], srgb([1.0; 4]));
   if scene.kind.uses_text() {text.begin_frame_at_scale(scale);}
   let mut uploader = Uploader {renderer};
   match scene.kind
   {
      Kind::Rects =>
      {
         for item in &scene.items {builder.rrect(item.rect(), [item.radius; 4], item.color());}
      }
      Kind::Text =>
      {
         for (item, label) in scene.items.iter().zip(&scene.labels) {clipped(label, item.rect(), scale, text, &mut uploader, builder);}
      }
      Kind::Controls =>
      {
         for (index, item) in scene.items.iter().enumerate()
         {
            let [label_rect, button_rect, toggle_rect, slider_rect, progress_rect] = control_rects(item);
            clipped(&scene.labels[index], label_rect, scale, text, &mut uploader, builder);
            button.encode(button_rect, scale, text, &mut uploader, &scene.buttons[index], builder);
            scene.toggles[index].step(dt_ms);
            toggle.encode(toggle_rect, &scene.toggles[index], builder);
            slider.encode(slider_rect, &scene.sliders[index], builder);
            ProgressBar {value: Some(item.value), track: srgb(TRACK_COLOR), fill: srgb(ACCENT_COLOR), corner: 2.0}.encode(progress_rect, time as f32, builder);
         }
      }
      Kind::Images =>
      {
         for item in &scene.items
         {
            let image = &images[item.image as usize % images.len()];
            let rect = item.rect();
            builder.clip_push(clip(rect));
            let zoom = ImageZoomState {scale: item.scale, offset: [item.tx, item.ty]};
            ImageView {image: image.handle, natural_w: image.width, natural_h: image.height, fit: ImageFit::Cover, alpha: 1.0}.encode(rect, Some(&zoom), builder);
            builder.clip_pop();
         }
      }
      Kind::Churn =>
      {
         for (item, label) in scene.items.iter().zip(&scene.labels)
         {
            builder.rrect(item.rect(), [item.radius; 4], item.color());
            clipped(label, inset(item.rect(), 6.0), scale, text, &mut uploader, builder);
         }
      }
      Kind::Scroll =>
      {
         let viewport = gfx::RectF::new(0.0, 0.0, scene.column_width * scene.columns as f32, *height);
         scene.collection.set_count(scene.items.len());
         scene.collection.set_scroll(scene.scroll);
         let mut measure = RowMeasure {height: scene.row_height};
         let mut cells = RowRenderer {scale, items: &scene.items, labels: &scene.labels, images, text, uploader: &mut uploader};
         scene.collection.layout_and_render(viewport, &mut measure, &mut cells, builder);
      }
      Kind::Animation => unreachable!("animation draws retained chunks"),
   }
   if scene.kind.uses_text() {text.finish_frame(&mut uploader, builder);}
}

fn inset(rect: gfx::RectF, amount: f32) -> gfx::RectF
{
   gfx::RectF::new(rect.x + amount, rect.y + amount, (rect.w - amount * 2.0).max(0.0), (rect.h - amount * 2.0).max(0.0))
}

/// Label, button, switch, slider and progress rectangles of one control cell.
/// `ControlLayout` in Swift uses the same constants.
fn control_rects(item: &Item) -> [gfx::RectF; 5]
{
   let (x, y, w, h) = (item.x, item.y, item.w, item.h);
   [
      gfx::RectF::new(x + 8.0, y + 6.0, w - 16.0, 18.0),
      gfx::RectF::new(x + 8.0, y + 30.0, 72.0, 31.0),
      gfx::RectF::new(x + w - 59.0, y + 30.0, 51.0, 31.0),
      gfx::RectF::new(x + 8.0, y + 66.0, w - 16.0, 24.0),
      gfx::RectF::new(x + 8.0, y + h - 10.0, w - 16.0, 4.0),
   ]
}

struct RowMeasure {height: f32}

impl ui::collection::Measure for RowMeasure
{
   fn measure(&mut self, _: usize, _: f32) -> f32 {self.height}
   fn fixed_extent(&self, _: f32) -> Option<f32> {Some(self.height)}
}

struct RowRenderer<'a, 'b>
{
   scale: f32,
   items: &'a [Item],
   labels: &'a [Label],
   images: &'a [Image],
   text: &'a mut TextCtx,
   uploader: &'a mut Uploader<'b>,
}

impl ui::collection::CellRenderer for RowRenderer<'_, '_>
{
   fn render(&mut self, _: u32, index: usize, rect: gfx::RectF, _: bool, _: bool, builder: &mut ui::DrawListBuilder)
   {
      let item = &self.items[index];
      if index % 2 == 1 {builder.rrect(rect, [0.0; 4], srgb(PANEL_COLOR));}
      let side = rect.h - 16.0;
      let image_rect = gfx::RectF::new(rect.x + 8.0, rect.y + 8.0, side, side);
      let image = &self.images[item.image as usize % self.images.len()];
      builder.clip_push(clip(image_rect));
      ImageView {image: image.handle, natural_w: image.width, natural_h: image.height, fit: ImageFit::Cover, alpha: 1.0}.encode(image_rect, None, builder);
      builder.clip_pop();
      let label_rect = gfx::RectF::new(rect.x + rect.h, rect.y + (rect.h - 18.0) * 0.5, rect.w - rect.h - 8.0, 18.0);
      clipped(&self.labels[index], label_rect, self.scale, self.text, self.uploader, builder);
   }
}

/// Builds one retained chunk per card. Frames then supply only transform and
/// opacity property slots, the Oxide counterpart of layer property animation.
fn prepare_animation(runtime: &mut Runtime) -> Result<(), ()>
{
   let Runtime {width, height, scale, renderer, builder, text, images, scene, ..} = runtime;
   let scene = scene.as_mut().ok_or(())?;
   let mut instances = Vec::with_capacity(scene.items.len() + 1);
   builder.clear();
   builder.rrect(gfx::RectF::new(0.0, 0.0, *width, *height), [0.0; 4], srgb([1.0; 4]));
   let background = gfx::RenderChunk::new(gfx::RenderChunkId(1), gfx::RenderChunkRevisions::default(), builder.drawlist().clone(), gfx::ChunkIndexMode::Local, &[]).map_err(|_| ())?;
   instances.push(gfx::RenderChunkInstance::new(background, [0.0; 2]));
   for (index, item) in scene.items.iter().enumerate()
   {
      builder.clear();
      text.begin_frame_at_scale(*scale);
      let card = gfx::RectF::new(0.0, 0.0, item.w, item.h);
      builder.rrect(card, [item.radius; 4], item.color());
      let side = item.h - 12.0;
      let image_rect = gfx::RectF::new(6.0, 6.0, side, side);
      let image = &images[item.image as usize % images.len()];
      builder.clip_push(clip(image_rect));
      ImageView {image: image.handle, natural_w: image.width, natural_h: image.height, fit: ImageFit::Cover, alpha: 1.0}.encode(image_rect, None, builder);
      builder.clip_pop();
      let mut uploader = Uploader {renderer};
      clipped(&scene.labels[index], gfx::RectF::new(side + 12.0, (item.h - item.font * 1.4) * 0.5, (item.w - side - 18.0).max(0.0), item.font * 1.4), *scale, text, &mut uploader, builder);
      text.finish_frame(&mut uploader, builder);
      let dependency = gfx::RenderResourceDependency {image: image.handle, generation: renderer.image_generation(image.handle).ok_or(())?};
      let chunk = gfx::RenderChunk::new(gfx::RenderChunkId(index as u64 + 2), gfx::RenderChunkRevisions::default(), builder.drawlist().clone(), gfx::ChunkIndexMode::Local, &[dependency]).map_err(|_| ())?;
      let mut instance = gfx::RenderChunkInstance::new(chunk, [0.0; 2]);
      instance.property_slots = Arc::from([gfx::RenderPropertySlotId(index as u32 * 2 + 1), gfx::RenderPropertySlotId(index as u32 * 2 + 2)]);
      instances.push(instance);
   }
   builder.clear();
   animation_properties(scene);
   let snapshot = gfx::RenderSnapshot::from_sequences(vec![gfx::RenderChunkSequence::new(instances)], scene.properties.clone(), gfx::Damage {rects: Vec::new()}).map_err(|_| ())?;
   scene.animation = Some(snapshot);
   Ok(())
}

/// Writes every card's transform and opacity slot for the current items under
/// a new revision.
fn animation_properties(scene: &mut Scene)
{
   scene.revision += 1;
   scene.properties.clear();
   for (index, item) in scene.items.iter().enumerate()
   {
      let s = item.scale;
      let x = item.x + item.tx + item.w * (1.0 - s) * 0.5;
      let y = item.y + item.ty + item.h * (1.0 - s) * 0.5;
      scene.properties.push(gfx::RenderPropertySlot {id: gfx::RenderPropertySlotId(index as u32 * 2 + 1), revision: scene.revision, value: gfx::RenderPropertyValue::Transform([s, 0.0, 0.0, s, x, y])});
      scene.properties.push(gfx::RenderPropertySlot {id: gfx::RenderPropertySlotId(index as u32 * 2 + 2), revision: scene.revision, value: gfx::RenderPropertyValue::Opacity(item.opacity)});
   }
}

/// Encodes the retained cards with this frame's slot values. The snapshot is
/// updated in place, so a steady animation frame allocates nothing here.
fn submit_animation(runtime: &mut Runtime, drawable: *mut c_void) -> i32
{
   let scene = runtime.scene.as_mut().unwrap();
   animation_properties(scene);
   let Some(snapshot) = scene.animation.as_mut() else {return -8;};
   if snapshot.replace_properties(&scene.properties).is_err() {return -8;}
   if unsafe {runtime.renderer.prepare_present_drawable(drawable)}.is_err() {return -4;}
   let token = runtime.renderer.begin_frame(&gfx::FrameTarget, None);
   if runtime.renderer.encode_snapshot(snapshot).is_err() {return -9;}
   if runtime.renderer.submit(token).is_err() {return -5;}
   0
}

fn decode_png(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)>
{
   let mut reader = png::Decoder::new(Cursor::new(bytes)).read_info().ok()?;
   let mut data = vec![0; reader.output_buffer_size()];
   let info = reader.next_frame(&mut data).ok()?;
   if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {return None;}
   data.truncate(info.buffer_size());
   Some((data, info.width, info.height))
}

fn write_png(path: &std::path::Path, width: u32, height: u32, mut pixels: Vec<u8>) -> Result<(), String>
{
   for pixel in pixels.chunks_exact_mut(4) {pixel.swap(0, 2);}
   let file = std::fs::File::create(path).map_err(|error| error.to_string())?;
   let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
   encoder.set_color(png::ColorType::Rgba);
   encoder.set_depth(png::BitDepth::Eight);
   let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
   writer.write_image_data(&pixels).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests
{
   use super::*;

   #[test]
   fn item_layout_matches_the_swift_contract()
   {
      assert_eq!(std::mem::size_of::<Item>(), 68);
      assert_eq!(std::mem::align_of::<Item>(), 4);
   }

   #[test]
   fn kinds_round_trip_and_reject_unknown_values()
   {
      for raw in 0..7 {assert!(Kind::from_raw(raw).is_some());}
      assert!(Kind::from_raw(7).is_none());
   }

   #[test]
   fn bundled_images_decode_as_rgba8()
   {
      for bytes in IMAGE_BYTES {assert!(decode_png(bytes).is_some());}
   }

   #[cfg(target_os = "macos")]
   #[test]
   fn every_kind_renders_a_nonblank_offscreen_frame()
   {
      let font = std::ffi::CString::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../crates/text/tests/fixtures/NotoSans-VF.ttf")).unwrap();
      assert_eq!(unsafe {oxb_init(390.0, 844.0, 2.0, font.as_ptr())}, 0);
      let directory = std::env::temp_dir().join(format!("oxide-bench-runtime-{}", std::process::id()));
      std::fs::create_dir_all(&directory).unwrap();
      for kind in 0..7u32
      {
         let mut items = Vec::new();
         for index in 0..24
         {
            let (x, y) = ((index % 2) as f32 * 195.0, (index / 2) as f32 * 70.0);
            items.push(Item {x, y, w: 190.0, h: 64.0, r: 0.2, g: 0.4, b: 0.8, a: 0.8, radius: 8.0, value: 0.5, scale: 1.1, tx: 3.0, ty: 2.0,
               opacity: 0.9, font: 13.0, image: index as u32, flags: index as u32 & 1});
         }
         assert_eq!(unsafe {oxb_begin(kind, items.as_ptr(), items.len(), 2, 195.0, 80.0)}, 0, "kind {kind}");
         if Kind::from_raw(kind).unwrap().uses_text()
         {
            for index in 0..items.len()
            {
               let value = format!("Row {index:02} alpha beta");
               assert_eq!(unsafe {oxb_set_text(index, value.as_ptr(), value.len())}, 0);
            }
         }
         let dirty = [1u32, 3, 5];
         assert_eq!(unsafe {oxb_update(items.as_ptr(), items.len(), dirty.as_ptr(), dirty.len())}, 0);
         oxb_scroll(120.0);
         let path = directory.join(format!("kind-{kind}.png"));
         let c_path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
         assert_eq!(unsafe {oxb_capture(c_path.as_ptr(), 0.5)}, 0, "kind {kind}");
         let (pixels, width, height) = decode_png(&std::fs::read(&path).unwrap()).unwrap();
         assert_eq!((width, height), (780, 1688));
         let non_white = pixels.chunks_exact(4).filter(|pixel| pixel[0] < 250 || pixel[1] < 250 || pixel[2] < 250).count();
         assert!(non_white > 1_000, "kind {kind} rendered {non_white} non-white pixels");
         oxb_end();
      }
      // A narrower animation scene must not reuse the wider scene's chunks.
      let path = directory.join("remount.png");
      let c_path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
      for width in [380.0, 90.0]
      {
         let card = Item {x: 0.0, y: 0.0, w: width, h: 64.0, r: 0.2, g: 0.4, b: 0.8, a: 1.0, radius: 8.0, value: 0.0, scale: 1.0, tx: 0.0, ty: 0.0,
            opacity: 1.0, font: 13.0, image: 0, flags: 0};
         assert_eq!(unsafe {oxb_begin(4, &card, 1, 1, 0.0, 0.0)}, 0);
         assert_eq!(unsafe {oxb_capture(c_path.as_ptr(), 0.0)}, 0);
         oxb_end();
      }
      let (pixels, width, _) = decode_png(&std::fs::read(&path).unwrap()).unwrap();
      let stale = (8..120).flat_map(|y| (200..760).map(move |x| (y * width + x) as usize * 4)).filter(|&offset| pixels[offset] < 250).count();
      assert_eq!(stale, 0, "narrow card scene drew the wide card's retained chunk");
      let _ = std::fs::remove_dir_all(&directory);
   }
}
