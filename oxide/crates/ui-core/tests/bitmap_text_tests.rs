use font8x8::{UnicodeFonts, BASIC_FONTS};
use fontdue::{
    layout::{CoordinateSystem, Layout, LayoutSettings, TextStyle as FontdueTextStyle},
    Font, FontSettings,
};
use oxide_renderer_api::{
    Color, GlyphRun, ImageHandle, Insets, RectF, RectI, RenderEncoder, Vertex,
};
use oxide_ui_core::bitmap_text::{
    line_height, resolve_text_with_placeholder, text_width, text_width_pixel_snapped,
    text_width_spans, BitmapTextAtlas, TextAlign, TextSpan, TextStyle,
};
use oxide_ui_core::{
    draw_text_input_options_popover, text_input_options_layout, TextInputOptionsConfig,
    TextInputOptionsPopoverStyle,
};

#[derive(Default)]
struct CollectingEncoder {
    rects: Vec<RectF>,
    glyph_runs: usize,
    rrects: usize,
    resolved_glyph_vertices: usize,
    resolved_glyph_indices: usize,
    glyph_vertices: Vec<Vertex>,
}

impl RenderEncoder for CollectingEncoder {
    fn set_viewport(&mut self, _vp: RectF) {}

    fn set_clip(&mut self, _scissor: RectI) {}

    fn draw_solid(&mut self, verts: &[Vertex], _color: Color) {
        if verts.is_empty() {
            return;
        }
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for v in verts {
            min_x = min_x.min(v.x);
            min_y = min_y.min(v.y);
            max_x = max_x.max(v.x);
            max_y = max_y.max(v.y);
        }
        self.rects.push(RectF::new(
            min_x,
            min_y,
            (max_x - min_x).max(0.0),
            (max_y - min_y).max(0.0),
        ));
    }

    fn draw_image(&mut self, _img: ImageHandle, _dst: RectF, _src: RectF) {}

    fn draw_rrect(&mut self, _rect: RectF, _radii: [f32; 4], _color: Color) {
        self.rrects += 1;
    }

    fn draw_nine_slice(&mut self, _img: ImageHandle, _rect: RectF, _slice: Insets, _alpha: f32) {}

    fn draw_backdrop(&mut self, _rect: RectF, _sigma: f32, _tint: Color, _alpha: f32) {}

    fn draw_spinner(&mut self, _center: [f32; 2], _atom: f32, _alpha: f32) {}

    fn draw_glyph_run(&mut self, _run: &GlyphRun) {
        self.glyph_runs += 1;
    }

    fn draw_glyph_run_resolved(&mut self, run: &GlyphRun, vertices: &[Vertex], indices: &[u16]) {
        self.draw_glyph_run(run);
        self.resolved_glyph_vertices += vertices.len();
        self.resolved_glyph_indices += indices.len();
        self.glyph_vertices.extend_from_slice(vertices);
    }
}

#[test]
fn bitmap_reference_uses_lsb_left_to_right_bit_order() {
    let mut encoder = CollectingEncoder::default();
    draw_bitmap_reference(
        &mut encoder,
        '\\',
        10.0,
        20.0,
        Color::rgba(1.0, 1.0, 1.0, 1.0),
    );
    assert!(!encoder.rects.is_empty(), "expected bitmap rect draws for glyph");

    let glyph = BASIC_FONTS.get('\\').expect("glyph backslash");
    let (row_index, row_bits) = glyph
        .iter()
        .copied()
        .enumerate()
        .find(|(_, bits)| {
            let lsb_left = (0..8).find(|col| ((bits >> col) & 1) == 1);
            let msb_left = (0..8).find(|col| ((bits >> (7 - col)) & 1) == 1);
            lsb_left.is_some() && lsb_left != msb_left
        })
        .expect("row with orientation-sensitive bits");
    let expected_left_col = (0..8).find(|col| ((row_bits >> col) & 1) == 1).expect("lit row");
    let row_y = 20.0 + row_index as f32;
    let mut min_x = f32::INFINITY;
    for rect in &encoder.rects {
        if (rect.y - row_y).abs() < 0.001 {
            min_x = min_x.min(rect.x);
        }
    }
    assert!(min_x.is_finite(), "expected at least one run on first row");
    assert!((min_x - (10.0 + expected_left_col as f32)).abs() < 0.001);
}

