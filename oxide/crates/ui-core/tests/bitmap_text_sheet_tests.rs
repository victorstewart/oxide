use oxide_renderer_api::{Color, GlyphRun, ImageHandle, Insets, RectF, RectI, RenderEncoder, RuntimeImageUploader, Vertex};
use oxide_ui_core::bitmap_text::{line_height, text_width, BitmapTextAtlas, TextAlign, TextStyle};
use std::collections::HashMap;

const SIDE: usize = 1024;

/// Textures as the renderer holds them, and the draws of the frame being recorded.
#[derive(Default)]
struct Screen
{
   textures: HashMap<u32, Vec<u8>>,
   created: u32,
   released: Vec<u32>,
   runs: Vec<(u32, Vec<Vertex>)>,
   grouped: Vec<(RectF, usize)>,
}

impl Screen
{
   /// The texels every recorded glyph shows, in drawing order.
   fn shown(&self) -> Vec<Vec<u8>>
   {
      self.runs.iter().flat_map(|(texture, vertices)| {
         let pixels = &self.textures[texture];
         vertices.chunks_exact(4).map(move |quad| {
            let texel = |uv: f32| (uv * SIDE as f32).round() as usize;
            (texel(quad[0].v) .. texel(quad[3].v))
               .flat_map(|y| pixels[y * SIDE + texel(quad[0].u) .. y * SIDE + texel(quad[3].u)].iter().copied())
               .collect()
         })
      }).collect()
   }

   fn begin(&mut self)
   {
      self.runs.clear();
      self.grouped.clear();
   }
}

impl RuntimeImageUploader for Screen
{
   fn create_a8(&mut self, width: u32, height: u32, data: &[u8], _row_bytes: usize) -> ImageHandle
   {
      assert_eq!((width as usize, height as usize), (SIDE, SIDE));
      self.created += 1;
      self.textures.insert(self.created, data.to_vec());
      ImageHandle(self.created)
   }

   fn update_a8(&mut self, handle: ImageHandle, x: u32, y: u32, width: u32, height: u32, data: &[u8], row_bytes: usize)
   {
      let texture = self.textures.get_mut(&handle.0).expect("updates go to a live texture");
      for row in 0 .. height as usize
      {
         let from = row * row_bytes;
         let to = (y as usize + row) * SIDE + x as usize;
         texture[to .. to + width as usize].copy_from_slice(&data[from .. from + width as usize]);
      }
   }

   fn release_a8(&mut self, handle: ImageHandle)
   {
      assert!(self.textures.remove(&handle.0).is_some(), "a texture is released once");
      self.released.push(handle.0);
   }
}

impl RenderEncoder for Screen
{
   fn set_viewport(&mut self, _vp: RectF) {}
   fn set_clip(&mut self, _scissor: RectI) {}
   fn draw_solid(&mut self, _verts: &[Vertex], _color: Color) {}
   fn draw_image(&mut self, _img: ImageHandle, _dst: RectF, _src: RectF) {}
   fn draw_rrect(&mut self, _rect: RectF, _radii: [f32; 4], _color: Color) {}
   fn draw_nine_slice(&mut self, _img: ImageHandle, _rect: RectF, _slice: Insets, _alpha: f32) {}
   fn draw_backdrop(&mut self, _rect: RectF, _sigma: f32, _tint: Color, _alpha: f32) {}
   fn draw_spinner(&mut self, _center: [f32; 2], _atom: f32, _alpha: f32) {}
   fn draw_glyph_run(&mut self, _run: &GlyphRun) {}

   fn draw_glyph_run_resolved(&mut self, run: &GlyphRun, vertices: &[Vertex], _indices: &[u16])
   {
      self.runs.push((run.atlas.0, vertices.to_vec()));
   }

   fn group_text_line(&mut self, bounds: RectF, draws: usize)
   {
      self.grouped.push((bounds, draws));
   }
}

