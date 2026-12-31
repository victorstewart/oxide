use oxide_ui_core::ScrollState;

#[test]
fn offset_is_zero_when_content_fits_viewport() {
    let mut state = ScrollState::new(200.0, 400.0);
    assert_eq!(state.max_offset(), 0.0);
    assert_eq!(state.set_offset(100.0), 0.0);
    assert_eq!(state.scroll_by(25.0), 0.0);
}

#[test]
fn scroll_state_clamps_to_bounds() {
    let mut state = ScrollState::new(800.0, 300.0);
    assert_eq!(state.max_offset(), 500.0);
    assert_eq!(state.scroll_by(200.0), 200.0);
    assert_eq!(state.scroll_by(700.0), 500.0);
    assert_eq!(state.scroll_by(-900.0), 0.0);
}

#[test]
fn progress_is_clamped_to_unit_interval() {
    let mut state = ScrollState::new(1_200.0, 300.0);
    assert_eq!(state.set_offset(9_999.0), state.max_offset());
    assert!((state.progress() - 1.0).abs() < f32::EPSILON);
    assert_eq!(state.set_offset(-5.0), 0.0);
    assert!((state.progress() - 0.0).abs() < f32::EPSILON);
}

#[test]
fn scroll_state_progress_tracks_extent_and_rejects_non_finite_values() {
    let mut state = ScrollState::new(900.0, 300.0);
    state.set_offset(300.0);
    assert!((state.progress() - 0.5).abs() < 0.0001);

    state.update_extents(200.0, 400.0);
    assert_eq!(state.max_offset(), 0.0);
    assert_eq!(state.offset(), 0.0);
    assert_eq!(state.progress(), 0.0);

    let mut invalid = ScrollState::new(f32::NAN, f32::INFINITY);
    assert_eq!(invalid.max_offset(), 0.0);
    assert_eq!(invalid.offset(), 0.0);

    invalid.update_extents(500.0, 100.0);
    invalid.set_offset(f32::NAN);
    assert_eq!(invalid.offset(), 0.0);
    invalid.scroll_by(f32::INFINITY);
    assert_eq!(invalid.offset(), 0.0);
}


/// Lets the area move until it rests. Returns its offsets and the time it took.
fn run(state: &mut ScrollState, from_ms: u64, step_ms: u64) -> (Vec<f32>, u64)
{
   let mut offsets = vec![state.offset()];
   let mut now_ms = from_ms;
   while state.is_moving()
   {
      now_ms += step_ms;
      state.advance(now_ms);
      offsets.push(state.offset());
      assert!(now_ms < from_ms + 20_000, "it never rests");
   }
   assert!(!state.advance(now_ms + step_ms), "resting asks for no more frames");
   (offsets, now_ms - from_ms)
}

fn dragged(content: f32, start: f32, pull: f32) -> ScrollState
{
   let mut state = ScrollState::new(content, 800.0);
   state.set_offset(start);
   state.begin_drag();
   state.drag_by(pull);
   state
}

#[test]
fn a_flick_glides_and_the_ends_bounce()
{
   // (content, start, pull, speed at the lift, where it rests, how far past an end it went)
   for (name, content, start, pull, speed, rest, past) in [
      ("a flick in the middle", 9_000.0, 1_000.0, 0.0, 1_000.0, 1_497.5, 0.0..=0.0),
      ("a flick back", 9_000.0, 4_000.0, 0.0, -1_000.0, 3_502.5, 0.0..=0.0),
      ("no flick", 9_000.0, 1_000.0, 40.0, 0.0, 1_040.0, 0.0..=0.0),
      ("a flick into the end", 9_000.0, 8_000.0, 0.0, 3_000.0, 8_200.0, 60.0..=120.0),
      ("a flick into the start", 9_000.0, 100.0, 0.0, -3_000.0, 0.0, 60.0..=120.0),
      ("a pull past the end", 9_000.0, 8_200.0, 300.0, 0.0, 8_200.0, 100.0..=165.0),
      ("a pull past the start", 9_000.0, 0.0, -300.0, 0.0, 0.0, 100.0..=165.0),
      ("a list shorter than the screen", 300.0, 0.0, 300.0, 0.0, 0.0, 100.0..=165.0),
      ("pulled past the start and flicked in", 9_000.0, 0.0, -40.0, 1_000.0, 477.0, 10.0..=40.0),
      ("pulled past the start and let go gently", 9_000.0, 0.0, -300.0, 100.0, 0.0, 100.0..=165.0),
   ]
   {
      let mut state = dragged(content, start, pull);
      state.release(speed, 1_000);
      let (offsets, took_ms) = run(&mut state, 1_000, 8);
      let max = state.max_offset();
      let furthest = offsets.iter().map(|offset| (0.0 - offset).max(offset - max)).fold(0.0, f32::max);
      assert!((state.offset() - rest).abs() < 2.0, "{name}: rests at {}", state.offset());
      assert!(past.contains(&furthest), "{name}: went {furthest} past the end");
      assert!(took_ms < 4_000, "{name}: took {took_ms} ms");
      assert!(offsets.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 30.0), "{name}: jumps");

      // The same way on any screen.
      for step_ms in [16, 17, 70]
      {
         let mut other = dragged(content, start, pull);
         other.release(speed, 1_000);
         let other_offsets = run(&mut other, 1_000, step_ms).0;
         assert!((other.offset() - state.offset()).abs() < 0.01, "{name} every {step_ms} ms");
         if step_ms == 16
         {
            for (index, offset) in other_offsets.iter().enumerate().take(offsets.len() / 2)
            {
               assert!((offset - offsets[index * 2]).abs() < 0.6, "{name} differs at frame {index}");
            }
         }
      }
   }
}

