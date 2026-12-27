//! The position of a scrolling area: dragged by a finger, gliding on after a flick,
//! bouncing at its ends and coming to rest.

const DECELERATION_PER_MS: f64 = 0.998;
/// A glide covers this many points for each point per second it loses.
const GLIDE_POINTS_PER_SPEED: f64 = 1.0 / (1_000.0 * (1.0 - DECELERATION_PER_MS));
const MAX_RELEASE_SPEED: f64 = 8_000.0;
const SETTLE_SPEED: f64 = 5.0;
/// How much of a finger's way past an end the content follows at first.
const RUBBER_BAND: f32 = 0.55;
/// How fast the content returns to an end, per second, without passing it.
const SPRING_RATE: f64 = 10.0;
const SPRING_REST_POINTS: f64 = 0.5;
const SPRING_REST_SPEED: f64 = 20.0;

/// A flick that loses speed as iPhone lists do, whatever the frame rate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Glide
{
   from: f64,
   velocity: f64,
}

impl Glide
{
   /// A glide from a position at the speed of the finger that left, or None if it was too slow.
   pub(crate) fn new(from: f64, points_per_second: f64) -> Option<Self>
   {
      let velocity = if points_per_second.is_finite()
      {
         points_per_second.clamp(-MAX_RELEASE_SPEED, MAX_RELEASE_SPEED)
      }
      else
      {
         0.0
      };
      (velocity.abs() > SETTLE_SPEED).then_some(Self { from, velocity })
   }

   pub(crate) fn velocity(&self) -> f64
   {
      self.velocity
   }

   /// Where it comes to rest with nothing in its way.
   fn rest(&self) -> f64
   {
      self.from + (self.velocity - SETTLE_SPEED.copysign(self.velocity)) * GLIDE_POINTS_PER_SPEED
   }

   /// The glide that is left after this time, or where it came to rest.
   pub(crate) fn after(&self, elapsed_ms: f64) -> Result<Self, f64>
   {
      let velocity = self.velocity * DECELERATION_PER_MS.powf(elapsed_ms);
      if velocity.abs() <= SETTLE_SPEED
      {
         return Err(self.rest());
      }
      Ok(Self { from: self.from + (self.velocity - velocity) * GLIDE_POINTS_PER_SPEED, velocity })
   }

   pub(crate) fn position(&self) -> f64
   {
      self.from
   }

