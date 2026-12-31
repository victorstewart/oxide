use oxide_renderer_api::{Color, RectF};
use oxide_ui_core::elements::CharFilter;
use oxide_ui_core::{
    bitmap_text::{text_width, TextStyle},
    single_line_text_selection_highlight_layout, single_line_text_selection_index_for_x,
    single_line_text_selection_rect, text_caret_visible, text_char_slice,
    text_floating_placeholder_elapsed_progress, text_floating_placeholder_layout,
    text_floating_placeholder_target, text_floating_placeholder_tick, text_input_option_at,
    text_input_options_layout, text_selection_drag_anchor_at, text_word_range_at_char_index,
    EditableText, FieldFailRestoreMode, HorizontalShiftingText, SecureText, TextFieldPolicy,
    TextInputOption, TextInputOptionsConfig, TextSelectionDragAnchor, TextSelectionDragState,
    TextSelectionHighlightStyle, TextSelectionState, TextTapMemory,
};
use std::sync::Arc;

fn username_policy() -> TextFieldPolicy {
    TextFieldPolicy::new(CharFilter::Custom(Arc::new(|ch| ch.is_ascii_alphanumeric() || ch == '_')))
        .with_max_length(Some(15))
        .with_lowercase(true)
        .with_first_token_only_on_set(true)
}

fn login_username_policy() -> TextFieldPolicy {
    TextFieldPolicy::new(CharFilter::Custom(Arc::new(|ch| {
        ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '$')
    })))
    .with_max_length(Some(15))
    .with_lowercase(true)
    .with_first_token_only_on_set(true)
}

fn bio_policy() -> TextFieldPolicy {
    TextFieldPolicy::new(CharFilter::AlphanumericPlus(String::from("@-&(),.' +")))
        .with_max_length(Some(30))
}

fn login_password_policy() -> TextFieldPolicy {
    TextFieldPolicy::new(CharFilter::None).with_max_length(Some(30)).with_lowercase(true)
}

fn assert_close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() <= 0.01, "expected {expected}, got {actual}");
}

#[test]
fn text_fields_editable_rejects_invalid_and_overflow_commits_without_partial_changes() {
    let mut invalid = EditableText::new(login_username_policy());
    invalid.set("victor");
    invalid.apply_commit("A B");
    assert_eq!(invalid.value(), "victor");

    let mut overflow = EditableText::new(login_username_policy());
    overflow.set("abcdefghijklmn");
    overflow.apply_commit("OP");
    assert_eq!(overflow.value(), "abcdefghijklmn");
}

#[test]
fn text_fields_horizontal_set_uses_external_normalization_policy() {
    let mut text = HorizontalShiftingText::new(username_policy());
    text.set_text("Oxide UI!!");
    assert_eq!(text.text(), "oxide");
}

#[test]
fn text_fields_editable_set_keeps_generic_sanitization_without_external_token_split() {
    let mut text = EditableText::new(username_policy());
    text.set("user name!@#");
    assert_eq!(text.value(), "username");
}

#[test]
fn text_fields_horizontal_blur_trims_finished_text_and_clears_blank_values() {
    let mut trimmed =
        HorizontalShiftingText::new(bio_policy()).with_text("  build labs  ");
    trimmed.focus();
    trimmed.blur();
    assert_eq!(trimmed.value(), "build labs");
    assert!(!trimmed.is_focused());

    let mut cleared = HorizontalShiftingText::new(bio_policy()).with_text("   ");
    cleared.focus();
    cleared.blur();
    assert_eq!(cleared.value(), "");
    assert!(!cleared.is_focused());
}

#[test]
fn text_fields_horizontal_fail_modes_clear_and_restore_value() {
    let mut cleared =
        HorizontalShiftingText::new(username_policy()).with_text("pilot");
    cleared.focus();
    cleared.fail_with_message("taken", FieldFailRestoreMode::Clear);
    assert_eq!(cleared.display_text(), "taken");
    assert!(!cleared.can_interact());
    cleared.advance(HorizontalShiftingText::fail_duration_ms());
    assert_eq!(cleared.value(), "");
    assert!(!cleared.is_in_fail_mode());

    let mut restored =
        HorizontalShiftingText::new(username_policy()).with_text("pilot");
    restored.fail_with_message("checking", FieldFailRestoreMode::RestoreValue);
    restored.advance(HorizontalShiftingText::fail_duration_ms());
    assert_eq!(restored.value(), "pilot");
    assert!(!restored.is_in_fail_mode());
}