#[test]
fn small_asap_text_uses_smooth_widths() {
    let style = TextStyle::new(5.25, Color::rgba(1.0, 1.0, 1.0, 1.0));
    assert!(text_width("followers", style) < 40.0);
    assert!((line_height(style) - 6.3).abs() < 0.001);
}

#[test]
fn smooth_text_width_includes_trailing_advance() {
    let style = TextStyle::new(12.0, Color::rgba(1.0, 1.0, 1.0, 1.0));
    assert!(text_width("scope    ", style) > text_width("scope", style));
}

#[test]
fn pixel_snapped_text_width_keeps_trailing_advance() {
    let style = TextStyle::new(7.0, Color::rgba(1.0, 1.0, 1.0, 1.0));
   assert_eq!(text_width("500    ", style), text_width_pixel_snapped("500    ", style));
   assert_eq!(text_width("5\u{200b}00", style), text_width("500", style));
   assert_eq!(text_width("500\n5", style), text_width("500", style));
    assert!(text_width_pixel_snapped("500    ", style) > text_width_pixel_snapped("500", style));
}

#[test]
fn text_width_spans_matches_sum_of_segment_widths() {
    let style_a = TextStyle::new(5.0, Color::rgba(1.0, 1.0, 1.0, 1.0));
    let style_b = TextStyle::new(5.0, Color::rgba(0.8, 0.8, 0.8, 1.0)).bold();
    let spans = [TextSpan::new("first ", style_a), TextSpan::new("name", style_b)];
    let expected = text_width("first ", style_a) + text_width("name", style_b);
    assert!((text_width_spans(&spans) - expected).abs() < 0.001);
}

#[test]
fn resolve_text_with_placeholder_prefers_placeholder_when_empty() {
    let text_style = TextStyle::new(5.0, Color::rgba(1.0, 1.0, 1.0, 1.0));
    let placeholder_style = TextStyle::new(5.0, Color::rgba(0.6, 0.6, 0.6, 1.0)).italic();
    let span = resolve_text_with_placeholder("", "username", text_style, placeholder_style);
    assert_eq!(span, TextSpan::new("username", placeholder_style));
}

#[test]
fn resolve_text_with_placeholder_prefers_entered_text_when_present() {
    let text_style = TextStyle::new(5.0, Color::rgba(1.0, 1.0, 1.0, 1.0)).bold();
    let placeholder_style = TextStyle::new(5.0, Color::rgba(0.6, 0.6, 0.6, 1.0));
    let span = resolve_text_with_placeholder("victor", "username", text_style, placeholder_style);
    assert_eq!(span, TextSpan::new("victor", text_style));
}

#[test]
fn atlas_text_records_resolved_glyphs_instead_of_solid_runs() {
    let mut atlas = BitmapTextAtlas::new();
    let (pixels, width, height) = atlas.image();
    assert_eq!(pixels.len(), width as usize * height as usize);
    atlas.set_handle(ImageHandle(77));

    let mut encoder = CollectingEncoder::default();
    let style = TextStyle::new(18.0, Color::rgba(1.0, 1.0, 1.0, 1.0)).bold();
    assert!(atlas.draw_text(&mut encoder, "followers", 12.0, 24.0, style, 2.0));

    assert!(encoder.rects.is_empty(), "atlas text must not emit solid alpha runs");
    assert!(encoder.glyph_runs > 0, "expected glyph run command");
    assert!(encoder.resolved_glyph_vertices > 0, "expected resolved glyph vertices");
    assert!(encoder.resolved_glyph_indices > 0, "expected resolved glyph indices");
    assert!(atlas.dirty_rect().is_some(), "new glyphs should dirty the A8 atlas");
    atlas.clear_dirty();
    assert!(atlas.dirty_rect().is_none());
}

