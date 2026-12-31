use oxide_input::{
    GestureConfig, GestureEvent, GestureOutcome, GestureRecognizer, PrimaryTouchTracker,
    ScrollAccumulator, ScrollPhase, TouchSurfaceEvent, TouchSurfaceRecognizer, TouchTarget,
};
use oxide_platform_api as api;

fn touch(id: api::TouchId, phase: api::TouchPhase, x: f32, y: f32) -> api::TouchEvent {
    api::TouchEvent {
        id,
        phase,
        timestamp_ns: 0,
        x,
        y,
        pressure: None,
        tilt: None,
        device: api::PointerDevice::Finger,
    }
}

fn start(id: u64, x: f32, y: f32) -> api::TouchEvent {
    touch(api::TouchId(id), api::TouchPhase::Start, x, y)
}

fn mv(id: u64, x: f32, y: f32) -> api::TouchEvent {
    touch(api::TouchId(id), api::TouchPhase::Move, x, y)
}

fn end(id: u64, x: f32, y: f32) -> api::TouchEvent {
    touch(api::TouchId(id), api::TouchPhase::End, x, y)
}

#[test]
fn tap_emitted_within_thresholds() {
    let mut gr = GestureRecognizer::with_defaults();
    let start = touch(api::TouchId(1), api::TouchPhase::Start, 10.0, 20.0);
    assert!(gr.on_touch(&start, 1000).is_empty());

    let end = touch(api::TouchId(1), api::TouchPhase::End, 10.5, 19.5);
    let evs = gr.on_touch(&end, 1100);
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0], GestureEvent::Tap { id: api::TouchId(1), x: 10.0, y: 20.0 });
}

#[test]
fn touch_event_timestamp_drives_gesture_timing() {
    let mut gr = GestureRecognizer::with_defaults();
    let mut start = touch(api::TouchId(1), api::TouchPhase::Start, 10.0, 20.0);
    start.timestamp_ns = 1_000_000_000;
    assert!(gr.on_touch(&start, 0).is_empty());

    let mut end = touch(api::TouchId(1), api::TouchPhase::End, 10.0, 20.0);
    end.timestamp_ns = 1_600_000_000;
    let held = GestureEvent::LongPress { id: api::TouchId(1), x: 10.0, y: 20.0 };
    assert_eq!(gr.on_touch(&end, 0), vec![held]);
}

/// Feeds one finger's moves, given as milliseconds and points to the right of where it began.
fn press(target: TouchTarget, moves: &[(u64, f32)], end: (u64, f32)) -> Vec<GestureEvent>
{
   let mut gr = GestureRecognizer::with_defaults();
   let mut events = gr.on_touch(&start(1, 100.0, 50.0), 1_000);
   gr.set_target(api::TouchId(1), target);
   for (at_ms, dx) in moves
   {
      if let Some(due_ms) = gr.next_hold_ms().filter(|due_ms| *due_ms <= 1_000 + at_ms)
      {
         events.extend(gr.on_time(due_ms));
      }
      events.extend(gr.on_touch(&mv(1, 100.0 + dx, 50.0), 1_000 + at_ms));
   }
   if let Some(due_ms) = gr.next_hold_ms().filter(|due_ms| *due_ms <= 1_000 + end.0)
   {
      events.extend(gr.on_time(due_ms));
   }
   events.extend(gr.on_touch(&self::end(1, 100.0 + end.1, 50.0), 1_000 + end.0));
   events
}