#[test]
fn text_fields_fail_message_shakes_briefly_and_stays_readable()
{
   let failing = |restore_mode|
   {
      let mut text = HorizontalShiftingText::new(username_policy()).with_text("pilot");
      text.fail_with_message("no connection, try again", restore_mode);
      text
   };
   let mut text = failing(FieldFailRestoreMode::RestoreValue);
   assert_eq!(text.fail_next_visual_delay_ms(), Some(0));
   text.advance(100);
   assert!(text.fail_offset_px().abs() > 1.0);
   text.advance(320);
   assert_eq!(text.fail_offset_px(), 0.0, "the shake is as short as before");
   assert_eq!(text.display_text(), "no connection, try again");
   assert_eq!(text.fail_next_visual_delay_ms(), Some(1_380), "a resting message needs no frame");
   text.advance(1_379);
   assert!(text.is_in_fail_mode());
   text.advance(1);
   assert!(!text.is_in_fail_mode());
   assert_eq!(text.fail_next_visual_delay_ms(), None);

   for (restore_mode, left) in [
      (FieldFailRestoreMode::RestoreValue, "pilot"),
      (FieldFailRestoreMode::Clear, ""),
   ]
   {
      let mut text = failing(restore_mode);
      text.end_fail();
      assert!(text.can_interact());
      assert_eq!(text.value(), left, "{restore_mode:?} ends early as it would have ended");
      text.focus();
      text.apply_commit("s");
      assert_eq!(text.value(), format!("{left}s"));
   }
}

#[test]
fn text_fields_long_text_keeps_its_caret_in_sight_and_rests()
{
   // Ten letters, each 10 wide, in a field 60 wide.
   let mut text = HorizontalShiftingText::new(bio_policy()).with_text("abcdefghij");
   let draw = |text: &HorizontalShiftingText| text.scroll_to_caret(text.caret_index() as f32 * 10.0, 100.0, 60.0);
   assert_eq!(draw(&text), 0.0, "without focus the text stays");
   text.focus();
   for (caret, scroll, why) in [
      (10, 40.0, "the end comes into sight"),
      (7, 40.0, "a caret in sight moves nothing"),
      (4, 40.0, "nor at the left edge"),
      (2, 20.0, "to the left just far enough"),
      (8, 20.0, "to the right still in sight"),
      (9, 30.0, "to the right just far enough"),
      (0, 0.0, "back to the start"),
   ]
   {
      text.set_caret_index(caret);
      assert_eq!(draw(&text), scroll, "{why}");
      text.advance(700);
      assert_eq!(draw(&text), scroll, "{why}, and it rests");
      assert_eq!(text.scroll(60.0), scroll, "{why}, for a tap");
      assert_eq!(text.scroll(30.0), scroll * 0.5, "{why}, in a field half as large");
   }
   text.set_caret_index(10);
   assert_eq!(draw(&text), 40.0);
   assert_eq!(text.scroll_to_caret(80.0, 80.0, 60.0), 20.0, "a shorter text leaves no gap behind it");
   assert_eq!(text.scroll_to_caret(50.0, 50.0, 60.0), 0.0, "a text that fits stays");
   assert_eq!(draw(&text), 40.0);
   text.blur();
   assert_eq!(draw(&text), 0.0, "leaving the field shows its start again");
}

#[test]
fn text_fields_secure_text_next_changes_when_its_last_character_is_hidden()
{
   let mut secure = SecureText::new(EditableText::new(login_password_policy()));
   secure.focus();
   assert_eq!(secure.next_visual_delay_ms(), None);
   secure.apply_commit("s");
   assert_eq!(secure.next_visual_delay_ms(), Some(1_500));
   secure.advance(600);
   assert_eq!(secure.next_visual_delay_ms(), Some(900));
   secure.fail_with_message("wrong", FieldFailRestoreMode::Clear);
   assert_eq!(secure.next_visual_delay_ms(), Some(0));
   secure.end_fail();
   assert_eq!((secure.next_visual_delay_ms(), secure.value()), (None, ""));
}