#[test]
fn custom_face_draws_from_the_atlas_local_font() {
    let custom_bytes = include_bytes!("../assets/Asap-Italic.ttf");
    let mut atlas = BitmapTextAtlas::new_with_custom_font_bytes(custom_bytes);
    atlas.set_handle(ImageHandle(78));
    let style = TextStyle::new(18.0, Color::rgba(1.0, 1.0, 1.0, 1.0)).custom();
    let mut encoder = CollectingEncoder::default();

    assert!(atlas.draw_text(&mut encoder, "custom", 12.0, 24.0, style, 2.0));
    assert!(encoder.resolved_glyph_vertices > 0);

    let warm_revision = atlas.atlas_revision();
    atlas.clear_dirty();
    encoder = CollectingEncoder::default();
    assert!(atlas.draw_text(&mut encoder, "custom", 12.0, 24.0, style, 2.0));
    assert_eq!(atlas.atlas_revision(), warm_revision);
    assert!(atlas.dirty_rect().is_none());

    let custom_font = Font::from_bytes(custom_bytes.as_slice(), FontSettings::default())
        .expect("custom test font");
    let mut layout = Layout::new(CoordinateSystem::PositiveYDown);
    layout.reset(&LayoutSettings {
        x: 36.0,
        y: 72.0,
        ..LayoutSettings::default()
    });
    layout.append(&[&custom_font], &FontdueTextStyle::new("custom", 54.0, 0));
    let expected_quads = layout
        .glyphs()
        .iter()
        .filter(|glyph| {
            let metrics = custom_font.metrics_indexed(glyph.key.glyph_index, glyph.key.px);
            metrics.width > 0 && metrics.height > 0
        })
        .count();
    assert_eq!(encoder.resolved_glyph_vertices, expected_quads * 4);
}

#[test]
fn custom_font_constructor_rejects_invalid_bytes() {
    assert!(BitmapTextAtlas::try_new_with_custom_font_bytes(&[0]).is_err());
}

#[test]
fn unconfigured_custom_face_fails_to_draw() {
    let mut atlas = BitmapTextAtlas::new();
    atlas.set_handle(ImageHandle(79));
    let style = TextStyle::new(18.0, Color::rgba(1.0, 1.0, 1.0, 1.0)).custom();
    let mut encoder = CollectingEncoder::default();

    assert!(!atlas.draw_text(&mut encoder, "custom", 12.0, 24.0, style, 2.0));
    assert_eq!(encoder.resolved_glyph_vertices, 0);
}

#[test]
fn atlas_glyph_run_matches_retired_fontdue_coverage_and_geometry_exactly() {
    const OVERSAMPLE: f32 = 3.0;
    let font = Font::from_bytes(
        include_bytes!("../assets/Asap-Bold.ttf").as_slice(),
        FontSettings::default(),
    )
    .expect("Asap bold font");
    let style = TextStyle::new(10.6, Color::rgba(1.0, 1.0, 1.0, 0.96)).bold();
    let mut atlas = BitmapTextAtlas::new();
    atlas.set_handle(ImageHandle(77));

    for (index, label) in ["Cut", "Copy", "Select All", "Paste"].iter().enumerate() {
        let x = 12.0 + index as f32 * 90.0;
        let y = 24.0;
        let mut encoder = CollectingEncoder::default();
        assert!(atlas.draw_text(&mut encoder, label, x, y, style, 2.0));

        let mut layout = Layout::new(CoordinateSystem::PositiveYDown);
        layout.reset(&LayoutSettings {
            x: (x * OVERSAMPLE).round(),
            y: (y * OVERSAMPLE).round(),
            ..LayoutSettings::default()
        });
        layout.append(&[&font], &FontdueTextStyle::new(label, style.px * OVERSAMPLE, 0));

      let advance = layout.glyphs().iter()
         .map(|glyph| font.metrics_indexed(glyph.key.glyph_index, glyph.key.px).advance_width.ceil())
         .sum::<f32>() / OVERSAMPLE;
      assert_eq!(text_width(label, style), advance);
        let (pixels, atlas_width, atlas_height) = atlas.image();
        let mut candidate_vertex = 0usize;
        for glyph in layout.glyphs() {
            let (metrics, reference) = font.rasterize_indexed(glyph.key.glyph_index, glyph.key.px);
            if metrics.width == 0 || metrics.height == 0 {
                continue;
            }
            let quad = &encoder.glyph_vertices[candidate_vertex..candidate_vertex + 4];
            candidate_vertex += 4;
            assert!((quad[0].x - glyph.x.round() / OVERSAMPLE).abs() < 0.0001);
            assert!((quad[0].y - glyph.y.round() / OVERSAMPLE).abs() < 0.0001);
            assert!((quad[1].x - quad[0].x - metrics.width as f32 / OVERSAMPLE).abs() < 0.0001);
            assert!((quad[2].y - quad[0].y - metrics.height as f32 / OVERSAMPLE).abs() < 0.0001);

            let atlas_x = (quad[0].u * atlas_width as f32).round() as usize;
            let atlas_y = (quad[0].v * atlas_height as f32).round() as usize;
            for row in 0..metrics.height {
                let atlas_offset = (atlas_y + row) * atlas_width as usize + atlas_x;
                let reference_offset = row * metrics.width;
                assert_eq!(
                    &pixels[atlas_offset..atlas_offset + metrics.width],
                    &reference[reference_offset..reference_offset + metrics.width],
                    "coverage mismatch for {label} glyph {} row {row}",
                    glyph.key.glyph_index,
                );
            }
        }
        assert_eq!(candidate_vertex, encoder.glyph_vertices.len());
    }
}

