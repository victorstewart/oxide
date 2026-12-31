use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlyphFont
{
   Primary,
   Extra,
   System { id: usize, color: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextGlyph
{
   pub font: GlyphFont,
   pub glyph: u16,
   pub x: f32,
   pub y: f32,
   pub advance: f32,
   pub byte: usize,
   pub rtl: bool,
}

#[derive(Debug)]
pub struct TextLine
{
   pub glyphs: Vec<TextGlyph>,
   pub width: f32,
   pub(super) cursors: Vec<(usize, f32)>,
   pub(super) bidi: Option<Box<cursor::BidiStops>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct LineStyle
{
   face: FontFace,
   tenths: u16,
   supplied: bool,
}

#[derive(Default)]
struct Generation
{
   styles: oxide_text::FastHashMap<LineStyle, oxide_text::FastHashMap<String, Arc<TextLine>>>,
   len: usize,
}

#[derive(Default)]
struct Lines
{
   current: Generation,
   previous: Generation,
}

impl Lines
{
   fn get(&self, style: LineStyle, text: &str) -> Option<Arc<TextLine>>
   {
      [&self.current, &self.previous].into_iter()
         .find_map(|generation| generation.styles.get(&style)?.get(text).cloned())
   }

   fn insert(&mut self, style: LineStyle, text: &str, line: Arc<TextLine>) -> Arc<TextLine>
   {
      if let Some(hit) = self.get(style, text)
      {
         return hit;
      }
      if self.current.len == 1024
      {
         self.previous = std::mem::take(&mut self.current);
      }
      self.current.styles.entry(style).or_default().insert(text.to_owned(), line.clone());
      self.current.len += 1;
      line
   }
}

static LINES: Lazy<Mutex<Lines>> = Lazy::new(|| Mutex::new(Lines::default()));

pub fn text_line(text: &str, style: TextStyle) -> Option<Arc<TextLine>>
{
   if style.px < SMOOTH_MIN_PX
   {
      return None;
   }
   let font = BUNDLED_FONT_FACES.font_for_face(style.face)?;
   let key = LineStyle { face: style.face, tenths: raster_px_tenths(style.px)?, supplied: supplier::SUPPLIER.get().is_some() };
   if let Some(line) = LINES.lock().ok()?.get(key, text)
   {
      return Some(line);
   }
   let line = Arc::new(layout(text, font, style.face, key.tenths as f32 / 10.0));
   Some(LINES.lock().ok()?.insert(key, text, line))
}

pub(super) fn layout(text: &str, font: &Font, face: FontFace, px: f32) -> TextLine
{
   let raster = px * SMOOTH_OVERSAMPLE;
   let height = font.horizontal_line_metrics(raster).map_or(0.0, |m| m.new_line_size.ceil());
   let mut x = 0.0_f32;
   let mut y = 0.0;
   let mut width = 0.0_f32;
   let mut glyphs = Vec::with_capacity(text.len());
   let mut missing = false;
   for (byte, ch) in letter_indices(text)
   {
      let (source, letter, advance) = if ch.is_ascii_control() || ch == '\u{200b}'
      {
         (GlyphFont::Primary, 0, 0.0)
      }
      else
      {
         let (key, source, letter) = BUNDLED_FONT_FACES.lookup(font, face, ch);
         missing |= letter == 0;
         let kind = if key == face as usize { GlyphFont::Primary } else { GlyphFont::Extra };
         (kind, letter, source.metrics_indexed(letter, raster).advance_width.ceil())
      };
      glyphs.push(TextGlyph
      {
         font: source,
         glyph: letter,
         x: x / SMOOTH_OVERSAMPLE,
         y: y / SMOOTH_OVERSAMPLE,
         advance: advance / SMOOTH_OVERSAMPLE,
         byte,
         rtl: false,
      });
      x += advance;
      if ch == '\n'
      {
         width = width.max(x);
         x = 0.0;
         y += height;
      }
   }
   if missing && face != FontFace::Custom
   {
      if let Some(line) = supplier::arrange(text, face, font, px, height)
      {
         return line;
      }
   }
   let width = width.max(x) / SMOOTH_OVERSAMPLE;
   cursor::place(text, glyphs, width)
}

#[cfg(test)]
mod tests
{
   use super::*;

   #[test]
   fn two_full_generations_keep_then_retire_a_line()
   {
      let mut lines = Lines::default();
      let key = LineStyle { face: FontFace::Bold, tenths: 123, supplied: false };
      let line = Arc::new(TextLine { glyphs: vec![], width: 0.0, cursors: vec![(0, 0.0)], bidi: None });
      for i in 0..2048
      {
         lines.insert(key, &i.to_string(), line.clone());
      }
      assert!(Arc::ptr_eq(&lines.get(key, "0").unwrap(), &line));
      lines.insert(key, "2048", line);
      assert!(lines.get(key, "1023").is_none());
      assert!(lines.get(key, "1024").is_some());
      assert!(lines.get(key, "2048").is_some());
   }
}