   /// How long it takes to a place on its way.
   fn ms_to(&self, position: f64) -> f64
   {
      let velocity = self.velocity - (position - self.from) / GLIDE_POINTS_PER_SPEED;
      (velocity / self.velocity).ln() / DECELERATION_PER_MS.ln()
   }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Motion
{
   #[default]
   Rest,
   /// How far the finger has pulled the content, which follows less past an end.
   Drag { pulled: f32 },
   Glide { glide: Glide, started_ms: f64, stop: Option<f32> },
   Spring { to: f32, from: f64, velocity: f64, started_ms: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollState
{
   offset: f32,
   content_extent: f32,
   viewport_extent: f32,
   bounces: bool,
   motion: Motion,
}

impl ScrollState
{
   #[must_use]
   pub fn new(content_extent: f32, viewport_extent: f32) -> Self
   {
      Self
      {
         offset: 0.0,
         content_extent: sanitize_extent(content_extent),
         viewport_extent: sanitize_extent(viewport_extent),
         bounces: true,
         motion: Motion::Rest,
      }
   }

   /// For an area that stops dead at its ends.
   #[must_use]
   pub fn without_bounce(mut self) -> Self
   {
      self.bounces = false;
      self
   }

   /// An area at rest stays within its ends. One that moves finds them by itself.
   pub fn update_extents(&mut self, content_extent: f32, viewport_extent: f32)
   {
      self.content_extent = sanitize_extent(content_extent);
      self.viewport_extent = sanitize_extent(viewport_extent);
      let max = self.max_offset();
      match &mut self.motion
      {
         Motion::Rest => self.offset = self.offset.clamp(0.0, max),
         Motion::Drag { pulled } if !self.bounces =>
         {
            self.offset = self.offset.clamp(0.0, max);
            *pulled = self.offset;
         }
         Motion::Glide { .. } if !self.bounces && self.offset > max => self.stop(),
         Motion::Spring { to, .. } => *to = to.clamp(0.0, max),
         Motion::Drag { .. } | Motion::Glide { .. } => {}
      }
   }

   /// Jumps to an offset and ends any motion.
   pub fn set_offset(&mut self, value: f32) -> f32
   {
      let normalized = if value.is_finite() { value } else { 0.0 };
      self.motion = Motion::Rest;
      self.offset = normalized.clamp(0.0, self.max_offset());
      self.offset
   }

   pub fn scroll_by(&mut self, delta: f32) -> f32
   {
      let normalized = if delta.is_finite() { delta } else { 0.0 };
      self.set_offset(self.offset + normalized)
   }

   /// Ends any motion where it is, or at the nearest end.
   pub fn stop(&mut self)
   {
      self.set_offset(self.offset);
   }

   /// A finger takes hold of the content, which stops wherever it is.
   pub fn begin_drag(&mut self)
   {
      let edge = self.offset.clamp(0.0, self.max_offset());
      self.motion = Motion::Drag { pulled: edge + self.pull_for(self.offset - edge) };
   }

   #[must_use]
   pub fn is_dragging(&self) -> bool
   {
      matches!(self.motion, Motion::Drag { .. })
   }

   /// Follows the finger by this much, and less and less past an end.
   pub fn drag_by(&mut self, delta: f32) -> f32
   {
      let max = self.max_offset();
      let Motion::Drag { pulled } = &mut self.motion else
      {
         return self.offset;
      };
      *pulled += if delta.is_finite() { delta } else { 0.0 };
      let pulled = *pulled;
      let edge = pulled.clamp(0.0, max);
      if self.bounces
      {
         self.offset = edge + self.give_for(pulled - edge);
      }
      else
      {
         self.offset = edge;
         self.motion = Motion::Drag { pulled: edge };
      }
      self.offset
   }

   /// The finger leaves at this speed, in points per second of the offset.
   pub fn release(&mut self, velocity: f32, now_ms: u64)
   {
      self.release_onto(velocity, now_ms, |rest| rest);
   }

   /// Like `release`, but `stop_for` picks where to stop from where the glide would end.
   pub fn release_onto(&mut self, velocity: f32, now_ms: u64, stop_for: impl Fn(f32) -> f32)
   {
      let (started_ms, from, max) = (now_ms as f64, f64::from(self.offset), self.max_offset());
      let velocity = if velocity.is_finite()
      {
         f64::from(velocity).clamp(-MAX_RELEASE_SPEED, MAX_RELEASE_SPEED)
      }
      else
      {
         0.0
      };
      self.motion = Motion::Rest;
      let edge = self.offset.clamp(0.0, max);
      let past = f64::from(self.offset - edge);
      // Past an end the content springs back, unless a flick carries it in anyway.
      if past != 0.0 && -velocity * past.signum() <= SPRING_RATE * past.abs()
      {
         let give = 1.0 - (past.abs() / f64::from(self.viewport_extent.max(1.0))).min(1.0);
         self.spring_to(edge, velocity * f64::from(RUBBER_BAND) * give * give, started_ms);
         return;
      }
      let glide = Glide::new(from, velocity);
      let rest = glide.map_or(self.offset, |glide| glide.rest() as f32);
      let stop = stop_for(rest.clamp(0.0, max)).clamp(0.0, max);
      if stop == rest
      {
         self.motion = glide.map_or(Motion::Rest, |glide| Motion::Glide { glide, started_ms, stop: None });
         return;
      }
      let Some(glide) = glide else
      {
         self.spring_to(stop, 0.0, started_ms);
         return;
      };
      // A flick past an end keeps its speed for the bounce. Any other one gets the speed that
      // ends at the stop, unless that is hardly on its way.
      let way = f64::from(stop) - from;
      let speed = way / GLIDE_POINTS_PER_SPEED + SETTLE_SPEED.copysign(way);
      let fitted = if (0.0..=max).contains(&rest)
      {
         Glide::new(from, speed).filter(|_| (0.5..=2.0).contains(&(speed / glide.velocity())))
      }
      else
      {
         Some(glide)
      };
      match fitted
      {
         Some(glide) =>
         {
            // A page may arrive before the flick reaches the old end.
            // Only a fitted row destination is independent of the extents.
            let stop = (0.0..=max).contains(&rest).then_some(stop);
            self.motion = Motion::Glide { glide, started_ms, stop };
         }
         None => self.spring_to(stop, glide.velocity(), started_ms),
      }
   }

   /// Moves on to this time. True while there is more to come.
   pub fn advance(&mut self, now_ms: u64) -> bool
   {
      let now_ms = now_ms as f64;
      let max = f64::from(self.max_offset());
      if let Motion::Glide { glide, started_ms, stop } = self.motion
      {
         let reached = glide.after((now_ms - started_ms).max(0.0));
         let position = reached.map_or_else(|rest| rest, |left| left.position());
         let edge = if glide.velocity() < 0.0 { 0.0 } else { max };
         if (position - edge) * glide.velocity() > 0.0
         {
            self.offset = edge as f32;
            self.motion = Motion::Rest;
            let crossed_ms = glide.ms_to(edge).max(0.0);
            if self.bounces
            {
               if let Ok(left) = glide.after(crossed_ms)
               {
                  self.spring_to(edge as f32, left.velocity(), started_ms + crossed_ms);
               }
            }
         }
         else
         {
            self.offset = position as f32;
            if reached.is_err()
            {
               self.spring_to(stop.unwrap_or(self.offset).clamp(0.0, max as f32), 0.0, now_ms);
            }
         }
      }
      if let Motion::Spring { to, from, velocity, started_ms } = self.motion
      {
         let elapsed = (now_ms - started_ms).max(0.0) / 1_000.0;
         let climb = velocity + SPRING_RATE * from;
         let decay = (-SPRING_RATE * elapsed).exp();
         let left = (from + climb * elapsed) * decay;
         let speed = (velocity - SPRING_RATE * climb * elapsed) * decay;
         if left.abs() <= SPRING_REST_POINTS && speed.abs() <= SPRING_REST_SPEED
         {
            self.offset = to;
            self.motion = Motion::Rest;
         }
         else
         {
            self.offset = (f64::from(to) + left) as f32;
         }
      }
      self.is_moving()
   }

   /// Whether it moves by itself. A finger that holds the content brings its own frames.
   #[must_use]
   pub fn is_moving(&self) -> bool
   {
      matches!(self.motion, Motion::Glide { .. } | Motion::Spring { .. })
   }

   #[must_use]
   pub fn offset(&self) -> f32
   {
      self.offset
   }

   #[must_use]
   pub fn max_offset(&self) -> f32
   {
      (self.content_extent - self.viewport_extent).max(0.0)
   }

   #[must_use]
   pub fn progress(&self) -> f32
   {
      let max = self.max_offset();
      if max <= f32::EPSILON
      {
         return 0.0;
      }
      (self.offset / max).clamp(0.0, 1.0)
   }

   fn spring_to(&mut self, to: f32, velocity: f64, started_ms: f64)
   {
      self.motion = Motion::Spring { to, from: f64::from(self.offset - to), velocity, started_ms };
   }

   /// How far the content gives when it is pulled this far past an end.
   fn give_for(&self, pull: f32) -> f32
   {
      let room = self.viewport_extent.max(1.0);
      (room * RUBBER_BAND * pull.abs() / (room + RUBBER_BAND * pull.abs())).copysign(pull)
   }

   /// The pull behind this much give.
   fn pull_for(&self, give: f32) -> f32
   {
      let room = self.viewport_extent.max(1.0);
      let share = (give.abs() / room).min(0.95);
      (room * share / (RUBBER_BAND * (1.0 - share))).copysign(give)
   }
}

#[inline]
fn sanitize_extent(value: f32) -> f32
{
   if value.is_finite() && value > 0.0
   {
      value
   }
   else
   {
      0.0
   }
}