#[test]
fn text_fields_horizontal_supports_caret_movement_and_mid_string_insertions() {
    let mut text = HorizontalShiftingText::new(bio_policy()).with_text("Victor");
    text.focus();
    text.move_caret_left();
    text.move_caret_left();
    assert_eq!(text.caret_index(), 4);
    text.apply_commit(" X");
    assert_eq!(text.value(), "Vict Xor");
    assert_eq!(text.caret_index(), 6);
    text.apply_commit("\u{8}");
    assert_eq!(text.value(), "Vict or");
    assert_eq!(text.caret_index(), 5);
}

#[test]
fn text_fields_horizontal_edits_by_grapheme_cluster() {
    let policy = TextFieldPolicy::new(CharFilter::None).with_max_length(Some(30));
    let mut text = HorizontalShiftingText::new(policy).with_text("e\u{301}👨‍👩‍👧‍👦x");
    text.focus();
    text.move_caret_left();
    text.move_caret_left();
    assert_eq!(text.caret_index(), 1);

    text.apply_commit("!");
    assert_eq!(text.value(), "e\u{301}!👨‍👩‍👧‍👦x");
    assert_eq!(text.caret_index(), 2);

    assert_eq!(text.apply_selection_commit(2..3, "\u{8}"), Some(true));
    assert_eq!(text.value(), "e\u{301}!x");
    assert_eq!(text_char_slice("e\u{301}👨‍👩‍👧‍👦x", 0..1), "e\u{301}");
    assert_eq!(text_char_slice("e\u{301}👨‍👩‍👧‍👦x", 1..2), "👨‍👩‍👧‍👦");
}

#[test]
fn text_fields_editable_backspace_removes_grapheme_cluster() {
    let policy = TextFieldPolicy::new(CharFilter::None).with_max_length(Some(30));
    let mut text = EditableText::new(policy);
    text.set("e\u{301}x");

    text.apply_commit("\u{8}");
    assert_eq!(text.value(), "e\u{301}");
    text.apply_commit("\u{8}");
    assert_eq!(text.value(), "");
}

#[test]
fn text_fields_secure_mask_counts_grapheme_clusters() {
    let policy = TextFieldPolicy::new(CharFilter::None).with_max_length(Some(30));
    let mut editable = EditableText::new(policy);
    let family = "👨‍👩‍👧‍👦";
    editable.set(&format!("e\u{301}{family}x"));
    let mut secure = SecureText::new(editable);

    assert_eq!(secure.display_text(), "***");
    secure.set_caret_index(2);
    assert_eq!(secure.display_text_before_caret(), "**");
}

#[test]
fn text_fields_horizontal_replaces_selected_char_range_with_policy_filtering() {
    let mut text = HorizontalShiftingText::new(bio_policy()).with_text("Victor Lee");

    assert!(text.replace_char_range(7..10, "Stewart!!!"));
    assert_eq!(text.value(), "Victor Stewart");
    assert_eq!(text.caret_index(), 14);

    assert_eq!(text.apply_selection_commit(0..6, "\u{8}"), Some(true));
    assert_eq!(text.value(), " Stewart");
    assert_eq!(text.caret_index(), 0);
}