#[test]
fn a_press_counts_by_what_lies_under_it()
{
   let id = api::TouchId(1);
   let button = TouchTarget { hold_ms: None, drags: false, presses: true };
   let row = TouchTarget { drags: true, ..button };
   let message = TouchTarget { hold_ms: Some(250), ..row };
   let icon = TouchTarget { hold_ms: Some(500), ..button };
   let stopped_list = TouchTarget { presses: false, ..row };
   let tap = GestureEvent::Tap { id, x: 100.0, y: 50.0 };
   let hold = GestureEvent::LongPress { id, x: 100.0, y: 50.0 };
   let drag = |x: f32| GestureEvent::PanStart { id, x, y: 50.0 };
   let cases: &[(&str, TouchTarget, &[(u64, f32)], (u64, f32), Vec<GestureEvent>)] = &[
      ("a quick press", button, &[], (80, 0.0), vec![tap.clone()]),
      ("a slow press on a button", button, &[], (4_000, 0.0), vec![tap.clone()]),
      ("a slow press on a row", row, &[], (4_000, 0.0), vec![tap.clone()]),
      ("a sliding press on a button", button, &[(40, 12.0), (80, 30.0)], (900, 40.0), vec![tap.clone()]),
      ("a shaky press on a row", row, &[(40, 8.0)], (90, 9.0), vec![tap.clone()]),
      ("a drag on a row", row, &[(40, 12.0)], (2_000, 12.0), vec![drag(112.0)]),
      ("a drag from a button", button, &[(40, 30.0), (80, 50.0)], (2_000, 50.0), vec![drag(150.0)]),
      ("a still hold", message, &[], (400, 0.0), vec![hold.clone()]),
      ("a press shorter than the hold", message, &[], (240, 0.0), vec![tap.clone()]),
      ("a shaky hold", icon, &[(100, 6.0)], (700, 6.0), vec![hold.clone()]),
      ("a slide is no hold", icon, &[(100, 20.0)], (900, 20.0), vec![tap.clone()]),
      ("a drag is no hold", message, &[(100, 12.0)], (900, 12.0), vec![drag(112.0)]),
      ("a hold can turn into a drag", icon, &[(600, 0.0), (700, 12.0)], (2_000, 12.0), vec![hold.clone(), drag(112.0)]),
      ("a touch that stopped a list", stopped_list, &[], (80, 0.0), vec![]),
      ("a drag after stopping a list", stopped_list, &[(40, 12.0)], (2_000, 12.0), vec![drag(112.0)]),
   ];
   for (name, target, moves, end, expected) in cases
   {
      let mut events = press(*target, moves, *end);
      events.retain(|event| !matches!(event, GestureEvent::PanEnd { .. }));
      assert_eq!(&events, expected, "{name}");
   }
}

#[test]
fn a_hold_comes_from_the_clock_and_only_once()
{
   let mut gr = GestureRecognizer::with_defaults();
   // Touches carry the system's own time, which has nothing to do with the caller's.
   let mut touch = start(1, 10.0, 20.0);
   touch.timestamp_ns = 9_000_000_000_000;
   assert!(gr.on_touch(&touch, 1_000).is_empty());
   gr.set_target(api::TouchId(1), TouchTarget { hold_ms: Some(250), drags: true, presses: true });
   assert_eq!(gr.next_hold_ms(), Some(1_250));
   assert!(gr.on_time(1_249).is_empty());
   assert_eq!(gr.on_time(1_250), vec![GestureEvent::LongPress { id: api::TouchId(1), x: 10.0, y: 20.0 }]);
   assert_eq!(gr.next_hold_ms(), None);
   assert!(gr.on_time(5_000).is_empty());
   let mut lift = end(1, 10.0, 20.0);
   lift.timestamp_ns = touch.timestamp_ns + 800_000_000;
   assert!(gr.on_touch(&lift, 1_800).is_empty());
}

#[test]
fn a_second_tap_counts_from_the_first_ones_lift()
{
   let id = api::TouchId(2);
   let double = GestureEvent::DoubleTap { id, x: 30.0, y: 10.0 };
   let single = |x: f32| GestureEvent::Tap { id, x, y: 10.0 };
   // The first press lasts 800 ms. The profile it opened can be held, the second tap can't.
   for (name, gap_ms, x, lasts_ms, expected) in [
      ("nearby and soon", 300, 30.0, 60, double.clone()),
      ("held long", 100, 30.0, 2_000, double),
      ("too late", 301, 30.0, 60, single(30.0)),
      ("too far", 100, 60.0, 60, single(60.0)),
   ]
   {
      let mut gr = GestureRecognizer::with_defaults();
      gr.on_touch(&start(1, 10.0, 10.0), 0);
      gr.set_target(api::TouchId(1), TouchTarget { hold_ms: None, drags: false, presses: true });
      assert_eq!(gr.on_touch(&end(1, 10.0, 10.0), 800), vec![GestureEvent::Tap { id: api::TouchId(1), x: 10.0, y: 10.0 }]);
      gr.on_touch(&start(2, x, 10.0), 800 + gap_ms);
      let hold_ms = Some(500).filter(|_| lasts_ms > 500);
      gr.set_target(id, TouchTarget { hold_ms, drags: false, presses: true });
      assert_eq!(gr.on_time(800 + gap_ms + lasts_ms), vec![], "{name}");
      assert_eq!(gr.on_touch(&end(2, x, 10.0), 800 + gap_ms + lasts_ms), vec![expected], "{name}");
   }
}