const LETTERS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";

fn style(px: f32) -> TextStyle
{
   TextStyle::new(px, Color::rgba(1.0, 1.0, 1.0, 1.0))
}

fn growing_atlas(screen: &mut Screen) -> BitmapTextAtlas
{
   let mut atlas = BitmapTextAtlas::new().with_sheet_limit(4);
   assert!(!atlas.publish(screen));
   atlas
}

/// What a fresh atlas shows for the same line.
fn reference(text: &str, style: TextStyle) -> Vec<Vec<u8>>
{
   let mut screen = Screen::default();
   let mut atlas = growing_atlas(&mut screen);
   assert!(atlas.draw_text(&mut screen, text, 0.0, 0.0, style, 3.0));
   assert!(!atlas.publish(&mut screen));
   screen.shown()
}

#[test]
fn text_at_ever_new_sizes_keeps_drawing_in_bounded_memory()
{
   let mut screen = Screen::default();
   let mut atlas = growing_atlas(&mut screen);
   let label = style(16.0);
   let label_reference = reference("still here", label);
   let mut late_frames = 0;
   for frame in 0 .. 400
   {
      screen.begin();
      let passing = style(12.0 + frame as f32 * 0.05);
      let drawn = atlas.draw_text(&mut screen, LETTERS, 0.0, 40.0, passing, 3.0);
      assert!(atlas.draw_text(&mut screen, "still here", 0.0, 0.0, label, 3.0), "text in use never goes blank");
      let released = screen.released.len();
      let used = screen.runs.iter().map(|(texture, _)| *texture).collect::<Vec<_>>();
      let again = atlas.publish(&mut screen);
      assert!(screen.released[released ..].iter().all(|texture| !used.contains(texture)),
         "frame {frame} still reads the pictures it was drawn from");
      let shown = screen.shown();
      assert_eq!(shown[shown.len() - label_reference.len() ..], label_reference, "frame {frame} shows other letters");
      assert_eq!(again, !drawn, "a missing line asks for one more frame");
      late_frames += usize::from(!drawn);
      assert!(screen.textures.len() <= 5, "four sheets, and one that the last frame still used");
   }
   assert!(!screen.released.is_empty(), "the fixture must fill all sheets");
   assert_eq!(late_frames, 0, "a spare sheet is ready before the last one is full");
}

#[test]
fn a_full_sheet_uploads_letters_already_drawn_before_replacement()
{
   let mut screen = Screen::default();
   let mut atlas = BitmapTextAtlas::new().with_sheet_limit(1);
   assert!(!atlas.publish(&mut screen));
   let label = style(20.0);
   assert!(atlas.draw_text(&mut screen, "A", 0.0, 0.0, label, 3.0));
   assert!((60 .. 120).any(|px| !atlas.draw_text(&mut screen, LETTERS, 0.0, 40.0, style(px as f32), 3.0)));
   assert!(atlas.publish(&mut screen));
   assert_eq!(screen.shown()[0], reference("A", label)[0]);
}

#[test]
fn a_line_that_found_no_room_is_drawn_on_the_next_frame()
{
   let mut screen = Screen::default();
   let mut atlas = growing_atlas(&mut screen);
   // One frame that needs five sheets, of which there are four.
   let mut left_out = None;
   for step in 0 .. 60
   {
      let wide = style(60.0 + step as f32);
      if !atlas.draw_text(&mut screen, LETTERS, 0.0, 0.0, wide, 3.0)
      {
         left_out.get_or_insert(wide);
      }
   }
   let left_out = left_out.expect("the fixture must fill all sheets");
   assert!(atlas.publish(&mut screen), "the missing line asks for a frame by itself");

   for _ in 0 .. 3
   {
      screen.begin();
      if atlas.draw_text(&mut screen, LETTERS, 0.0, 0.0, left_out, 3.0)
      {
         assert!(!atlas.publish(&mut screen));
         assert_eq!(screen.shown(), reference(LETTERS, left_out));
         return;
      }
      assert!(atlas.publish(&mut screen));
   }
   panic!("the line never came back");
}