#[test]
fn an_area_without_bounce_stops_at_its_ends()
{
   let mut state = ScrollState::new(2_000.0, 800.0).without_bounce();
   state.begin_drag();
   assert_eq!(state.drag_by(-50.0), 0.0);
   assert_eq!(state.drag_by(30.0), 30.0, "it follows again at once");
   state.release(6_000.0, 0);
   let (offsets, _) = run(&mut state, 0, 16);
   assert_eq!(state.offset(), 1_200.0);
   assert!(offsets.iter().all(|offset| (0.0..=1_200.0).contains(offset)));
}

#[test]
fn a_touch_or_a_jump_ends_the_motion()
{
   let mut state = dragged(9_000.0, 8_100.0, 0.0);
   state.release(3_000.0, 0);
   while state.offset() <= 8_200.0
   {
      state.advance(100);
      state.advance(110);
   }
   let caught = state.offset();
   // More content or a new frame does not pull a moving list back to its end.
   state.update_extents(9_000.0, 800.0);
   assert_eq!(state.offset(), caught);
   state.begin_drag();
   assert!(!state.is_moving() && !state.advance(200));
   assert!((state.drag_by(0.0) - caught).abs() < 0.1, "a finger holds it where it is");
   state.release(0.0, 200);
   run(&mut state, 200, 16);
   assert_eq!(state.offset(), 8_200.0);

   state.begin_drag();
   state.release(-3_000.0, 1_000);
   state.advance(1_100);
   assert_eq!(state.set_offset(50.0), 50.0);
   assert!(!state.advance(1_200));
   assert_eq!(state.offset(), 50.0);

   state.begin_drag();
   state.drag_by(-200.0);
   state.stop();
   assert_eq!((state.offset(), state.is_dragging()), (0.0, false));
}

#[test]
fn a_flick_can_be_made_to_stop_on_a_row()
{
   for (start, speed, row) in [(0.0, 900.0, 15.0), (300.0, -200.0, 7.0), (10.0, 0.0, 0.0), (16.0, 0.0, 1.0),
      (2_900.0, 2_000.0, 100.0), (40.0, -3_000.0, 0.0)]
   {
      let mut state = ScrollState::new(3_150.0, 150.0);
      state.set_offset(start);
      state.begin_drag();
      state.release_onto(speed, 0, |rest| (rest / 30.0).round() * 30.0);
      let (offsets, _) = run(&mut state, 0, 8);
      assert_eq!(state.offset(), row * 30.0, "from {start} at {speed}");
      assert!(offsets.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 30.0), "from {start} at {speed}: jumps");
   }
}

#[test]
fn repeated_frames_and_invalid_release_speeds_keep_the_offset_finite()
{
   for speed in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN, 3_000.0]
   {
      let mut state = dragged(2_000.0, 0.0, -80.0);
      state.release(speed, 1_000);
      state.advance(1_100);
      let first = state.offset();
      state.advance(1_100);
      assert_eq!(state.offset(), first);
      assert!(first.is_finite());
      run(&mut state, 1_100, 16);
   }
}

#[test]
fn a_grid_without_bounce_obeys_a_shorter_extent_during_a_drag()
{
   let mut state = ScrollState::new(2_000.0, 800.0).without_bounce();
   state.begin_drag();
   state.drag_by(800.0);
   state.update_extents(1_000.0, 800.0);
   assert_eq!(state.offset(), 200.0);
   assert_eq!(state.drag_by(-30.0), 170.0);
}

#[test]
fn appending_a_page_during_a_glide_replaces_the_previous_end()
{
   for bounce in [true, false]
   {
      let mut state = ScrollState::new(1_600.0, 300.0);
      if !bounce
      {
         state = state.without_bounce();
      }
      state.set_offset(1_000.0);
      state.begin_drag();
      state.release(1_500.0, 0);
      assert!(state.advance(100));
      state.update_extents(3_200.0, 300.0);
      assert!(!state.advance(4_000));
      assert_eq!(state.offset(), 1_747.5);
   }
}