#[test]
fn a_flick_keeps_the_speed_of_its_last_moments()
{
   // Ten points every 8 ms are 1250 points a second.
   for (name, rest_ms, expected) in [
      ("lifted at once", 0, 1_250.0..=1_251.0),
      ("lifted where the finger was", 8, 1_000.0..=1_250.0),
      ("rested first", 200, 0.0..=0.0),
   ]
   {
      let mut gr = GestureRecognizer::with_defaults();
      gr.on_touch(&start(1, 0.0, 0.0), 1_000);
      for step in 1..=10
      {
         gr.on_touch(&mv(1, 0.0, step as f32 * 10.0), 1_000 + step * 8);
      }
      let events = gr.on_touch(&end(1, 0.0, 100.0), 1_080 + rest_ms);
      let [GestureEvent::PanEnd { vx, vy, .. }] = events.as_slice() else
      {
         panic!("{name}: {events:?}");
      };
      assert_eq!(*vx, 0.0, "{name}");
      assert!(expected.contains(vy), "{name}: {vy}");
   }
}

#[test]
fn tap_recognized_after_small_move() {
    let mut gr = GestureRecognizer::with_defaults();
    assert!(gr.on_touch(&start(1, 10.0, 10.0), 0).is_empty());
    assert!(gr.on_touch(&mv(1, 12.0, 10.0), 50).is_empty());
    let events = gr.on_touch(&end(1, 12.0, 10.0), 150);
    assert_eq!(events, vec![GestureEvent::Tap { id: api::TouchId(1), x: 10.0, y: 10.0 }]);
}

#[test]
fn tap_suppressed_when_moved_too_far() {
    let mut gr = GestureRecognizer::with_defaults();
    let start = touch(api::TouchId(2), api::TouchPhase::Start, 0.0, 0.0);
    gr.on_touch(&start, 0);
    // move beyond pan_min_move
    let end = touch(api::TouchId(2), api::TouchPhase::End, 20.0, 0.0);
    let evs = gr.on_touch(&end, 100);
    assert!(evs.is_empty());
}

#[test]
fn long_press_triggers_and_pan_after_threshold() {
    let mut gr = GestureRecognizer::with_defaults();
    let start = touch(api::TouchId(3), api::TouchPhase::Start, 5.0, 5.0);
    gr.on_touch(&start, 0);
    // hold past long_ms without moving beyond pan threshold
    let hold = touch(api::TouchId(3), api::TouchPhase::Move, 5.5, 5.5);
    let evs = gr.on_touch(&hold, 500);
    assert!(matches!(evs.first(), Some(GestureEvent::LongPress { .. })));

    // subsequent move exceeding pan threshold should start pan
    let pan_begin = touch(api::TouchId(3), api::TouchPhase::Move, 20.0, 5.5);
    let evs = gr.on_touch(&pan_begin, 520);
    assert!(matches!(evs.first(), Some(GestureEvent::PanStart { .. })));

    // final end should generate PanEnd
    let pan_end = touch(api::TouchId(3), api::TouchPhase::End, 25.0, 5.5);
    let evs = gr.on_touch(&pan_end, 540);
    assert!(matches!(evs.first(), Some(GestureEvent::PanEnd { .. })));
}

#[test]
fn long_press_then_pan_move_and_end_are_ordered() {
    let mut gr = GestureRecognizer::with_defaults();
    gr.on_touch(&start(1, 0.0, 0.0), 0);
    let long = gr.on_touch(&mv(1, 1.0, 0.0), 500);
    assert_eq!(long, vec![GestureEvent::LongPress { id: api::TouchId(1), x: 0.0, y: 0.0 }]);
    let begin = gr.on_touch(&mv(1, 20.0, 0.0), 520);
    assert_eq!(begin, vec![GestureEvent::PanStart { id: api::TouchId(1), x: 20.0, y: 0.0 }]);
    let move_events = gr.on_touch(&mv(1, 25.0, 5.0), 540);
    assert_eq!(
        move_events,
        vec![GestureEvent::PanMove { id: api::TouchId(1), x: 25.0, y: 5.0, dx: 5.0, dy: 5.0 }]
    );
    let end_events = gr.on_touch(&end(1, 30.0, 10.0), 560);
    assert!(
        matches!(end_events.as_slice(), [GestureEvent::PanEnd { id, .. }] if *id == api::TouchId(1))
    );
}