#[test]
fn text_fields_text_selection_helpers_find_words_and_rects() {
    assert_eq!(text_word_range_at_char_index("Victor Lee", 1), 0..6);
    assert_eq!(text_word_range_at_char_index("Victor Lee", 7), 7..10);
    assert_eq!(text_word_range_at_char_index("Victor Lee", 6), 0..6);
    assert_eq!(text_word_range_at_char_index("Victor Lee", 100), 7..10);

    let selection = TextSelectionState::new("name", 7..10);
    assert!(selection.is_active());

    let style = TextStyle::new(24.0, Color::rgba(1.0, 1.0, 1.0, 1.0));
    let rect = single_line_text_selection_rect(
        RectF::new(10.0, 20.0, 200.0, 40.0),
        12.0,
        "Victor Lee",
        style,
        selection.range,
    )
    .expect("selected word should produce a highlight rect");
    assert!(rect.x > 12.0);
    assert!(rect.w > 1.0);
    assert!(rect.h > 1.0);

    let highlight = TextSelectionHighlightStyle {
        fill: Color::rgba(0.10, 0.02, 0.08, 1.0),
        border: Color::rgba(1.0, 0.20, 0.46, 1.0),
        selected_text: Color::rgba(1.0, 0.20, 0.46, 1.0),
        border_px: 1.0,
        y_pad: 2.0,
        radius_px: 7.0,
    };
    let highlight_layout = single_line_text_selection_highlight_layout(
        RectF::new(10.0, 20.0, 200.0, 40.0),
        12.0,
        "Victor Lee",
        style,
        7..10,
        highlight,
    )
    .expect("selected word should produce a token layout");
    assert!((highlight_layout.token_rect.x - rect.x).abs() < 0.001);
    assert!((highlight_layout.token_rect.w - rect.w).abs() < 0.001);
    assert!(highlight_layout.token_rect.h > rect.h);
    assert_eq!(
        text_selection_drag_anchor_at(
            highlight_layout,
            highlight_layout.token_rect.x + 1.0,
            highlight_layout.token_rect.y + highlight_layout.token_rect.h * 0.50,
            4.0,
        ),
        Some(TextSelectionDragAnchor::Start)
    );
    assert_eq!(
        text_selection_drag_anchor_at(
            highlight_layout,
            highlight_layout.token_rect.x + highlight_layout.token_rect.w - 1.0,
            highlight_layout.token_rect.y + highlight_layout.token_rect.h * 0.50,
            4.0,
        ),
        Some(TextSelectionDragAnchor::End)
    );
    assert_eq!(
        text_selection_drag_anchor_at(
            highlight_layout,
            highlight_layout.token_rect.x - 12.0,
            highlight_layout.token_rect.y,
            4.0,
        ),
        None
    );

    let text_x = 100.0;
    let s_width = text_width("S", style);
    let st_width = text_width("St", style);
    let ste_width = text_width("Ste", style);
    let e_body_x = text_x + st_width + (ste_width - st_width) * 0.25;
    assert_eq!(
        single_line_text_selection_index_for_x(
            text_x,
            "Stewart",
            style,
            e_body_x,
            TextSelectionDragAnchor::End,
        ),
        3
    );
    assert_eq!(
        single_line_text_selection_index_for_x(
            text_x,
            "Stewart",
            style,
            text_x + s_width + (st_width - s_width) * 0.25,
            TextSelectionDragAnchor::Start,
        ),
        1
    );

    let mut drag = TextSelectionDragState::new(
        oxide_platform_api::TouchId(1),
        "name",
        TextSelectionDragAnchor::End,
        0,
        6,
    );
    assert_eq!(drag.range(), 0..6);
    drag.update_current_index(10);
    assert_eq!(drag.range(), 0..10);
    drag.update_current_index(3);
    assert_eq!(drag.range(), 0..3);
}

#[test]
fn text_fields_tap_memory_detects_same_field_double_taps_only() {
    let tap = TextTapMemory::new("first", 20.0, 40.0, 1_000);

    assert!(tap.is_double_tap("first", 22.0, 43.0, 1_200, 300, 8.0));
    assert!(!tap.is_double_tap("last", 22.0, 43.0, 1_200, 300, 8.0));
    assert!(!tap.is_double_tap("first", 22.0, 43.0, 1_400, 300, 8.0));
    assert!(!tap.is_double_tap("first", 40.0, 43.0, 1_200, 300, 8.0));
}

#[test]
fn text_fields_caret_visibility_blinks_half_period() {
    assert!(text_caret_visible(0));
    assert!(text_caret_visible(529));
    assert!(!text_caret_visible(530));
    assert!(!text_caret_visible(1059));
    assert!(text_caret_visible(1060));
}