#[test]
fn clearing_rasters_recovers_exhausted_atlas_without_replacing_storage_or_handle()
{
   let mut atlas = BitmapTextAtlas::new();
   atlas.set_handle(ImageHandle(77));
   let pixels = atlas.image().0.as_ptr();
   let style = TextStyle::new(18.0, Color::rgba(1.0, 1.0, 1.0, 1.0)).bold();
   assert!(atlas.draw_text(&mut CollectingEncoder::default(), "first last bio", 12.0, 24.0, style, 2.0));

   let mut exhausted = false;
   for px in 40..100
   {
      let pressure = TextStyle::new(px as f32, style.color).bold();
      if !atlas.draw_text(&mut CollectingEncoder::default(), "ABCDEFGHIJKLMNOPQRSTUVWXYZ", 0.0, 0.0, pressure, 2.0)
      {
         exhausted = true;
         break;
      }
   }
   assert!(exhausted, "the fixture must exhaust the retained atlas");
   assert!(atlas.draw_text(&mut CollectingEncoder::default(), "first last bio", 12.0, 24.0, style, 2.0), "previously cached glyphs remain drawable");
   let revision = atlas.atlas_revision();
   atlas.clear_dirty();
   atlas.clear_rasters();
   assert_eq!(atlas.handle(), Some(ImageHandle(77)));
   assert_eq!(atlas.image().0.as_ptr(), pixels);
   assert!(atlas.image().0.iter().all(|pixel| *pixel == 0));
   assert!(atlas.atlas_revision() > revision);
   let dirty = atlas.dirty_rect().expect("cleared pixels require a full upload");
   assert_eq!((dirty.x, dirty.y, dirty.w, dirty.h), (0, 0, atlas.image().1, atlas.image().2));

   let mut restored = CollectingEncoder::default();
   assert!(atlas.draw_text(&mut restored, "first last bio Add link", 12.0, 24.0, style, 2.0));
   let mut fresh = BitmapTextAtlas::new();
   fresh.set_handle(ImageHandle(77));
   let mut reference = CollectingEncoder::default();
   assert!(fresh.draw_text(&mut reference, "first last bio Add link", 12.0, 24.0, style, 2.0));
   assert_eq!(atlas.image().0, fresh.image().0, "rerasterized coverage must match a fresh atlas");
   assert_eq!(restored.glyph_vertices.len(), reference.glyph_vertices.len());
   for (actual, expected) in restored.glyph_vertices.iter().zip(&reference.glyph_vertices)
   {
      assert_eq!((actual.x, actual.y, actual.u, actual.v), (expected.x, expected.y, expected.u, expected.v));
   }
}

