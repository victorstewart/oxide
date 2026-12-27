use std::ops::Range;

use super::*;

pub(super) fn cursor_places(text: &str, glyphs: &[TextGlyph], width: f32) -> Vec<(usize, f32)>
{
   if text.len() == glyphs.len() && text.is_ascii()
      && glyphs.iter().enumerate().all(|(byte, glyph)| glyph.byte == byte && !glyph.rtl)
   {
      let mut cursors = Vec::with_capacity(text.len() + 1);
      cursors.extend(glyphs.iter().map(|glyph| (glyph.byte, glyph.x)));
      cursors.push((text.len(), width));
      return cursors;
   }

   let boundaries = crate::text_boundary::cluster_boundaries(text);
   let mut cursors = Vec::with_capacity(boundaries.len());
   let spans = cluster_spans(&boundaries, glyphs, |byte| *byte);
   for (&byte, span) in boundaries.iter().zip(spans)
   {
      cursors.push((byte, span.start));
   }
   cursors.push((text.len(), width));
   cursors
}

// Logical order, with each span directed from its leading to its trailing
// edge. At a bidi boundary these need not meet the next character's edge.
fn cluster_spans<T>(boundaries: &[T], glyphs: &[TextGlyph], byte: impl Fn(&T) -> usize) -> Vec<Range<f32>>
{
   let count = boundaries.len().saturating_sub(1);
   let mut spans = vec![f32::NAN..f32::NAN; count];
   for glyph in glyphs
   {
      let index = boundaries.partition_point(|stop| byte(stop) <= glyph.byte).saturating_sub(1);
      let Some(span) = spans.get_mut(index) else { continue };
      let left = glyph.x.min(glyph.x + glyph.advance);
      let right = glyph.x.max(glyph.x + glyph.advance);
      if span.start.is_nan() || span.start == span.end
      {
         *span = if glyph.rtl { right..left } else { left..right };
      }
      else if glyph.advance != 0.0
      {
         if span.start > span.end
         {
            *span = span.start.max(right)..span.end.min(left);
         }
         else
         {
            *span = span.start.min(left)..span.end.max(right);
         }
      }
   }

   // A ligature has a glyph at the first logical cluster only. Its advance
   // belongs equally to that cluster and all unrepresented ones after it.
   let mut first = 0;
   while first < count
   {
      if spans[first].start.is_nan()
      {
         spans[first] = 0.0..0.0;
         first += 1;
         continue;
      }
      let mut end = first + 1;
      while end < count && spans[end].start.is_nan()
      {
         end += 1;
      }
      let span = spans[first].clone();
      let step = (span.end - span.start) / (end - first) as f32;
      for index in first + 1..end
      {
         let x = span.start + step * (index - first) as f32;
         spans[index - 1].end = x;
         spans[index] = x..span.end;
      }
      first = end;
   }
   spans
}

impl TextLine
{
   /// Logical prefix widths for fitting copy. Across bidi boundaries the
   /// cursor moves backward, so count the widths of the selected glyphs.
   pub fn prefix_stops(&self) -> std::borrow::Cow<'_, [(usize, f32)]>
   {
      if !self.glyphs.iter().any(|glyph| glyph.rtl)
      {
         return std::borrow::Cow::Borrowed(&self.cursors);
      }
      let spans = cluster_spans(&self.cursors, &self.glyphs, |stop| stop.0);
      let mut stops = self.cursors.clone();
      let mut width = 0.0;
      for (stop, span) in stops.iter_mut().zip(spans)
      {
         stop.1 = width;
         width += (span.end - span.start).abs();
      }
      std::borrow::Cow::Owned(stops)
   }

   /// A byte inside a grapheme snaps to its logical start.
   pub fn cursor_x(&self, byte: usize) -> f32
   {
      let after = self.cursors.partition_point(|&(stop, _)| stop <= byte);
      self.cursors.get(after.saturating_sub(1)).map_or(0.0, |&(_, x)| x)
   }