#[test]
fn text_fields_floating_placeholder_centers_shrinks_and_returns_on_empty_blur() {
    let field = RectF::new(80.0, 120.0, 156.0, 32.0);
    let inline = TextStyle::new(18.0, Color::rgba(0.7, 0.7, 0.7, 0.52));
    let floating = TextStyle::new(11.0, Color::rgba(0.7, 0.7, 0.7, 0.62));
    let floating_y = field.y - 15.0;

    assert_eq!(text_floating_placeholder_target(false, true), 0.0);
    assert_eq!(text_floating_placeholder_target(true, true), 1.0);
    assert_eq!(text_floating_placeholder_target(false, false), 1.0);

    let centered =
        text_floating_placeholder_layout(field, "username", inline, floating, 0.0, floating_y);
    let floated =
        text_floating_placeholder_layout(field, "username", inline, floating, 1.0, floating_y);
    let halfway =
        text_floating_placeholder_layout(field, "username", inline, floating, 0.5, floating_y);

    assert_close(centered.rect.x + centered.rect.w * 0.50, field.x + field.w * 0.50);
    assert_close(floated.rect.x + floated.rect.w * 0.50, field.x + field.w * 0.50);
    assert!(floated.rect.w < centered.rect.w);
    assert!(floated.rect.y < centered.rect.y);
    assert!(halfway.rect.y < centered.rect.y);
    assert!(halfway.rect.y > floated.rect.y);
    assert_close(floated.rect.y, floating_y);

    let advancing = text_floating_placeholder_tick(0.0, true, true, 16);
    assert!(advancing > 0.0);
    let returning = text_floating_placeholder_tick(advancing, false, true, 16);
    assert!(returning < advancing);
    assert_eq!(text_floating_placeholder_elapsed_progress(1_000, 1_000), 0.0);
    assert_eq!(text_floating_placeholder_elapsed_progress(1_000, 1_160), 1.0);
}

#[test]
fn text_fields_input_options_layout_matches_field_width_and_hit_tests_options() {
    let field = RectF::new(260.0, 80.0, 120.0, 44.0);
    let layout = text_input_options_layout(
        field,
        RectF::new(0.0, 0.0, 640.0, 480.0),
        1.0,
        TextInputOptionsConfig::all(),
        10.6,
    )
    .expect("enabled options should lay out");

    let style = TextStyle::new(10.6, Color::rgba(1.0, 1.0, 1.0, 1.0)).bold();
    let cut_w = text_width(TextInputOption::Cut.label(), style);
    let copy_w = text_width(TextInputOption::Copy.label(), style);
    let select_all_w = text_width(TextInputOption::SelectAll.label(), style);
    let paste_w = text_width(TextInputOption::Paste.label(), style);
    let padding = 10.0;
    assert!(
        (layout.bubble_rect.w - (cut_w + copy_w + select_all_w + paste_w + padding * 8.0)).abs()
            < 0.001
    );
    assert_eq!(layout.bubble_rect.h, 30.0);
    assert!(
        (layout.bubble_rect.x - (field.x + field.w * 0.50 - layout.bubble_rect.w * 0.50)).abs()
            < 0.001
    );
    let cut = layout.cut_rect.expect("cut rect");
    let copy = layout.copy_rect.expect("copy rect");
    let select_all = layout.select_all_rect.expect("select all rect");
    let paste = layout.paste_rect.expect("paste rect");
    assert!((cut.w - (cut_w + padding * 2.0)).abs() < 0.001);
    assert!((copy.w - (copy_w + padding * 2.0)).abs() < 0.001);
    assert!((select_all.w - (select_all_w + padding * 2.0)).abs() < 0.001);
    assert!((paste.w - (paste_w + padding * 2.0)).abs() < 0.001);
    assert!((cut.x - layout.bubble_rect.x).abs() < 0.001);
    assert!((copy.x - (cut.x + cut.w)).abs() < 0.001);
    assert!((select_all.x - (copy.x + copy.w)).abs() < 0.001);
    assert!((paste.x - (select_all.x + select_all.w)).abs() < 0.001);
    assert!((paste.x + paste.w - (layout.bubble_rect.x + layout.bubble_rect.w)).abs() < 0.001);
    assert_eq!(
        text_input_option_at(layout, cut.x + cut.w * 0.50, layout.bubble_rect.y + 8.0),
        Some(TextInputOption::Cut)
    );
    assert_eq!(
        text_input_option_at(layout, copy.x + copy.w * 0.50, layout.bubble_rect.y + 8.0),
        Some(TextInputOption::Copy)
    );
    assert_eq!(
        text_input_option_at(
            layout,
            select_all.x + select_all.w * 0.50,
            layout.bubble_rect.y + 8.0
        ),
        Some(TextInputOption::SelectAll)
    );
    assert_eq!(
        text_input_option_at(layout, paste.x + paste.w * 0.50, layout.bubble_rect.y + 8.0),
        Some(TextInputOption::Paste)
    );
    assert_eq!(text_input_option_at(layout, 10.0, layout.bubble_rect.y + 8.0), None);

    let oversized = text_input_options_layout(
        RectF::new(10.0, 40.0, 500.0, 30.0),
        RectF::new(0.0, 0.0, 320.0, 480.0),
        1.0,
        TextInputOptionsConfig { cut: false, copy: false, select_all: true, paste: false },
        10.6,
    )
    .expect("oversized fields should still produce a layout");
    assert!(oversized.bubble_rect.w > select_all_w);
    assert!(oversized.bubble_rect.x <= 320.0 - oversized.bubble_rect.w - 8.0 + 0.001);
}