#[test]
fn a_screen_too_large_for_all_sheets_stops_asking_for_frames()
{
   let mut screen = Screen::default();
   let mut atlas = growing_atlas(&mut screen);
   let mut asked = 0;
   for _ in 0 .. 40
   {
      for step in 0 .. 60
      {
         let _ = atlas.draw_text(&mut screen, LETTERS, 0.0, 0.0, style(60.0 + step as f32), 3.0);
      }
      asked += usize::from(atlas.publish(&mut screen));
      screen.begin();
   }
   assert!((1 ..= 4).contains(&asked), "asked for {asked} frames");
}

#[test]
fn a_line_spread_over_sheets_is_one_group()
{
   let mut screen = Screen::default();
   let mut atlas = growing_atlas(&mut screen);
   let shared = style(60.0);
   assert!(atlas.draw_text(&mut screen, "ab", 0.0, 0.0, shared, 3.0));
   for px in 61 .. 90
   {
      screen.begin();
      let _ = atlas.draw_text(&mut screen, LETTERS, 0.0, 0.0, style(px as f32), 3.0);
      atlas.publish(&mut screen);
      if screen.runs.iter().all(|(texture, _)| *texture != 1)
      {
         break;
      }
   }
   screen.begin();
   assert!(atlas.draw_text(&mut screen, "abWXYZ", 10.0, 20.0, shared, 3.0));
   assert!(!atlas.publish(&mut screen));
   assert_eq!(screen.runs.len(), 2, "the fixture must spread the line over two sheets");
   let [(bounds, 2)] = screen.grouped[..] else { panic!("one group of two draws, not {:?}", screen.grouped) };
   for vertex in screen.runs.iter().flat_map(|(_, vertices)| vertices)
   {
      assert!(vertex.x >= bounds.x - 0.01 && vertex.x <= bounds.x + bounds.w + 0.01);
      assert!(vertex.y >= bounds.y - 0.01 && vertex.y <= bounds.y + bounds.h + 0.01);
   }
   assert_eq!(screen.shown().iter().map(Vec::len).sum::<usize>(), reference("abWXYZ", shared).iter().map(Vec::len).sum::<usize>());
}

#[test]
fn text_that_shrinks_draws_the_letters_of_its_resting_size()
{
   let mut screen = Screen::default();
   let mut atlas = growing_atlas(&mut screen);
   let resting = style(20.0);
   let rect = RectF::new(30.0, 40.0, 200.0, 30.0);
   assert!(atlas.draw_text_aligned(&mut screen, "Shrinking", rect, TextAlign::Center, resting, 3.0));
   let revision = atlas.atlas_revision();
   let full = screen.runs[0].1.clone();
   for step in 1 .. 100
   {
      screen.begin();
      let scale = step as f32 / 100.0;
      assert!(atlas.draw_text_aligned_scaled(&mut screen, "Shrinking", rect, TextAlign::Center, resting, scale));
      let shrunk = &screen.runs[0].1;
      let (left, right) = (shrunk[0].x, shrunk[shrunk.len() - 1].x);
      let middle = rect.x + rect.w * 0.5;
      assert!(((left + right) * 0.5 - middle).abs() < 1.5, "at {scale} the text leaves the middle");
      assert!((right - left - (full[full.len() - 1].x - full[0].x) * scale).abs() < 0.01);
      assert!(shrunk.iter().all(|vertex| vertex.y >= rect.y - 0.4 && vertex.y <= rect.y + line_height(resting) * scale));
      assert!((right - left) <= text_width("Shrinking", resting) * scale + 1.0);
   }
   assert_eq!(atlas.atlas_revision(), revision, "no size needs letters of its own");
}