#[test]
fn cancel_clears_track() {
    let mut gr = GestureRecognizer::with_defaults();
    let start = touch(api::TouchId(4), api::TouchPhase::Start, 0.0, 0.0);
    gr.on_touch(&start, 0);
    let cancel = touch(api::TouchId(4), api::TouchPhase::Cancel, 0.0, 0.0);
    let evs = gr.on_touch(&cancel, 10);
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0], GestureEvent::Cancel { id: api::TouchId(4) });
    // Ending afterwards should do nothing (track removed)
    let end = touch(api::TouchId(4), api::TouchPhase::End, 0.0, 0.0);
    assert!(gr.on_touch(&end, 20).is_empty());
}

#[test]
fn cancel_breaks_gesture_without_late_end_event() {
    let mut gr = GestureRecognizer::with_defaults();
    gr.on_touch(&start(1, 0.0, 0.0), 0);
    let _ = gr.on_touch(&mv(1, 2.0, 2.0), 50);
    let cancel = touch(api::TouchId(1), api::TouchPhase::Cancel, 2.0, 2.0);
    assert_eq!(gr.on_touch(&cancel, 60), vec![GestureEvent::Cancel { id: api::TouchId(1) }]);
    assert!(gr.on_touch(&end(1, 2.0, 2.0), 80).is_empty());
}

#[test]
fn deterministic_move_order_within_tick() {
    let mut gr = GestureRecognizer::with_defaults();
    gr.on_touch(&start(1, 0.0, 0.0), 0);
    let _ = gr.on_touch(&mv(1, 10.0, 0.0), 1);
    let first = gr.on_touch(&mv(1, 15.0, 0.0), 2);
    let second = gr.on_touch(&mv(1, 20.0, 0.0), 2);
    match (&first[..], &second[..]) {
        ([GestureEvent::PanMove { x: x1, .. }], [GestureEvent::PanMove { x: x2, .. }]) => {
            assert!(*x1 < *x2);
        }
        _ => panic!("expected PanMove events"),
    }
}

#[test]
fn scroll_accumulates_resets_and_tracks_momentum() {
    let mut acc = ScrollAccumulator::default();
    acc.push(1.0, 2.0, ScrollPhase::Began);
    acc.push(0.5, 1.0, ScrollPhase::Changed);
    let (dx, dy) = acc.take();
    assert!((dx - 1.5).abs() < 1e-6 && (dy - 3.0).abs() < 1e-6);
    let (dx2, dy2) = acc.take();
    assert!(dx2.abs() < 1e-6 && dy2.abs() < 1e-6);

    acc.push(0.0, -1.0, ScrollPhase::Momentum);
    assert!(acc.momentum());
    let _ = acc.take();
    assert!(acc.momentum());
    acc.push(0.0, 0.0, ScrollPhase::Began);
    assert!(!acc.momentum());
}

#[test]
fn gesture_track_overflow_replaces_duplicate_start() {
    let mut gr = GestureRecognizer::with_defaults();
    for id in 1..=4 {
        gr.on_touch(&touch(api::TouchId(id), api::TouchPhase::Start, id as f32, 0.0), id);
    }
    gr.on_touch(&touch(api::TouchId(5), api::TouchPhase::Start, 0.0, 0.0), 10);
    gr.on_touch(&touch(api::TouchId(5), api::TouchPhase::Start, 100.0, 100.0), 20);

    let events = gr.on_touch(&touch(api::TouchId(5), api::TouchPhase::End, 100.0, 100.0), 60);

    assert_eq!(events.len(), 1);
    assert_eq!(events[0], GestureEvent::Tap { id: api::TouchId(5), x: 100.0, y: 100.0 });
}