#[test]
#[ignore = "focused cache-reset timing comparison"]
fn raster_reset_timing()
{
   use std::time::Instant;
   let mut atlas = BitmapTextAtlas::new();
   atlas.set_handle(ImageHandle(77));
   let style = TextStyle::new(18.0, Color::rgba(1.0, 1.0, 1.0, 1.0)).bold();
   let mut retained_us = Vec::new();
   let mut rebuilt_us = Vec::new();
   for _ in 0..30
   {
      let start = Instant::now();
      atlas.clear_rasters();
      assert!(atlas.draw_text(&mut CollectingEncoder::default(), "first last bio Add link", 12.0, 24.0, style, 2.0));
      retained_us.push(start.elapsed().as_micros());
      let start = Instant::now();
      let mut replacement = BitmapTextAtlas::new();
      replacement.set_handle(ImageHandle(77));
      assert!(replacement.draw_text(&mut CollectingEncoder::default(), "first last bio Add link", 12.0, 24.0, style, 2.0));
      rebuilt_us.push(start.elapsed().as_micros());
   }
   eprintln!("retained_reset_and_redraw_us={retained_us:?}");
   eprintln!("rebuilt_atlas_and_redraw_us={rebuilt_us:?}");
}

#[test]
fn text_input_options_use_one_glyph_run_per_label_and_no_alpha_run_solids() {
    let layout = text_input_options_layout(
        RectF::new(260.0, 80.0, 120.0, 44.0),
        RectF::new(0.0, 0.0, 640.0, 480.0),
        1.0,
        TextInputOptionsConfig::all(),
        10.6,
    )
    .expect("option layout");
    let style = TextInputOptionsPopoverStyle {
        background: Color::rgba(0.01, 0.01, 0.01, 0.96),
        divider: Color::rgba(1.0, 1.0, 1.0, 0.78),
        text: Color::rgba(1.0, 1.0, 1.0, 0.96),
        text_px: 10.6,
    };
    let mut atlas = BitmapTextAtlas::new();
    let mut missing = CollectingEncoder::default();
    assert!(!draw_text_input_options_popover(
        &mut missing,
        &mut atlas,
        2.0,
        layout,
        style,
    ));
    assert_eq!(missing.glyph_runs, 0);
    assert_eq!(missing.rects.len(), 0);
    assert_eq!(missing.rrects, 0);

    atlas.set_handle(ImageHandle(77));
    let mut encoder = CollectingEncoder::default();
    assert!(draw_text_input_options_popover(
        &mut encoder,
        &mut atlas,
        2.0,
        layout,
        style,
    ));
    assert_eq!(encoder.glyph_runs, 4);
    assert_eq!(encoder.rects.len(), 2, "only the two popover arrows use solid geometry");
    assert_eq!(encoder.rrects, 5, "bubble, inset, and three option dividers");
    assert!(atlas.dirty_rect().is_some());
}

#[test]
fn aligned_draw_centers_and_right_aligns_width() {
    let style = TextStyle::new(8.0, Color::rgba(1.0, 1.0, 1.0, 1.0));
    let rect = RectF::new(12.0, 20.0, 200.0, 24.0);
    let width = text_width("A", style);
    let mut atlas = BitmapTextAtlas::new();
    atlas.set_handle(ImageHandle(77));

    let mut centered = CollectingEncoder::default();
    assert!(atlas.draw_text_aligned(&mut centered, "A", rect, TextAlign::Center, style, 1.0));
    let center_min_x =
        centered.glyph_vertices.iter().map(|vertex| vertex.x).fold(f32::INFINITY, f32::min);

    let mut right = CollectingEncoder::default();
    assert!(atlas.draw_text_aligned(&mut right, "A", rect, TextAlign::Right, style, 1.0));
    let right_min_x =
        right.glyph_vertices.iter().map(|vertex| vertex.x).fold(f32::INFINITY, f32::min);
    let delta_error = (right_min_x - center_min_x - (rect.w - width) * 0.5).abs();
    assert!(
        delta_error <= 1.0 / 3.0 + 0.001,
        "center={center_min_x} right={right_min_x} width={width} error={delta_error}"
    );
}

