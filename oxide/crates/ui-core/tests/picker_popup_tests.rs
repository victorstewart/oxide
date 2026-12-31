use oxide_platform_api::{HapticPattern, TouchId};
use oxide_renderer_api::RectF;
use oxide_ui_core::{
    PanelPopupState, PickerColumnCommit, PickerColumnState, PopupPickerState, PopupTapRegion,
};

fn assert_picker_commit(commit: Option<PickerColumnCommit>, selected_index: usize) {
    let commit = commit.expect("commit");
    assert_eq!(commit.selected_index(), selected_index);
    assert_eq!(commit.haptic_pattern(), HapticPattern::ImpactMedium);
}

#[test]
fn panel_popup_classifies_panel_and_outside_taps() {
    let mut popup = PanelPopupState::new();
    assert!(!popup.is_open());
    popup.open();
    assert!(popup.is_open());

    let panel = RectF::new(20.0, 40.0, 120.0, 60.0);
    assert_eq!(popup.classify_tap(panel, 80.0, 70.0), PopupTapRegion::Panel);
    assert_eq!(popup.classify_tap(panel, 10.0, 10.0), PopupTapRegion::Outside);

    popup.close();
    assert!(!popup.is_open());
}

#[test]
fn picker_column_drag_updates_position_and_snaps_with_legacy_rounding() {
    let mut picker = PickerColumnState::new(4, 0);
    picker.begin_drag(TouchId(7), 100.0, 34.0);
    assert!(picker.update_drag(TouchId(7), 49.0, 34.0));
    assert!(picker.position() > 1.49 && picker.position() < 1.51);
   assert!(picker.finish_drag(TouchId(7), 0.0, 0));
   assert!(picker.is_moving());
   assert_picker_commit(picker.advance(5_000), 1);
   assert!(!picker.is_moving());
    assert_eq!(picker.selected_index(), 1);

    picker.begin_drag(TouchId(8), 100.0, 34.0);
    assert!(picker.update_drag(TouchId(8), 49.2, 34.0));
   assert!(picker.finish_drag(TouchId(8), 0.0, 0));
   assert!(picker.is_moving());
   assert_picker_commit(picker.advance(5_000), 2);
   assert!(!picker.is_moving());
    assert_eq!(picker.selected_index(), 2);
}

#[test]
fn picker_column_clamps_drag_to_valid_indices() {
    let mut picker = PickerColumnState::new(5, 2);
    picker.begin_drag(TouchId(11), 120.0, 20.0);
    assert!(picker.update_drag(TouchId(11), -400.0, 20.0));
   assert!(picker.position() > 4.0);
   assert_eq!(picker.selected_index(), 4);
   assert!(picker.finish_drag(TouchId(11), 0.0, 0));
   assert!(picker.is_moving());
   assert_picker_commit(picker.advance(5_000), 4);
   assert_eq!(picker.position(), 4.0);
   assert!(!picker.is_moving());
}

#[test]
fn popup_picker_tracks_popup_visibility_and_drag_lifecycle() {
    let mut picker = PopupPickerState::new(3, 1);
    assert!(!picker.is_open());
    picker.open();
    assert!(picker.is_open());
    assert_eq!(
        picker.classify_panel_tap(RectF::new(0.0, 0.0, 40.0, 40.0), 8.0, 8.0),
        PopupTapRegion::Panel
    );
    assert_eq!(
        picker.classify_panel_tap(RectF::new(0.0, 0.0, 40.0, 40.0), 80.0, 8.0),
        PopupTapRegion::Outside
    );

    assert!(picker.begin_drag(0, TouchId(3), 50.0, 20.0));
    assert!(picker.is_dragging(0));
    assert_eq!(picker.drag_touch_id(0), Some(TouchId(3)));
    assert!(picker.update_drag(0, TouchId(3), 20.0, 20.0));
   assert!(picker.finish_drag(0, TouchId(3), 0.0, 0));
   assert!(picker.is_moving());
   assert_picker_commit(picker.advance(0, 5_000), 2);
   assert!(!picker.is_moving());
    assert!(!picker.is_dragging(0));

    picker.close();
    assert!(!picker.is_open());
    assert!(!picker.is_dragging(0));
}

#[test]
fn popup_picker_supports_independent_multi_column_selection() {
    let mut picker = PopupPickerState::from_columns(vec![3, 4], vec![1, 2]);
    picker.open();

    assert_eq!(picker.column_count(), 2);
    assert_eq!(picker.selected_index(0), Some(1));
    assert_eq!(picker.selected_index(1), Some(2));

    assert!(picker.begin_drag(1, TouchId(4), 100.0, 30.0));
    assert!(picker.update_drag(1, TouchId(4), 69.0, 30.0));
   assert!(picker.finish_drag(1, TouchId(4), 0.0, 0));
   assert!(picker.is_moving());
   assert_picker_commit(picker.advance(1, 5_000), 3);
   assert!(!picker.is_moving());
    assert_eq!(picker.selected_index(1), Some(3));
    assert_eq!(picker.selected_index(0), Some(1));
}

