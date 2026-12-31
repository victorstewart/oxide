//! Oxide input crate
//!
//! Provides gesture helpers (tap, long-press, pan) over the platform-agnostic
//! input events defined in `oxide-platform-api`.
#![allow(clippy::all, clippy::pedantic)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::module_name_repetitions,
    clippy::cast_precision_loss
)]

use oxide_platform_api as api;

/// Configuration for gesture recognition thresholds.
#[derive(Debug, Clone, Copy)]
pub struct GestureConfig {
    /// How far a press may slide where nothing under it can be dragged.
    pub tap_max_move: f32,
    pub long_ms: u64,
    pub pan_min_move: f32,
    /// The longest time from one tap's lift to the next touch of a double tap.
    pub double_tap_max_ms: u64,
    pub double_tap_max_move: f32,
}

impl Default for GestureConfig {
    fn default() -> Self {
        Self {
            tap_max_move: 44.0,
            long_ms: 500,
            pan_min_move: 10.0,
            double_tap_max_ms: 300,
            double_tap_max_move: 44.0,
        }
    }
}

/// What lies under a new touch. Only the caller can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TouchTarget
{
   /// How long a still finger must rest there to hold it, or None if it can't be held.
   pub hold_ms: Option<u64>,
   /// Something there follows the finger, so a slide is a drag and not a press.
   pub drags: bool,
   /// False for a touch that already did its work, such as stopping a moving list.
   pub presses: bool,
}

/// High-level gesture outputs. A press belongs to what the finger went down on, so taps
/// and holds carry the point where it did.
#[derive(Debug, Clone, PartialEq)]
pub enum GestureEvent {
    Tap { id: api::TouchId, x: f32, y: f32 },
    DoubleTap { id: api::TouchId, x: f32, y: f32 },
    LongPress { id: api::TouchId, x: f32, y: f32 },
    PanStart { id: api::TouchId, x: f32, y: f32 },
    PanMove { id: api::TouchId, x: f32, y: f32, dx: f32, dy: f32 },
    PanEnd { id: api::TouchId, x: f32, y: f32, vx: f32, vy: f32 },
    Cancel { id: api::TouchId },
}

#[derive(Debug, Clone, PartialEq)]
pub struct GestureOutcome {
    pub event: GestureEvent,
    pub haptic: Option<api::HapticPattern>,
}

/// Raw-touch surface gestures derived inside Oxide.
#[derive(Debug, Clone, PartialEq)]
pub enum TouchSurfaceEvent {
    ActiveTouchesChanged {
        touch_count: u8,
        x: f32,
        y: f32,
    },
    Pan {
        touch_count: u8,
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    },
    Pinch {
        x: f32,
        y: f32,
        scale_delta: f32,
        log2_scale_delta: f32,
        gesture_scale: f32,
        log2_gesture_scale: f32,
    },
}

pub fn touch_phase_from_raw(phase: u32) -> Option<api::TouchPhase> {
    match phase {
        0 => Some(api::TouchPhase::Start),
        1 => Some(api::TouchPhase::Move),
        2 => Some(api::TouchPhase::End),
        3 => Some(api::TouchPhase::Cancel),
        _ => None,
    }
}