#[test]
fn pan_velocity_computation() {
    let cfg = GestureConfig { pan_min_move: 1.0, ..GestureConfig::default() };
    let mut gr = GestureRecognizer::new(cfg);
    let start = touch(api::TouchId(5), api::TouchPhase::Start, 0.0, 0.0);
    gr.on_touch(&start, 0);

    // initiate pan
    let move1 = touch(api::TouchId(5), api::TouchPhase::Move, 5.0, 0.0);
    let evs = gr.on_touch(&move1, 10);
    assert!(matches!(evs.first(), Some(GestureEvent::PanStart { .. })));

    let move2 = touch(api::TouchId(5), api::TouchPhase::Move, 8.0, 0.0);
    let evs = gr.on_touch(&move2, 20);
    assert!(matches!(evs.first(), Some(GestureEvent::PanMove { .. })));

    let end = touch(api::TouchId(5), api::TouchPhase::End, 10.0, 0.0);
    let evs = gr.on_touch(&end, 30);
    if let [GestureEvent::PanEnd { vx, vy, .. }] = evs.as_slice() {
        assert!(*vx > 0.0 && vy.abs() < 1e-3);
    } else {
        panic!("expected pan end event");
    }
}

#[test]
fn double_tap_detected() {
    let mut gr = GestureRecognizer::with_defaults();
    let start1 = touch(api::TouchId(10), api::TouchPhase::Start, 0.0, 0.0);
    gr.on_touch(&start1, 0);
    let end1 = touch(api::TouchId(10), api::TouchPhase::End, 0.5, 0.2);
    let tap = gr.on_touch(&end1, 80);
    assert!(matches!(tap.first(), Some(GestureEvent::Tap { .. })));

    let start2 = touch(api::TouchId(11), api::TouchPhase::Start, 0.2, 0.1);
    gr.on_touch(&start2, 130);
    let end2 = touch(api::TouchId(11), api::TouchPhase::End, 0.4, 0.0);
    let events = gr.on_touch(&end2, 200);
    assert_eq!(events.len(), 1);
    assert!(matches!(events.first(), Some(GestureEvent::DoubleTap { .. })));
}

#[test]
fn gesture_outcome_haptics() {
    let mut gr = GestureRecognizer::with_defaults();
    let start = touch(api::TouchId(20), api::TouchPhase::Start, 1.0, 1.0);
    gr.on_touch(&start, 0);
    let end = touch(api::TouchId(20), api::TouchPhase::End, 1.0, 1.0);
    let outcomes = gr.on_touch_with_feedback(&end, 40);
    assert_eq!(outcomes.len(), 1);
    assert_eq!(
        outcomes[0],
        GestureOutcome {
            event: GestureEvent::Tap { id: api::TouchId(20), x: 1.0, y: 1.0 },
            haptic: Some(api::HapticPattern::Selection)
        }
    );
}

#[test]
fn touch_surface_recognizer_owns_two_touch_pinch_semantics() {
    let mut surface = TouchSurfaceRecognizer::new();
    surface.on_touch(&touch(api::TouchId(1), api::TouchPhase::Start, 180.0, 400.0));
    surface.on_touch(&touch(api::TouchId(2), api::TouchPhase::Start, 220.0, 400.0));

    let out = surface.on_touch(&touch(api::TouchId(2), api::TouchPhase::Move, 260.0, 400.0));

    assert!(out.iter().any(|event| matches!(
        event,
        TouchSurfaceEvent::Pinch { scale_delta, log2_scale_delta, .. }
            if (*scale_delta - 2.0).abs() < 0.001 && (*log2_scale_delta - 1.0).abs() < 0.001
    )));
    assert!(out.iter().any(|event| matches!(
        event,
        TouchSurfaceEvent::Pan { touch_count: 2, dx, dy, .. }
            if (*dx - 20.0).abs() < 0.001 && dy.abs() < 0.001
    )));
}

#[test]
fn touch_surface_single_touch_pan_from_raw_events() {
    let mut surface = TouchSurfaceRecognizer::new();
    assert_eq!(
        surface.on_touch(&start(1, 100.0, 200.0)),
        vec![TouchSurfaceEvent::ActiveTouchesChanged { touch_count: 1, x: 100.0, y: 200.0 }]
    );

    assert_eq!(
        surface.on_touch(&mv(1, 124.0, 190.0)),
        vec![TouchSurfaceEvent::Pan { touch_count: 1, x: 124.0, y: 190.0, dx: 24.0, dy: -10.0 }]
    );
}