#[test]
fn text_fields_secure_reveals_only_the_latest_commit_for_1500ms() {
    let mut secure = SecureText::new(EditableText::new(login_password_policy()));
    secure.focus();
    secure.apply_commit("secret");
    assert_eq!(secure.display_text(), "secret");
    secure.advance(1_499);
    assert_eq!(secure.display_text(), "secret");
    secure.advance(1);
    assert_eq!(secure.display_text(), "******");

    secure.apply_commit("!");
    assert_eq!(secure.display_text(), "******!");
    secure.advance(1_500);
    assert_eq!(secure.display_text(), "*******");

    secure.apply_commit("\u{8}");
    assert_eq!(secure.value(), "secret");
    assert_eq!(secure.display_text(), "******");
}

#[test]
fn text_fields_secure_reveals_midstring_grapheme_commit_without_exposing_neighbors() {
    let policy = TextFieldPolicy::new(CharFilter::None).with_max_length(Some(30));
    let mut editable = EditableText::new(policy);
    editable.set("e\u{301}x");
    let mut secure = SecureText::new(editable);
    let family = "👨‍👩‍👧‍👦";

    secure.focus();
    secure.set_caret_index(1);
    secure.apply_commit(family);
    assert_eq!(secure.value(), format!("e\u{301}{family}x"));
    assert_eq!(secure.display_text(), format!("*{family}*"));
    assert_eq!(secure.display_text_before_caret(), format!("*{family}"));
    secure.advance(1_500);
    assert_eq!(secure.display_text(), "***");
}

#[test]
fn text_fields_secure_apply_edit_reveals_only_the_inserted_midstring_span() {
    let mut secure = SecureText::new(EditableText::new(login_password_policy()));
    secure.set("aaaa");
    secure.set_caret_index(2);
    secure.apply_edit("aaaaa");
    assert_eq!(secure.display_text(), "**a**");

    secure.apply_edit("aaaa");
    assert_eq!(secure.display_text(), "****");

    let policy = TextFieldPolicy::new(CharFilter::None).with_max_length(Some(30));
    let mut editable = EditableText::new(policy);
    editable.set("e\u{301}x");
    let mut unicode_secure = SecureText::new(editable);
    let family = "👨‍👩‍👧‍👦";
    unicode_secure.set_caret_index(1);
    unicode_secure.apply_edit(format!("e\u{301}{family}x").as_str());
    assert_eq!(unicode_secure.display_text(), format!("*{family}*"));
}

#[test]
fn text_fields_secure_manual_reveal_is_cancelled_by_input_blur_and_failure() {
    let mut secure = SecureText::new(EditableText::new(login_password_policy()));
    secure.set("secret");
    secure.set_caret_index(6);
    secure.reveal();
    assert!(secure.reveal_active());
    assert_eq!(secure.display_text(), "secret");
    secure.advance(1_499);
    assert_eq!(secure.display_text(), "secret");
    secure.advance(1);
    assert_eq!(secure.display_text(), "******");

    secure.reveal();
    secure.apply_commit("!");
    assert_eq!(secure.display_text(), "******!");
    secure.reveal();
    secure.blur();
    assert!(!secure.reveal_active());
    assert_eq!(secure.display_text(), "*******");

    secure.reveal();
    secure.fail_with_message("invalid", FieldFailRestoreMode::Clear);
    assert!(!secure.reveal_active());
    assert_eq!(secure.display_text(), "invalid");
    secure.advance(HorizontalShiftingText::fail_duration_ms());
    assert_eq!(secure.display_text(), "");
    assert!(!secure.is_in_fail_mode());
}