pub fn pointer_device_from_raw(device: u32) -> api::PointerDevice {
    match device {
        1 => api::PointerDevice::Pencil,
        2 => api::PointerDevice::Mouse,
        _ => api::PointerDevice::Finger,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PrimaryPointerSample {
    pub x: f32,
    pub y: f32,
    pub dx: f32,
    pub dy: f32,
    pub buttons: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PrimaryTouchResult {
    pub pointer: Option<PrimaryPointerSample>,
    pub double_tap: bool,
}

#[derive(Debug, Clone, Copy)]
struct PrimaryTouchTrack {
    id: api::TouchId,
    start_x: f32,
    start_y: f32,
    last_x: f32,
    last_y: f32,
    start_ms: u64,
    last_ms: u64,
}

impl PrimaryTouchTrack {
    fn new(id: api::TouchId, x: f32, y: f32, ts_ns: u64) -> Self {
        let ms = ts_ns / 1_000_000;
        Self { id, start_x: x, start_y: y, last_x: x, last_y: y, start_ms: ms, last_ms: ms }
    }
}

#[derive(Debug, Clone, Copy)]
struct PrimaryTapRecord {
    ts_ms: u64,
    x: f32,
    y: f32,
}

#[derive(Debug, Clone, Default)]
pub struct PrimaryTouchTracker {
    active: Option<PrimaryTouchTrack>,
    last_tap: Option<PrimaryTapRecord>,
}

impl PrimaryTouchTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.active = None;
        self.last_tap = None;
    }

    pub fn on_touch(&mut self, ev: &api::TouchEvent, ts_ns: u64) -> PrimaryTouchResult {
        let mut result = PrimaryTouchResult::default();
        let event_ts_ns = if ev.timestamp_ns != 0 { ev.timestamp_ns } else { ts_ns };
        let ms = event_ts_ns / 1_000_000;
        match ev.phase {
            api::TouchPhase::Start => {
                if self.active.is_none() {
                    self.active = Some(PrimaryTouchTrack::new(ev.id, ev.x, ev.y, event_ts_ns));
                    result.pointer = Some(PrimaryPointerSample {
                        x: ev.x,
                        y: ev.y,
                        dx: 0.0,
                        dy: 0.0,
                        buttons: 1,
                    });
                }
            }
            api::TouchPhase::Move => {
                if let Some(mut track) = self.active {
                    if track.id == ev.id {
                        let dx = ev.x - track.last_x;
                        let dy = ev.y - track.last_y;
                        track.last_x = ev.x;
                        track.last_y = ev.y;
                        track.last_ms = ms;
                        result.pointer =
                            Some(PrimaryPointerSample { x: ev.x, y: ev.y, dx, dy, buttons: 1 });
                        self.active = Some(track);
                    }
                }
            }
            api::TouchPhase::End | api::TouchPhase::Cancel => {
                if let Some(track) = self.active {
                    if track.id == ev.id {
                        let dx = ev.x - track.last_x;
                        let dy = ev.y - track.last_y;
                        result.pointer =
                            Some(PrimaryPointerSample { x: ev.x, y: ev.y, dx, dy, buttons: 0 });
                        let total_dx = ev.x - track.start_x;
                        let total_dy = ev.y - track.start_y;
                        let moved_sq = total_dx * total_dx + total_dy * total_dy;
                        let dur_ms = ms.saturating_sub(track.start_ms);
                        if dur_ms <= 300 && moved_sq <= 36.0 {
                            let tapped = PrimaryTapRecord { ts_ms: ms, x: ev.x, y: ev.y };
                            if let Some(prev) = self.last_tap {
                                let dt = tapped.ts_ms.saturating_sub(prev.ts_ms);
                                let dx = tapped.x - prev.x;
                                let dy = tapped.y - prev.y;
                                if dt <= 360 && (dx * dx + dy * dy) <= 144.0 {
                                    result.double_tap = true;
                                }
                            }
                            self.last_tap = Some(tapped);
                        }
                        self.active = None;
                    }
                }
                if matches!(ev.phase, api::TouchPhase::Cancel) {
                    self.active = None;
                }
            }
        }
        result
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrackState {
    Pending,
    LongFired,
    Panning,
}

#[derive(Debug, Clone, Copy)]
struct Track {
    start_x: f32,
    start_y: f32,
    last_x: f32,
    last_y: f32,
    start_ms: u64,
    /// When the touch began on the caller's clock, which `on_time` reads.
    began_ms: u64,
    state: TrackState,
    target: TouchTarget,
    second_tap: bool,
    velocity: VelocityTracker,
}

impl Track
{
   fn moved_to(&self, x: f32, y: f32) -> f32
   {
      (x - self.start_x).hypot(y - self.start_y)
   }

   fn holds_until(&self) -> Option<u64>
   {
      self.target.hold_ms.filter(|_| self.state == TrackState::Pending)
         .map(|hold_ms| self.began_ms.saturating_add(hold_ms))
   }

   fn held_by(&self, t_ms: u64) -> bool
   {
      self.target.hold_ms.is_some_and(|hold_ms| t_ms.saturating_sub(self.start_ms) >= hold_ms)
   }
}

const VELOCITY_SAMPLE_CAP: usize = 8;
const VELOCITY_WINDOW_NS: u64 = 100_000_000;
const MIN_VELOCITY_SPAN_NS: u64 = 8_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct VelocitySample
{
   timestamp_ns: u64,
   x: f32,
   y: f32,
}

/// Measures how fast a finger moved over the last tenth of a second. A finger that rested
/// before it lifted has no speed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VelocityTracker
{
   samples: [VelocitySample; VELOCITY_SAMPLE_CAP],
   head: usize,
   len: usize,
}

impl VelocityTracker
{
   pub fn reset(&mut self)
   {
      self.head = 0;
      self.len = 0;
   }

   pub fn record(&mut self, timestamp_ns: u64, x: f32, y: f32)
   {
      if !x.is_finite() || !y.is_finite()
      {
         return;
      }
      let sample = VelocitySample { timestamp_ns, x, y };
      if self.len > 0
      {
         let latest = (self.head + VELOCITY_SAMPLE_CAP - 1) % VELOCITY_SAMPLE_CAP;
         if timestamp_ns < self.samples[latest].timestamp_ns
         {
            return;
         }
         if timestamp_ns == self.samples[latest].timestamp_ns
         {
            self.samples[latest] = sample;
            return;
         }
      }
      self.samples[self.head] = sample;
      self.head = (self.head + 1) % VELOCITY_SAMPLE_CAP;
      self.len = (self.len + 1).min(VELOCITY_SAMPLE_CAP);
   }

   /// The time and place of the last sample.
   #[must_use]
   pub fn latest(&self) -> Option<(u64, f32, f32)>
   {
      (self.len > 0).then(|| {
         let sample = self.samples[(self.head + VELOCITY_SAMPLE_CAP - 1) % VELOCITY_SAMPLE_CAP];
         (sample.timestamp_ns, sample.x, sample.y)
      })
   }

   /// Points per second of a finger that lifts at this time and place.
   #[must_use]
   pub fn release(&self, timestamp_ns: u64, x: f32, y: f32) -> (f64, f64)
   {
      if !x.is_finite() || !y.is_finite()
      {
         return (0.0, 0.0);
      }
      let cutoff_ns = timestamp_ns.saturating_sub(VELOCITY_WINDOW_NS);
      let oldest = (0..self.len)
         .map(|offset| self.samples[(self.head + VELOCITY_SAMPLE_CAP - self.len + offset) % VELOCITY_SAMPLE_CAP])
         .find(|sample| sample.timestamp_ns >= cutoff_ns && sample.timestamp_ns < timestamp_ns);
      let Some(oldest) = oldest else
      {
         return (0.0, 0.0);
      };
      let elapsed_ns = timestamp_ns - oldest.timestamp_ns;
      if elapsed_ns < MIN_VELOCITY_SPAN_NS
      {
         return (0.0, 0.0);
      }
      let per_second = 1_000_000_000.0 / elapsed_ns as f64;
      (f64::from(x - oldest.x) * per_second, f64::from(y - oldest.y) * per_second)
   }
}

#[derive(Debug, Clone, Copy)]
struct TapMemory {
    x: f32,
    y: f32,
    time_ms: u64,
}

#[derive(Debug, Clone, Copy)]
struct GestureTrackSlot {
    id: api::TouchId,
    track: Track,
}

#[derive(Debug, Clone, Copy)]
struct SurfaceTouch {
    id: api::TouchId,
    x: f32,
    y: f32,
}

#[derive(Debug, Clone, Copy, Default)]
struct TouchSurfaceFrame {
    count: u8,
    x: f32,
    y: f32,
    distance: f32,
}

const INLINE_TOUCH_CAP: usize = 4;

/// Tracks raw touch contacts and emits pan/pinch deltas for a continuous surface.
#[derive(Clone, Debug, Default)]
pub struct TouchSurfaceRecognizer {
    touches: [Option<SurfaceTouch>; INLINE_TOUCH_CAP],
    overflow: alloc::vec::Vec<SurfaceTouch>,
    gesture_start: Option<TouchSurfaceFrame>,
}

impl TouchSurfaceRecognizer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_count(&self) -> usize {
        let inline = self.touches.iter().filter(|touch| touch.is_some()).count();
        inline + self.overflow.len()
    }

    pub fn reset(&mut self) {
        for touch in &mut self.touches {
            *touch = None;
        }
        self.overflow.clear();
        self.gesture_start = None;
    }

    pub fn on_touch(&mut self, ev: &api::TouchEvent) -> alloc::vec::Vec<TouchSurfaceEvent> {
        let mut out = alloc::vec::Vec::new();
        let coordinates_valid = ev.x.is_finite() && ev.y.is_finite();
        if !coordinates_valid
            && !matches!(ev.phase, api::TouchPhase::End | api::TouchPhase::Cancel)
        {
            return out;
        }

        let before = self.frame();
        match ev.phase {
            api::TouchPhase::Start => {
                self.upsert_touch(SurfaceTouch { id: ev.id, x: ev.x, y: ev.y });
            }
            api::TouchPhase::Move => {
                if let Some(touch) = self.touch_mut(ev.id) {
                    touch.x = ev.x;
                    touch.y = ev.y;
                }
            }
            api::TouchPhase::End | api::TouchPhase::Cancel => {
                let _ = self.remove_touch(ev.id);
            }
        }

        let after = self.frame();
        if before.count != after.count {
            self.gesture_start =
                if after.count == 2 && after.distance > 1.0 { Some(after) } else { None };
            out.push(TouchSurfaceEvent::ActiveTouchesChanged {
                touch_count: after.count,
                x: after.x,
                y: after.y,
            });
        }
        if !coordinates_valid || !matches!(ev.phase, api::TouchPhase::Move) {
            return out;
        }

        match (before.count, after.count) {
            (1, 1) => out.push(TouchSurfaceEvent::Pan {
                touch_count: 1,
                x: after.x,
                y: after.y,
                dx: after.x - before.x,
                dy: after.y - before.y,
            }),
            (2, 2) => {
                if before.distance > 1.0 && after.distance > 1.0 {
                    let scale_delta = after.distance / before.distance;
                    let gesture_start_distance = self
                        .gesture_start
                        .filter(|start| start.count == 2 && start.distance > 1.0)
                        .map(|start| start.distance)
                        .unwrap_or(before.distance);
                    let gesture_scale = after.distance / gesture_start_distance;
                    out.push(TouchSurfaceEvent::Pinch {
                        x: after.x,
                        y: after.y,
                        scale_delta,
                        log2_scale_delta: scale_delta.log2(),
                        gesture_scale,
                        log2_gesture_scale: gesture_scale.log2(),
                    });
                }
                out.push(TouchSurfaceEvent::Pan {
                    touch_count: 2,
                    x: after.x,
                    y: after.y,
                    dx: after.x - before.x,
                    dy: after.y - before.y,
                });
            }
            _ => {}
        }
        out
    }

    fn frame(&self) -> TouchSurfaceFrame {
        let mut first: Option<SurfaceTouch> = None;
        let mut second: Option<SurfaceTouch> = None;
        for touch in self.touches.iter().copied().flatten() {
            select_surface_touch(touch, &mut first, &mut second);
        }
        for touch in self.overflow.iter().copied() {
            select_surface_touch(touch, &mut first, &mut second);
        }
        match (first, second) {
            (None, _) => TouchSurfaceFrame::default(),
            (Some(first), None) => {
                TouchSurfaceFrame { count: 1, x: first.x, y: first.y, distance: 0.0 }
            }
            (Some(first), Some(second)) => {
                let x = (first.x + second.x) * 0.5;
                let y = (first.y + second.y) * 0.5;
                let dx = second.x - first.x;
                let dy = second.y - first.y;
                TouchSurfaceFrame { count: 2, x, y, distance: (dx * dx + dy * dy).sqrt() }
            }
        }
    }

    fn upsert_touch(&mut self, next: SurfaceTouch) {
        if let Some(touch) = self.touch_mut(next.id) {
            *touch = next;
            return;
        }

        for slot in &mut self.touches {
            if slot.is_none() {
                *slot = Some(next);
                return;
            }
        }

        self.overflow.push(next);
    }

    fn touch_mut(&mut self, id: api::TouchId) -> Option<&mut SurfaceTouch> {
        for touch in self.touches.iter_mut().flatten() {
            if touch.id == id {
                return Some(touch);
            }
        }
        self.overflow.iter_mut().find(|touch| touch.id == id)
    }

    fn remove_touch(&mut self, id: api::TouchId) -> bool {
        for slot in &mut self.touches {
            if slot.as_ref().is_some_and(|touch| touch.id == id) {
                *slot = None;
                return true;
            }
        }

        if let Some(index) = self.overflow.iter().position(|touch| touch.id == id) {
            self.overflow.swap_remove(index);
            return true;
        }

        false
    }
}

fn select_surface_touch(
    touch: SurfaceTouch,
    first: &mut Option<SurfaceTouch>,
    second: &mut Option<SurfaceTouch>,
) {
    match *first {
        None => *first = Some(touch),
        Some(current) if touch.id.0 < current.id.0 => {
            *second = *first;
            *first = Some(touch);
        }
        _ => match *second {
            None => *second = Some(touch),
            Some(current) if touch.id.0 < current.id.0 => *second = Some(touch),
            _ => {}
        },
    }
}

/// Stateful recognizer for touch gestures.
pub struct GestureRecognizer {
    cfg: GestureConfig,
    tracks: [Option<GestureTrackSlot>; INLINE_TOUCH_CAP],
    overflow: alloc::vec::Vec<GestureTrackSlot>,
    last_tap: Option<TapMemory>,
}

impl GestureRecognizer {
    pub fn new(cfg: GestureConfig) -> Self {
        Self {
            cfg,
            tracks: [None; INLINE_TOUCH_CAP],
            overflow: alloc::vec::Vec::new(),
            last_tap: None,
        }
    }
    pub fn with_defaults() -> Self {
        Self::new(GestureConfig::default())
    }

    /// Feed a touch event with a monotonic timestamp in milliseconds.
    /// Returns zero or more gesture events (e.g., PanMove can coalesce multiple outputs).
    /// A new touch can be dragged and held until the caller answers with `set_target`.
    pub fn on_touch(&mut self, ev: &api::TouchEvent, t_ms: u64) -> alloc::vec::Vec<GestureEvent> {
        let mut out = alloc::vec::Vec::new();
        self.on_touch_into(ev, t_ms, &mut out);
        out
    }

   /// Says what lies under a touch that just began.
   pub fn set_target(&mut self, id: api::TouchId, target: TouchTarget)
   {
      if let Some(track) = self.track_mut(id).filter(|track| track.state == TrackState::Pending)
      {
         // The second tap of a double tap belongs to what the first one tapped.
         let hold_ms = target.hold_ms.filter(|_| target.presses && !track.second_tap);
         track.target = TouchTarget { hold_ms, ..target };
      }
   }

   /// When a finger that stays still will have held for long enough, on the caller's clock.
   #[must_use]
   pub fn next_hold_ms(&self) -> Option<u64>
   {
      self.tracks.iter().flatten().chain(&self.overflow).filter_map(|slot| slot.track.holds_until()).min()
   }

   /// Reports the holds that are due. A still finger sends no events of its own, so the
   /// caller must come here by the time `next_hold_ms` names.
   pub fn on_time(&mut self, now_ms: u64) -> alloc::vec::Vec<GestureEvent>
   {
      let mut out = alloc::vec::Vec::new();
      for slot in self.tracks.iter_mut().flatten().chain(&mut self.overflow)
      {
         if slot.track.holds_until().is_some_and(|due_ms| now_ms >= due_ms)
         {
            slot.track.state = TrackState::LongFired;
            out.push(GestureEvent::LongPress { id: slot.id, x: slot.track.start_x, y: slot.track.start_y });
         }
      }
      out
   }

    pub fn on_touch_with_feedback(
        &mut self,
        ev: &api::TouchEvent,
        t_ms: u64,
    ) -> alloc::vec::Vec<GestureOutcome> {
        let mut out = alloc::vec::Vec::new();
        self.on_touch_into(ev, t_ms, &mut out);
        out
    }

    fn on_touch_into<S: GestureSink>(&mut self, ev: &api::TouchEvent, now_ms: u64, out: &mut S) {
        let t_ns = if ev.timestamp_ns != 0 { ev.timestamp_ns } else { now_ms.saturating_mul(1_000_000) };
        let t_ms = t_ns / 1_000_000;
        match ev.phase {
            api::TouchPhase::Start => {
                let second_tap = self.last_tap.take().is_some_and(|prev| {
                    t_ms.saturating_sub(prev.time_ms) <= self.cfg.double_tap_max_ms
                        && (ev.x - prev.x).hypot(ev.y - prev.y) <= self.cfg.double_tap_max_move
                });
                let mut velocity = VelocityTracker::default();
                velocity.record(t_ns, ev.x, ev.y);
                self.upsert_track(ev.id, Track {
                    start_x: ev.x,
                    start_y: ev.y,
                    last_x: ev.x,
                    last_y: ev.y,
                    start_ms: t_ms,
                    began_ms: now_ms,
                    state: TrackState::Pending,
                    target: TouchTarget {
                        hold_ms: Some(self.cfg.long_ms).filter(|_| !second_tap),
                        drags: true,
                        presses: true,
                    },
                    second_tap,
                    velocity,
                });
            }
            api::TouchPhase::Move => {
                let cfg = self.cfg;
                if let Some(tr) = self.track_mut(ev.id) {
                    let dx = ev.x - tr.last_x;
                    let dy = ev.y - tr.last_y;
                    let moved = tr.moved_to(ev.x, ev.y);
                    let slide = if tr.state == TrackState::Pending && !tr.target.drags {
                        cfg.tap_max_move
                    } else {
                        cfg.pan_min_move
                    };
                    tr.velocity.record(t_ns, ev.x, ev.y);
                    match tr.state {
                        TrackState::Pending | TrackState::LongFired if moved >= slide => {
                            tr.state = TrackState::Panning;
                            out.push_gesture(GestureEvent::PanStart {
                                id: ev.id,
                                x: ev.x,
                                y: ev.y,
                            });
                        }
                        // Sliding this far is no longer holding still, though it may still be a press.
                        TrackState::Pending if moved >= cfg.pan_min_move => tr.target.hold_ms = None,
                        TrackState::Pending if tr.held_by(t_ms) => {
                            tr.state = TrackState::LongFired;
                            out.push_gesture(GestureEvent::LongPress {
                                id: ev.id,
                                x: tr.start_x,
                                y: tr.start_y,
                            });
                        }
                        TrackState::Panning => {
                            out.push_gesture(GestureEvent::PanMove {
                                id: ev.id,
                                x: ev.x,
                                y: ev.y,
                                dx,
                                dy,
                            });
                        }
                        TrackState::Pending | TrackState::LongFired => {}
                    }
                    tr.last_x = ev.x;
                    tr.last_y = ev.y;
                }
            }
            api::TouchPhase::End => {
                if let Some(tr) = self.remove_track(ev.id) {
                    let (id, x, y) = (ev.id, tr.start_x, tr.start_y);
                    let moved = tr.moved_to(ev.x, ev.y);
                    let slide = if tr.target.drags { self.cfg.pan_min_move } else { self.cfg.tap_max_move };
                    match tr.state {
                        TrackState::Panning => {
                            let (vx, vy) = tr.velocity.release(t_ns, ev.x, ev.y);
                            out.push_gesture(GestureEvent::PanEnd {
                                id,
                                x: ev.x,
                                y: ev.y,
                                vx: vx as f32,
                                vy: vy as f32,
                            });
                        }
                        TrackState::Pending if tr.target.presses && moved < slide => {
                            if tr.held_by(t_ms) && moved < self.cfg.pan_min_move {
                                // The finger left before the caller's timer came.
                                out.push_gesture(GestureEvent::LongPress { id, x, y });
                            } else if tr.second_tap {
                                out.push_gesture(GestureEvent::DoubleTap { id, x, y });
                            } else {
                                self.last_tap = Some(TapMemory { x, y, time_ms: t_ms });
                                out.push_gesture(GestureEvent::Tap { id, x, y });
                            }
                        }
                        TrackState::Pending | TrackState::LongFired => {}
                    }
                }
            }
            api::TouchPhase::Cancel => {
                if self.remove_track(ev.id).is_some() {
                    out.push_gesture(GestureEvent::Cancel { id: ev.id });
                }
                self.last_tap = None;
            }
        }
    }

    fn upsert_track(&mut self, id: api::TouchId, track: Track) {
        if let Some(existing) = self.track_mut(id) {
            *existing = track;
            return;
        }

        for slot in &mut self.tracks {
            if slot.is_none() {
                *slot = Some(GestureTrackSlot { id, track });
                return;
            }
        }

        self.overflow.push(GestureTrackSlot { id, track });
    }

    fn track_mut(&mut self, id: api::TouchId) -> Option<&mut Track> {
        for entry in self.tracks.iter_mut().flatten() {
            if entry.id == id {
                return Some(&mut entry.track);
            }
        }
        self.overflow.iter_mut().find(|entry| entry.id == id).map(|entry| &mut entry.track)
    }

    fn remove_track(&mut self, id: api::TouchId) -> Option<Track> {
        for slot in &mut self.tracks {
            if slot.as_ref().is_some_and(|entry| entry.id == id) {
                return slot.take().map(|entry| entry.track);
            }
        }

        self.overflow
            .iter()
            .position(|entry| entry.id == id)
            .map(|index| self.overflow.swap_remove(index).track)
    }
}

extern crate alloc;

trait GestureSink {
    fn push_gesture(&mut self, event: GestureEvent);
}

impl GestureSink for alloc::vec::Vec<GestureEvent> {
    #[inline]
    fn push_gesture(&mut self, event: GestureEvent) {
        self.push(event);
    }
}

impl GestureSink for alloc::vec::Vec<GestureOutcome> {
    #[inline]
    fn push_gesture(&mut self, event: GestureEvent) {
        self.push(GestureOutcome { haptic: default_haptic(&event), event });
    }
}

fn default_haptic(event: &GestureEvent) -> Option<api::HapticPattern> {
    match event {
        GestureEvent::Tap { .. } => Some(api::HapticPattern::Selection),
        GestureEvent::DoubleTap { .. } => Some(api::HapticPattern::ImpactLight),
        GestureEvent::LongPress { .. } => Some(api::HapticPattern::ImpactMedium),
        GestureEvent::PanStart { .. } | GestureEvent::PanEnd { .. } => {
            Some(api::HapticPattern::Selection)
        }
        _ => None,
    }
}

// ===== Scroll accumulator (pure CPU helper) =====

/// Scroll phase to model platform semantics (e.g., macOS momentum).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollPhase {
    Began,
    Changed,
    Momentum,
    Ended,
}

/// Accumulates high-frequency scroll deltas within a tick, with simple momentum handling.
#[derive(Debug, Default)]
pub struct ScrollAccumulator {
    sum_x: f32,
    sum_y: f32,
    in_momentum: bool,
}

impl ScrollAccumulator {
    pub fn push(&mut self, dx: f32, dy: f32, phase: ScrollPhase) {
        match phase {
            ScrollPhase::Began => {
                self.in_momentum = false;
                self.sum_x += dx;
                self.sum_y += dy;
            }
            ScrollPhase::Changed => {
                self.sum_x += dx;
                self.sum_y += dy;
            }
            ScrollPhase::Momentum => {
                self.in_momentum = true;
                self.sum_x += dx;
                self.sum_y += dy;
            }
            ScrollPhase::Ended => { /* End of gesture; flushing handled by take() */ }
        }
    }

    /// Returns the accumulated delta and resets the accumulator for the next tick.
    pub fn take(&mut self) -> (f32, f32) {
        let out = (self.sum_x, self.sum_y);
        self.sum_x = 0.0;
        self.sum_y = 0.0;
        out
    }

    /// Returns true if the last observed phase indicated momentum.
    pub fn momentum(&self) -> bool {
        self.in_momentum
    }
}