#[test]
fn left_aligned_draws_match_unaligned_origins()
{
   let style = TextStyle::new(8.0, Color::rgba(1.0, 1.0, 1.0, 1.0));
   let rect = RectF::new(-12.0, 20.0, 200.0, 24.0);
   let mut atlas = BitmapTextAtlas::new();
   atlas.set_handle(ImageHandle(77));

   let mut aligned = CollectingEncoder::default();
   let mut direct = CollectingEncoder::default();
   assert!(atlas.draw_text_aligned(&mut aligned, "AB", rect, TextAlign::Left, style, 1.0));
   assert!(atlas.draw_text(&mut direct, "AB", rect.x, rect.y, style, 1.0));
   assert_eq!(aligned.glyph_vertices, direct.glyph_vertices);

   let spans = [TextSpan::new("A", style), TextSpan::new("B", style).with_y_offset(2.0)];
   aligned.glyph_vertices.clear();
   direct.glyph_vertices.clear();
   assert!(atlas.draw_text_spans_aligned(&mut aligned, &spans, rect, TextAlign::Left, 1.0));
   assert!(atlas.draw_text_spans(&mut direct, &spans, rect.x, rect.y, 1.0));
   assert_eq!(aligned.glyph_vertices, direct.glyph_vertices);
}

#[test]
#[ignore = "Release timing of two-atlas startup and 24 warm scrolling labels"]
fn bitmap_text_startup_and_scrolling_labels()
{
   use std::hint::black_box;
   use std::time::Instant;

   let style = TextStyle::new(14.0, Color::rgba(0.1, 0.1, 0.1, 1.0));
   let start = Instant::now();
   let mut atlas = BitmapTextAtlas::new();
   let second = BitmapTextAtlas::new();
   black_box(text_width("Sample", style));
   let startup = start.elapsed();
   black_box(&second);

   atlas.set_handle(ImageHandle(77));
   let labels: Vec<_> = (0..24).map(|i| format!("Contact {i:02}  •  Latest message preview")).collect();
   let mut encoder = CollectingEncoder::default();
   let mut samples = Vec::with_capacity(180);
   for frame in 0..181
   {
      encoder.glyph_vertices.clear();
      let offset = (frame % 64) as f32 * 0.25;
      let start = Instant::now();
      for (row, label) in labels.iter().enumerate()
      {
         let rect = RectF::new(12.0, row as f32 * 32.0 - offset, 360.0, 32.0);
         assert!(atlas.draw_text_aligned(&mut encoder, label, rect, TextAlign::Left, style, 3.0));
      }
      black_box(&encoder.glyph_vertices);
      if frame > 0
      {
         samples.push(start.elapsed());
      }
   }
   samples.sort_unstable();
   eprintln!("two_atlases_and_first_width={startup:?} labels_p50={:?} labels_p95={:?}", samples[90], samples[170]);
}

fn draw_bitmap_reference(
    encoder: &mut dyn RenderEncoder,
    ch: char,
    x: f32,
    y: f32,
    color: Color,
) {
    let Some(bitmap) = BASIC_FONTS.get(ch) else { return };
    for (row_index, row_bits) in bitmap.iter().copied().enumerate() {
        let mut run_start: Option<usize> = None;
        for col in 0..8 {
            let on = ((row_bits >> col) & 1) == 1;
            match (run_start, on) {
                (None, true) => run_start = Some(col),
                (Some(start), false) => {
                    draw_bitmap_reference_run(
                        encoder,
                        x,
                        y + row_index as f32,
                        start,
                        col,
                        color,
                    );
                    run_start = None;
                }
                _ => {}
            }
        }
        if let Some(start) = run_start {
            draw_bitmap_reference_run(
                encoder,
                x,
                y + row_index as f32,
                start,
                8,
                color,
            );
        }
    }
}

fn draw_bitmap_reference_run(
    encoder: &mut dyn RenderEncoder,
    x: f32,
    y: f32,
    start_col: usize,
    end_col: usize,
    color: Color,
) {
    let left = x + start_col as f32;
    let width = end_col.saturating_sub(start_col) as f32;
    let vertices = [
        Vertex { x: left, y, u: 0.0, v: 0.0, rgba: u32::MAX },
        Vertex { x: left + width, y, u: 1.0, v: 0.0, rgba: u32::MAX },
        Vertex { x: left, y: y + 1.0, u: 0.0, v: 1.0, rgba: u32::MAX },
        Vertex { x: left + width, y: y + 1.0, u: 1.0, v: 1.0, rgba: u32::MAX },
    ];
    encoder.draw_solid(&vertices, color);
}

