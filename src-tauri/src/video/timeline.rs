//! Where a video picture is in its file: the cue's play order (slices, loops, devamps,
//! see `audio::plan`) laid out on one "play time" axis `p`, in file seconds played.
//!
//! `p` starts at the start of the first pass: a cue loaded to a time starts at
//! `p = lead` (seconds into that pass), exactly like the sound (`audio::source`).

use crate::audio::plan::{Pass, PlanSpec, SegmentPlan};

#[derive(Clone)]
pub struct Timeline {
  spec: PlanSpec,
  /// file length (s), 0 = unknown
  duration: f64,
  /// file position to start from (a "load to time" or a seek), None = from the start
  restart: Option<f64>,
  /// devamps taken, at play time `p` (in order)
  devamps: Vec<(f64, bool)>,
  /// play time at the restart point (a plan edited while it plays: the time goes on), None = its lead
  at: Option<f64>,
  /// the plan, as it stood, of the timeline this one replaced (an edit): a devamp taken there holds
  carry: Option<SegmentPlan>,
}

/// a position in the play order: the current pass and the play time at its start
#[derive(Clone)]
pub struct Cursor {
  plan: SegmentPlan,
  pub pass: Pass,
  /// play time at `pass.start`
  pub acc: f64,
  /// devamps already applied to `plan`
  applied: usize,
}

impl Cursor {
  pub fn end(&self) -> f64 {
    self.acc + (self.pass.end - self.pass.start)
  }
  /// file time of play time `p` (inside this pass)
  pub fn file_time(&self, p: f64) -> f64 {
    self.pass.start + (p - self.acc).max(0.0)
  }
}

impl Timeline {
  pub fn new(spec: PlanSpec, duration: f64, restart: Option<f64>) -> Self {
    Timeline { spec, duration, restart, devamps: Vec::new(), at: None, carry: None }
  }

  /// `spec` going on from play time `p` of this timeline (the plan edited while it plays): the
  /// same place in the same segment (`resume_point`), a devamp taken kept, the play time going
  /// on. Err: `p` is past the end, the play time where this timeline ends
  pub fn replan(&self, spec: PlanSpec, p: f64) -> Result<Timeline, f64> {
    let c = self.locate(p)?;
    let time = spec.build(self.duration).resume_point(&c.plan, c.pass.index, c.file_time(p));
    Ok(Timeline { spec, duration: self.duration, restart: Some(time), devamps: Vec::new(), at: Some(p), carry: Some(c.plan) })
  }

  /// the restart point is at play time `p` (the axis goes on instead of starting over)
  #[cfg(test)]
  pub fn at_play_time(mut self, p: f64) -> Self {
    self.at = Some(p);
    self
  }

  /// cursor at the first pass, and the play time the picture starts at
  pub fn start(&self) -> Option<(Cursor, f64)> {
    let mut plan = self.spec.build(self.duration);
    let (pass, lead) = match self.restart {
      Some(t) if t > self.spec.start_at + 1e-6 => {
        let pass = plan.restart_at(t)?;
        (pass, (t - pass.start).clamp(0.0, (pass.end - pass.start).max(0.0)))
      }
      _ => (plan.next()?, 0.0),
    };
    if let Some(old) = &self.carry {
      plan.carry_devamp(old);
    }
    let acc = self.at.map_or(0.0, |p| p - lead);
    let mut c = Cursor { plan, pass, acc, applied: 0 };
    self.apply_devamps(&mut c);
    Some((c, acc + lead))
  }

  /// bring a cursor up to date with the devamps taken since it was made
  pub fn sync(&self, c: &mut Cursor) {
    self.apply_devamps(c);
  }

  /// devamps that fall in the cursor's pass take effect before it moves on
  fn apply_devamps(&self, c: &mut Cursor) {
    while c.applied < self.devamps.len() && self.devamps[c.applied].0 < c.end() {
      c.plan.devamp(self.devamps[c.applied].1);
      c.applied += 1;
    }
  }

  /// next pass; false at the end of the cue
  pub fn advance(&self, c: &mut Cursor) -> bool {
    self.apply_devamps(c);
    let end = c.end();
    match c.plan.next() {
      Some(p) => {
        c.pass = p;
        c.acc = end;
        self.apply_devamps(c);
        true
      }
      None => false,
    }
  }

  /// the cursor of the pass playing at `p`, or the play time where the cue ends before it
  pub fn locate(&self, p: f64) -> Result<Cursor, f64> {
    let Some((mut c, _)) = self.start() else { return Err(0.0) };
    let mut guard = 0u32;
    while p >= c.end() {
      // a zero-length pass looping forever must not hang the caller
      guard += 1;
      if !self.advance(&mut c) || guard > 1_000_000 {
        return Err(c.end());
      }
    }
    Ok(c)
  }