#[test]
fn touch_surface_two_touch_pinch_and_center_pan_from_raw_events() {
    let mut surface = TouchSurfaceRecognizer::new();
    let _ = surface.on_touch(&start(2, 220.0, 400.0));
    let _ = surface.on_touch(&start(1, 180.0, 400.0));

    assert_eq!(
        surface.on_touch(&mv(1, 160.0, 390.0)),
        vec![
            TouchSurfaceEvent::Pinch {
                x: 190.0,
                y: 395.0,
                scale_delta: ((60.0_f32 * 60.0) + (10.0_f32 * 10.0)).sqrt() / 40.0,
                log2_scale_delta: (((60.0_f32 * 60.0) + (10.0_f32 * 10.0)).sqrt() / 40.0).log2(),
                gesture_scale: ((60.0_f32 * 60.0) + (10.0_f32 * 10.0)).sqrt() / 40.0,
                log2_gesture_scale: (((60.0_f32 * 60.0) + (10.0_f32 * 10.0)).sqrt() / 40.0).log2(),
            },
            TouchSurfaceEvent::Pan { touch_count: 2, x: 190.0, y: 395.0, dx: -10.0, dy: -5.0 },
        ]
    );
}

#[test]
fn touch_surface_pinch_reports_cumulative_gesture_scale() {
    let mut surface = TouchSurfaceRecognizer::new();
    let _ = surface.on_touch(&start(1, 180.0, 400.0));
    let _ = surface.on_touch(&start(2, 220.0, 400.0));

    let first = surface.on_touch(&mv(2, 222.0, 400.0));
    let second = surface.on_touch(&mv(2, 224.0, 400.0));

    assert!(first.iter().any(|event| matches!(
        event,
        TouchSurfaceEvent::Pinch { scale_delta, gesture_scale, .. }
            if (*scale_delta - 1.05).abs() < 0.001
                && (*gesture_scale - 1.05).abs() < 0.001
    )));
    assert!(second.iter().any(|event| matches!(
        event,
        TouchSurfaceEvent::Pinch { scale_delta, gesture_scale, .. }
            if (*scale_delta - (44.0 / 42.0)).abs() < 0.001
                && (*gesture_scale - 1.10).abs() < 0.001
    )));
}

#[test]
fn touch_surface_frame_uses_lowest_two_touch_ids() {
    let mut surface = TouchSurfaceRecognizer::new();
    surface.on_touch(&touch(api::TouchId(7), api::TouchPhase::Start, 700.0, 700.0));
    surface.on_touch(&touch(api::TouchId(5), api::TouchPhase::Start, 100.0, 100.0));
    surface.on_touch(&touch(api::TouchId(6), api::TouchPhase::Start, 300.0, 100.0));

    let out = surface.on_touch(&touch(api::TouchId(6), api::TouchPhase::Move, 340.0, 120.0));

    assert!(out.iter().any(|event| matches!(
        event,
        TouchSurfaceEvent::Pinch { x, y, scale_delta, .. }
            if (*x - 220.0).abs() < 0.001
                && (*y - 110.0).abs() < 0.001
                && *scale_delta > 1.20
                && *scale_delta < 1.21
    )));
    assert!(out.iter().any(|event| matches!(
        event,
        TouchSurfaceEvent::Pan { touch_count: 2, x, y, dx, dy }
            if (*x - 220.0).abs() < 0.001
                && (*y - 110.0).abs() < 0.001
                && (*dx - 20.0).abs() < 0.001
                && (*dy - 10.0).abs() < 0.001
    )));
}

#[test]
fn touch_surface_overflow_preserves_active_count_and_lowest_pair() {
    let mut surface = TouchSurfaceRecognizer::new();
    surface.on_touch(&touch(api::TouchId(20), api::TouchPhase::Start, 500.0, 500.0));
    surface.on_touch(&touch(api::TouchId(21), api::TouchPhase::Start, 600.0, 500.0));
    surface.on_touch(&touch(api::TouchId(22), api::TouchPhase::Start, 700.0, 500.0));
    surface.on_touch(&touch(api::TouchId(23), api::TouchPhase::Start, 800.0, 500.0));
    surface.on_touch(&touch(api::TouchId(19), api::TouchPhase::Start, 100.0, 100.0));

    assert_eq!(surface.active_count(), 5);
    let out = surface.on_touch(&touch(api::TouchId(20), api::TouchPhase::Move, 540.0, 520.0));

    assert!(out.iter().any(|event| matches!(
        event,
        TouchSurfaceEvent::Pan { touch_count: 2, x, y, dx, dy }
            if (*x - 320.0).abs() < 0.001
                && (*y - 310.0).abs() < 0.001
                && (*dx - 20.0).abs() < 0.001
                && (*dy - 10.0).abs() < 0.001
    )));
}