#[test]
fn european_letters_have_ink_in_each_style_and_preserve_the_primary_baseline()
{
   let regular = TextStyle::new(16.0, Color::rgba(1.0, 1.0, 1.0, 1.0));
   let mut atlas = BitmapTextAtlas::new();
   atlas.set_handle(ImageHandle(55));
   for style in [regular, regular.bold(), regular.italic()]
   {
      let mut reference = CollectingEncoder::default();
      assert!(atlas.draw_text(&mut reference, "N", 0.0, 0.0, style, 1.0));
      for name in ["Łódź Gdańsk", "Işık Çağrı", "Dvořák Šťastný", "Erdős", "Ștefan Țurcanu", "Nguyễn Thị Hồng"]
      {
         let mut encoder = CollectingEncoder::default();
         assert!(atlas.draw_text(&mut encoder, name, 0.0, 0.0, style, 1.0));
         let letters = name.chars().filter(|ch| *ch != ' ');
         assert_eq!(encoder.glyph_vertices.len(), letters.clone().count() * 4, "{name} {style:?}");
         let (pixels, width, height) = atlas.image();
         for (ch, quad) in letters.zip(encoder.glyph_vertices.chunks_exact(4))
         {
            let x = (quad[0].u * width as f32).round() as usize;
            let y = (quad[0].v * height as f32).round() as usize;
            let w = ((quad[1].x - quad[0].x) * 3.0).round() as usize;
            let h = ((quad[2].y - quad[0].y) * 3.0).round() as usize;
            let ink = (y..y + h).any(|row|
            {
               let offset = row * width as usize + x;
               pixels[offset..offset + w].iter().any(|&alpha| alpha > 0)
            });
            assert!(ink, "{name} {ch} {style:?}");
         }
         if name.starts_with('N')
         {
            assert_eq!(&encoder.glyph_vertices[..4], reference.glyph_vertices.as_slice());
         }
      }
   }
}

#[test]
fn decomposed_vietnamese_draws_and_measures_like_composed_text()
{
   let regular = TextStyle::new(16.0, Color::rgba(1.0, 1.0, 1.0, 1.0));
   let mut atlas = BitmapTextAtlas::new();
   atlas.set_handle(ImageHandle(56));
   for style in [regular, regular.bold(), regular.italic()]
   {
      let mut reference = CollectingEncoder::default();
      assert!(atlas.draw_text(&mut reference, "Nguyễn", 0.0, 0.0, style, 1.0));
      let decomposed = "Nguye\u{302}\u{303}n";
      let mut actual = CollectingEncoder::default();
      assert!(atlas.draw_text(&mut actual, decomposed, 0.0, 0.0, style, 1.0));
      assert_eq!(reference.glyph_vertices, actual.glyph_vertices);
      assert_eq!(text_width(decomposed, style), text_width("Nguyễn", style));
      assert_eq!(text_width_pixel_snapped(decomposed, style), text_width_pixel_snapped("Nguyễn", style));
   }
}

#[test]
fn original_letters_keep_their_fontdue_advances_after_using_extra_faces()
{
   let regular = TextStyle::new(16.0, Color::rgba(1.0, 1.0, 1.0, 1.0));
   for (style, bytes) in [
      (regular, include_bytes!("../assets/Asap-Regular.ttf").as_slice()),
      (regular.bold(), include_bytes!("../assets/Asap-Bold.ttf").as_slice()),
      (regular.italic(), include_bytes!("../assets/Asap-Italic.ttf").as_slice()),
   ]
   {
      let font = Font::from_bytes(bytes, FontSettings::default()).unwrap();
      let label = "A café 42";
      let width = label.chars().map(|ch| font.metrics(ch, style.px * 3.0).advance_width.ceil()).sum::<f32>() / 3.0;
      assert!(text_width_pixel_snapped("ễ", style) > 0.0);
      assert_eq!(text_width_pixel_snapped(label, style), width);
   }
}