#[test]
fn marked_text_is_shown_at_the_caret_without_changing_the_value()
{
   fn require_sync<T: Sync>() {}
   require_sync::<HorizontalShiftingText>();
   let mut field = HorizontalShiftingText::new(username_policy()).with_text("az");
   field.focus();
   field.set_caret_index(1);
   let marked = "中👨‍👩‍👧‍👦é";
   field.set_marked_text(marked, 1..2);
   assert_eq!(field.marked_text(), Some((marked, 1..2)));
   assert_eq!(field.value(), "az");
   assert_eq!(field.text(), "az");
   assert_eq!(field.text_before_caret(), "a");
   assert_eq!(field.caret_index(), 1);
   assert_eq!(field.display_text(), format!("a{marked}z"));
   assert_eq!(field.display_text_before_caret(), "a中👨‍👩‍👧‍👦");
   field.set_marked_text("日本", 1..usize::MAX);
   assert_eq!(field.marked_text(), Some(("日本", 1..2)));
   assert_eq!(field.display_text(), "a日本z");
   assert_eq!(field.clone().display_text_before_caret(), "a日本");
   field.confirm_marked_text();
   assert_eq!(field.marked_text(), None);
   assert_eq!(field.display_text(), "az");
   field.set_marked_text("BC", 0..0);
   assert_eq!(field.display_text_before_caret(), "a");
   field.confirm_marked_text();
   field.confirm_marked_text();
   assert_eq!(field.value(), "abcz");
   assert_eq!(field.caret_index(), 3);
}

#[test]
fn marked_text_is_dropped_by_edits_blur_and_failure()
{
   type Edit = fn(&mut HorizontalShiftingText);
   let cases: &[(Edit, &str)] = &[
      (HorizontalShiftingText::clear_marked_text, "ab"),
      (|field| field.set_marked_text("", 0..0), "ab"),
      (|field| field.set_text("new"), "new"),
      (HorizontalShiftingText::clear, ""),
      (HorizontalShiftingText::blur, "ab"),
      (HorizontalShiftingText::blur_preserving_text, "ab"),
      (|field| field.apply_commit("c"), "abc"),
      (|field| { field.replace_char_range(0..1, "d"); }, "db"),
      (|field| field.fail_with_message("error", FieldFailRestoreMode::RestoreValue), "error"),
   ];
   for &(edit, expected) in cases
   {
      let mut field = HorizontalShiftingText::new(username_policy()).with_text("ab");
      field.focus();
      field.set_marked_text("候補", 2..2);
      edit(&mut field);
      assert_eq!(field.marked_text(), None);
      assert_eq!(field.display_text(), expected);
   }
}

#[test]
fn secure_replacement_reveals_only_new_whole_characters()
{
   let mut field = SecureText::new(EditableText::new(TextFieldPolicy::new(CharFilter::None)));
   field.set("ab👩");
   assert!(field.replace_char_range(1..2, "👨‍👩‍👧‍👦é"));
   assert_eq!(field.value(), "a👨‍👩‍👧‍👦é👩");
   assert_eq!(field.display_text(), "*👨‍👩‍👧‍👦é*");
   assert_eq!(field.caret_index(), 3);
   field.advance(1_500);
   assert_eq!(field.display_text(), "****");
   assert!(field.replace_char_range(1..3, "👧‍"));
   assert_eq!(field.display_text(), "**");
   assert!(field.replace_char_range(1..1, "\u{301}"));
   assert_eq!(field.caret_index(), 1);
   assert_eq!(field.display_text(), "**");
   field.apply_commit("\u{301}");
   assert_eq!(field.caret_index(), 1);
   assert_eq!(field.display_text(), "**");
   assert!(field.replace_char_range(0..1, ""));
   assert_eq!(field.display_text(), "*");
}