#[test]
fn touch_surface_cancel_removes_active_touch() {
    let mut surface = TouchSurfaceRecognizer::new();
    let _ = surface.on_touch(&start(1, 0.0, 0.0));

    assert_eq!(surface.active_count(), 1);
    let cancel = touch(api::TouchId(1), api::TouchPhase::Cancel, 0.0, 0.0);
    let out = surface.on_touch(&cancel);

    assert_eq!(surface.active_count(), 0);
    assert_eq!(
        out,
        vec![TouchSurfaceEvent::ActiveTouchesChanged { touch_count: 0, x: 0.0, y: 0.0 }]
    );
}

#[test]
fn touch_surface_invalid_cancel_removes_active_touch() {
    let mut surface = TouchSurfaceRecognizer::new();
    let _ = surface.on_touch(&start(1, 40.0, 80.0));

    let cancel = touch(api::TouchId(1), api::TouchPhase::Cancel, f32::NAN, f32::INFINITY);
    let out = surface.on_touch(&cancel);

    assert_eq!(surface.active_count(), 0);
    assert_eq!(
        out,
        vec![TouchSurfaceEvent::ActiveTouchesChanged { touch_count: 0, x: 0.0, y: 0.0 }]
    );
}

#[test]
fn touch_surface_invalid_end_preserves_remaining_pan_anchor() {
    let mut surface = TouchSurfaceRecognizer::new();
    let _ = surface.on_touch(&start(1, 40.0, 80.0));
    let _ = surface.on_touch(&start(2, 80.0, 80.0));

    let end = touch(api::TouchId(2), api::TouchPhase::End, f32::NAN, f32::INFINITY);
    assert_eq!(
        surface.on_touch(&end),
        vec![TouchSurfaceEvent::ActiveTouchesChanged { touch_count: 1, x: 40.0, y: 80.0 }]
    );

    assert_eq!(
        surface.on_touch(&touch(api::TouchId(1), api::TouchPhase::Move, 40.0, 70.0)),
        vec![TouchSurfaceEvent::Pan {
            touch_count: 1,
            x: 40.0,
            y: 70.0,
            dx: 0.0,
            dy: -10.0,
        }]
    );
}

#[test]
fn primary_touch_tracks_pointer_motion() {
    let mut tracker = PrimaryTouchTracker::default();
    let start = tracker.on_touch(&start(42, 10.0, 20.0), 10);
    let start_ptr = start.pointer.expect("pointer on start");
    assert_eq!(start_ptr.buttons, 1);

    let move_ev = tracker.on_touch(&mv(42, 12.5, 25.0), 20);
    let ptr = move_ev.pointer.expect("pointer on move");
    assert!((ptr.dx - 2.5).abs() < 1e-4);
    assert!((ptr.dy - 5.0).abs() < 1e-4);
    assert_eq!(ptr.buttons, 1);

    let end = tracker.on_touch(&end(42, 13.0, 26.0), 30);
    let ptr_end = end.pointer.expect("pointer on end");
    assert_eq!(ptr_end.buttons, 0);
    assert!(!end.double_tap);
}

#[test]
fn primary_touch_detects_double_tap() {
    let mut tracker = PrimaryTouchTracker::default();
    let first_start = tracker.on_touch(&start(1, 0.0, 0.0), 0);
    assert!(first_start.pointer.is_some());
    let first_end = tracker.on_touch(&end(1, 1.0, 1.0), 150_000_000);
    assert!(!first_end.double_tap);

    let second_start = tracker.on_touch(&start(2, 0.0, 0.0), 260_000_000);
    assert!(second_start.pointer.is_some());
    let second_end = tracker.on_touch(&end(2, 1.0, 1.0), 340_000_000);
    assert!(second_end.double_tap);
}
