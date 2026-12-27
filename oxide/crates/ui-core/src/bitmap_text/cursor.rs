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