  /// leave the loop playing at `p`; returns the play time where that pass ends
  pub fn devamp(&mut self, p: f64, whole: bool) -> f64 {
    self.devamps.push((p, whole));
    match self.locate(p) {
      Ok(c) => c.end(),
      Err(end) => end,
    }
  }

  /// total play time from the cursor's point of view (None = loops forever), on the play time
  /// axis (after an edit it does not start at 0: see `at`)
  pub fn total(&self, c: &Cursor) -> Option<f64> {
    let mut c = c.clone();
    self.apply_devamps(&mut c);
    c.plan.total_time().map(|t| t - c.plan.done_time() + c.acc)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::audio::plan::Slice;

  fn spec(end: f64, slices: Vec<Slice>, count: i32) -> PlanSpec {
    PlanSpec { start_at: 0.0, end_at: end, slices, first_slice_play_count: 1, play_count: count }
  }

  #[test]
  fn an_edited_plan_goes_on_from_the_same_play_time() {
    // a loop 0..2 edited at play time 7.5 (file 1.5): the axis goes on from 7.5
    let tl = Timeline::new(spec(2.0, vec![], 0), 4.0, Some(1.5)).at_play_time(7.5);
    let (mut c, p0) = tl.start().unwrap();
    assert!((p0 - 7.5).abs() < 1e-9 && (c.file_time(p0) - 1.5).abs() < 1e-9);
    assert!(tl.advance(&mut c));
    assert!((c.acc - 8.0).abs() < 1e-9 && c.pass.start == 0.0, "the next pass starts at 8.0");
  }

  #[test]
  fn an_edit_keeps_a_devamp() {
    // an endless 10..20 devamped in its third pass (play time 35), then the end moved to 28
    let loops = vec![Slice { time: 10.0, play_count: -1 }, Slice { time: 20.0, play_count: 1 }];
    let mut tl = Timeline::new(spec(30.0, loops.clone(), 1), 30.0, None);
    tl.devamp(35.0, false);
    let tl = tl.replan(spec(28.0, loops, 1), 36.0).ok().unwrap();
    let (c, p0) = tl.start().unwrap();
    assert!((p0 - 36.0).abs() < 1e-9 && c.pass.index == 1);
    assert_eq!(tl.total(&c), Some(48.0), "the loop ends with this pass, then 20..28");
    assert_eq!(tl.locate(45.0).ok().unwrap().pass.index, 2);
  }

  #[test]
  fn walks_loops_on_one_axis() {
    let tl = Timeline::new(spec(30.0, vec![Slice { time: 10.0, play_count: 3 }], 1), 30.0, None);
    // 0-10, then 10-30 three times
    let c = tl.locate(5.0).ok().unwrap();
    assert_eq!((c.pass.index, c.acc), (0, 0.0));
    let c = tl.locate(35.0).ok().unwrap();
    assert_eq!((c.pass.index, c.acc), (1, 30.0));
    assert!((c.file_time(35.0) - 15.0).abs() < 1e-9);
    assert_eq!(tl.locate(70.0).err(), Some(70.0));
    let (c, _) = tl.start().unwrap();
    assert_eq!(tl.total(&c), Some(70.0));
  }

  #[test]
  fn starts_at_a_loaded_time() {
    let tl = Timeline::new(spec(30.0, vec![Slice { time: 10.0, play_count: 2 }], 1), 30.0, Some(12.0));
    let (c, lead) = tl.start().unwrap();
    assert_eq!(c.pass.index, 1);
    assert!((lead - 2.0).abs() < 1e-9);
    assert_eq!(tl.total(&c), Some(40.0));
  }

  #[test]
  fn devamp_ends_the_loop_after_the_current_pass() {
    let mut tl = Timeline::new(spec(30.0, vec![Slice { time: 10.0, play_count: -1 }, Slice { time: 20.0, play_count: 1 }], 1), 30.0, None);
    let (c, _) = tl.start().unwrap();
    assert_eq!(tl.total(&c), None);
    // in the third pass of the endless slice (10-20): 10 + 2×10 + 5
    let end = tl.devamp(35.0, false);
    assert_eq!(end, 40.0);
    let c = tl.locate(45.0).ok().unwrap();
    assert_eq!(c.pass.index, 2);
    assert_eq!(tl.locate(50.0).err(), Some(50.0));
    let c = tl.locate(35.0).ok().unwrap();
    assert_eq!(tl.total(&c), Some(50.0));
  }
}