#[test]
fn picker_column_commit_carries_legacy_medium_haptic_intent() {
    let mut picker = PickerColumnState::new(3, 1);
    picker.begin_drag(TouchId(19), 100.0, 30.0);
    assert!(picker.update_drag(TouchId(19), 70.0, 30.0));
   assert!(picker.finish_drag(TouchId(19), 0.0, 0));
   assert!(picker.is_moving());
   assert_picker_commit(picker.advance(5_000), 2);
   assert!(!picker.is_moving());
}

#[test]
fn picker_rolls_to_a_whole_row_and_commits_once_at_rest()
{
   for (start, velocity, end) in [
      (3, 0.0, 3),
      (3, -145.0, 6),
      (3, -146.0, 7),
      (9, 165.0, 5),
      (2, 2_000.0, 0),
      (7, -2_000.0, 10),
   ]
   {
      let mut picker = PickerColumnState::new(11, start);
      picker.begin_drag(TouchId(1), 100.0, 20.0);
      assert!(!picker.finish_drag(TouchId(2), velocity, 100));
      assert!(picker.finish_drag(TouchId(1), velocity, 100));
      assert_eq!(picker.position(), start as f32);
      assert!(picker.is_moving());

      let mut bounced = false;
      let mut commit = None;
      for now_ms in (108..5_100).step_by(8)
      {
         commit = picker.advance(now_ms);
         if commit.is_some()
         {
            assert!(velocity == 0.0 || now_ms > 108);
            break;
         }
         assert!(picker.is_moving());
         assert!((0..=10).contains(&picker.selected_index()));
         bounced |= !(0.0..=10.0).contains(&picker.position());
         if now_ms == 108
         {
            assert!((picker.position() - start as f32) * velocity < 0.0);
         }
      }
      assert_eq!(bounced, end == 0 || end == 10);
      assert_picker_commit(commit, end);
      assert_eq!(picker.position(), end as f32);
      assert!(!picker.is_moving());
      assert_eq!(picker.advance(6_000), None);
      assert_eq!(picker.settle(), None);
   }
}

#[test]
fn popup_settles_at_destination_and_sync_discards_pending_selection()
{
   let mut picker = PopupPickerState::from_columns(vec![12, 12], vec![2, 2]);
   picker.open();
   for column in 0..2
   {
      assert!(picker.begin_drag(column, TouchId(1), 100.0, 20.0));
      assert!(picker.finish_drag(column, TouchId(1), -165.0, 0));
      assert_eq!(picker.advance(column, 16), None);
      assert_eq!(picker.selected_index(column), Some(2));
   }
   assert_picker_commit(picker.settle(0), 6);
   assert_eq!(picker.position(0), Some(6.0));
   assert_eq!(picker.settle(0), None);
   assert!(picker.is_moving());
   assert!(picker.sync_to_index(1, 4));
   assert!(!picker.is_moving());
   assert_eq!(picker.advance(1, 5_000), None);
   assert_eq!(picker.position(1), Some(4.0));
}

#[test]
fn picker_regrab_stops_in_place_and_releases_to_nearest_row()
{
   let mut picker = PickerColumnState::new(12, 2);
   picker.begin_drag(TouchId(1), 100.0, 20.0);
   assert!(picker.finish_drag(TouchId(1), -165.0, 0));
   assert_eq!(picker.advance(16), None);
   let position = picker.position();
   assert!((2.0..2.5).contains(&position));
   picker.begin_drag(TouchId(2), 100.0, 20.0);
   assert!(!picker.is_moving());
   assert_eq!(picker.advance(5_000), None);
   assert_eq!(picker.position(), position);
   assert!(picker.finish_drag(TouchId(2), 0.0, 5_000));
   assert_eq!(picker.advance(5_016), None);
   assert_picker_commit(picker.advance(10_000), 2);
   assert_eq!(picker.position(), 2.0);
}

#[test]
fn popup_close_stops_a_bounce_and_drops_unclaimed_feedback()
{
   let mut picker = PopupPickerState::new(5, 1);
   picker.open();
   assert!(picker.begin_drag(0, TouchId(1), 20.0, 30.0));
   assert!(picker.finish_drag(0, TouchId(1), 2_000.0, 0));
   assert_eq!(picker.advance(0, 50), None);
   assert!(picker.position(0).unwrap() < 0.0);
   picker.close();
   assert_eq!(picker.position(0), Some(0.0));
   assert!(!picker.is_moving());
   assert_eq!(picker.advance(0, 5_000), None);
}