   /// Search visual distances because logical stops can run backwards.
   pub fn nearest_byte(&self, x: f32) -> usize
   {
      let Some(&(byte, stop)) = self.cursors.iter()
         .min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs())) else { return 0 };
      // The final stop records the full width. For an RTL ending the last
      // character also has a trailing edge to its left, including in a ligature.
      if let Some(last) = self.glyphs.iter().max_by_key(|glyph| glyph.byte)
      {
         if last.rtl && (last.x - x).abs() < (stop - x).abs()
         {
            return self.cursors.last().map_or(0, |stop| stop.0);
         }
      }
      byte
   }

   /// Horizontal bounds in visual order, including every touched grapheme.
   pub fn boxes(&self, range: Range<usize>) -> Vec<Range<f32>>
   {
      if range.is_empty()
      {
         return Vec::new();
      }
      let spans = cluster_spans(&self.cursors, &self.glyphs, |stop| stop.0);
      let mut boxes = Vec::new();
      for (stops, span) in self.cursors.windows(2).zip(spans)
      {
         if stops[0].0 < range.end && range.start < stops[1].0 && span.start != span.end
         {
            boxes.push(span.start.min(span.end)..span.start.max(span.end));
         }
      }
      boxes.sort_unstable_by(|a, b| a.start.total_cmp(&b.start));
      boxes.dedup_by(|next, previous|
      {
         if next.start > previous.end + 0.001
         {
            return false;
         }
         previous.end = previous.end.max(next.end);
         true
      });
      boxes
   }
}

#[cfg(test)]
mod tests
{
   use super::*;

   fn line(text: &str, placements: &[(usize, f32, bool)]) -> TextLine
   {
      let mut width = 0.0;
      let mut glyphs = Vec::new();
      for &(byte, advance, rtl) in placements
      {
         glyphs.push(TextGlyph { font: GlyphFont::Primary, glyph: 1, x: width, y: 0.0, advance, byte, rtl });
         width += advance;
      }
      let cursors = cursor_places(text, &glyphs, width);
      TextLine { glyphs, width, cursors }
   }

   #[test]
   fn ascii_stops_copy_exact_draw_positions()
   {
      let plain = line("abc", &[(0, 5.0 / 3.0, false), (1, 2.0, false), (2, 2.0, false)]);
      assert_eq!(plain.cursor_x(2), plain.glyphs[2].x);
      assert_eq!(plain.cursor_x(3), plain.width);
      let empty = line("", &[]);
      assert_eq!(empty.nearest_byte(100.0), 0);
      assert!(empty.boxes(0..1).is_empty());
   }

   #[test]
   fn typing_keeps_whole_graphemes()
   {
      for text in ["e\u{301}", "👨‍👩‍👧", "🇩🇪", "👍🏽", "1️⃣"]
      {
         let mark = text.chars().next().unwrap().len_utf8();
         let line = line(text, &[(0, 10.0, false), (mark, 0.0, false)]);
         assert_eq!(line.cursor_x(text.len() - 1), 0.0);
         assert_eq!(line.cursor_x(text.len()), line.width);
         assert_eq!(line.nearest_byte(4.0), 0);
         assert_eq!(line.nearest_byte(6.0), text.len());
         assert_eq!(line.boxes(1..2), [0.0..10.0]);
         assert!(line.boxes(1..1).is_empty());
      }
   }

   #[test]
   fn ligature_shares_advance_in_reading_direction()
   {
      let latin = line("ffi", &[(0, 12.0, false)]);
      assert_eq!(latin.cursor_x(1), 4.0);
      assert_eq!(latin.nearest_byte(8.1), 2);
      assert_eq!(latin.boxes(1..2), [4.0..8.0]);

      let arabic = line("لا", &[(0, 12.0, true)]);
      assert_eq!(arabic.cursor_x(2), 6.0);
      assert_eq!(arabic.cursor_x(4), arabic.width);
      assert_eq!(arabic.nearest_byte(0.5), 4);
      assert_eq!(arabic.nearest_byte(11.5), 0);
      assert_eq!(arabic.boxes(0..2), [6.0..12.0]);
      assert_eq!(arabic.boxes(2..4), [0.0..6.0]);
   }

   #[test]
   fn mixed_selection_can_leave_a_gap()
   {
      let line = line("aאבz", &[(0, 5.0, false), (3, 5.0, true), (1, 5.0, true), (5, 5.0, false)]);
      assert_eq!(line.cursor_x(3), 10.0);
      assert_eq!(&*line.prefix_stops(), &[(0, 0.0), (1, 5.0), (3, 10.0), (5, 15.0), (6, 20.0)]);
      assert_eq!(line.nearest_byte(9.8), 3);
      assert_eq!(line.boxes(0..3), [0.0..5.0, 10.0..15.0]);
      assert_eq!(line.boxes(0..6), [0.0..20.0]);
   }
}
