//! Play order of a media cue with slices and loops: the Rust twin of
//! `src/engine/segments.ts` (same rules, same tests).
//! The file range [start, end] is split by slice markers; each slice has a play count
//! (0 = skip, -1 = infinite, n) and the whole cue has a play count too.

use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
  pub start: f64,
  pub end: f64,
  /// 0 skip · -1 infinite · n times
  pub count: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pass {
  pub index: usize,
  pub start: f64,
  pub end: f64,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Slice {
  pub time: f64,
  pub play_count: i32,
}

/// what the UI sends to describe a cue's range and loops
#[derive(Clone, Debug, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct PlanSpec {
  pub start_at: f64,
  /// 0 = file end
  pub end_at: f64,
  #[serde(default)]
  pub slices: Vec<Slice>,
  #[serde(default = "one")]
  pub first_slice_play_count: i32,
  /// 1 once · n times · 0 infinite
  #[serde(default = "one")]
  pub play_count: i32,
}

fn one() -> i32 {
  1
}

impl PlanSpec {
  /// one pass from `start` to `end` (also the plan of voices with no file: LTC, inputs)
  pub fn plain(start: f64, end: f64) -> Self {
    PlanSpec { start_at: start, end_at: end, slices: vec![], first_slice_play_count: 1, play_count: 1 }
  }

  /// cue end in the file, given the file length (0 = unknown)
  pub fn end(&self, file_duration: f64) -> f64 {
    if self.end_at > 0.0 {
      if file_duration > 0.0 {
        self.end_at.min(file_duration)
      } else {
        self.end_at
      }
    } else {
      file_duration
    }
  }

  pub fn build(&self, file_duration: f64) -> SegmentPlan {
    SegmentPlan::new(build_segments(self.start_at, self.end(file_duration), &self.slices, self.first_slice_play_count), self.play_count)
  }

  /// stable text form, used to recognise a prepared source
  pub fn key(&self) -> String {
    let slices: Vec<String> = self.slices.iter().map(|s| format!("{:.3}x{}", s.time, s.play_count)).collect();
    format!("{:.3}|{:.3}|{}|{}|{}", self.start_at, self.end_at, slices.join(","), self.first_slice_play_count, self.play_count)
  }
}

pub fn build_segments(start_at: f64, end: f64, slices: &[Slice], first_count: i32) -> Vec<Segment> {
  let inside: Vec<&Slice> = slices.iter().filter(|s| s.time > start_at + 0.01 && s.time < end - 0.01).collect();
  let mut bounds = vec![start_at];
  bounds.extend(inside.iter().map(|s| s.time));
  bounds.push(end);
  (0..bounds.len() - 1)
    .map(|i| Segment { start: bounds[i], end: bounds[i + 1], count: if i == 0 { first_count } else { inside[i - 1].play_count } })
    .collect()
}

#[derive(Clone, Debug)]
pub struct SegmentPlan {
  segs: Vec<Segment>,
  /// -1 infinite, n remaining whole-cue passes
  cue_left: i32,
  seg_idx: isize,
  left: i32,
  no_loops: bool,
  /// the segment whose pass playing now was devamped ('slice'): its loop ends with this pass
  devamped: Option<usize>,
  /// completed file seconds
  done_time: f64,
  current: Option<Pass>,
}

impl SegmentPlan {
  pub fn new(segs: Vec<Segment>, cue_play_count: i32) -> Self {
    SegmentPlan { segs, cue_left: if cue_play_count == 0 { -1 } else { cue_play_count.max(1) }, seg_idx: -1, left: 0, no_loops: false, devamped: None, done_time: 0.0, current: None }
  }

  fn count_of(&self, i: usize) -> i32 {
    let c = self.segs[i].count;
    if self.no_loops {
      if c == 0 {
        0
      } else {
        1
      }
    } else {
      c
    }
  }

  fn make(&self, index: usize) -> Pass {
    Pass { index, start: self.segs[index].start, end: self.segs[index].end }
  }

  /// advance to the next pass, or None at the end
  pub fn next(&mut self) -> Option<Pass> {
    if let Some(c) = self.current {
      self.done_time += c.end - c.start;
    }
    // the devamped pass is over: what follows plays as planned
    self.devamped = None;
    if self.seg_idx >= 0 && (self.left == -1 || self.left > 1) {
      if self.left > 0 {
        self.left -= 1;
      }
      self.current = Some(self.make(self.seg_idx as usize));
      return self.current;
    }
    let mut i = (self.seg_idx + 1) as usize;
    let mut guard = 0;
    while guard < 2 {
      while i < self.segs.len() && self.count_of(i) == 0 {
        i += 1;
      }
      if i < self.segs.len() {
        self.seg_idx = i as isize;
        self.left = self.count_of(i);
        self.current = Some(self.make(i));
        return self.current;
      }
      if self.cue_left == -1 || self.cue_left > 1 {
        if self.cue_left > 0 {
          self.cue_left -= 1;
        }
        i = 0;
        // a cue whose slices are all skipped must not spin forever
        guard += 1;
        continue;
      }
      break;
    }
    self.current = None;
    None
  }

  /// leave the current loop: slice = finish this slice, cue (`whole`) = ignore all loops
  pub fn devamp(&mut self, whole: bool) {
    if whole {
      self.no_loops = true;
    }
    self.left = 1;
    if self.seg_idx >= 0 {
      self.devamped = Some(self.seg_idx as usize);
    }
    // a single-slice cue loops as a whole: devamp means "stop looping"
    if whole || self.segs.len() == 1 {
      self.cue_left = 1;
    }
  }

  /// a devamp taken under `old` (the plan that played, with its state) kept by this new plan,
  /// already restarted where it carries on (`restart_at`): a whole-cue devamp stays; a slice
  /// devamp holds while it carries on in that same segment (this pass is its last)
  pub fn carry_devamp(&mut self, old: &SegmentPlan) {
    if old.no_loops {
      self.devamp(true);
      return;
    }
    let Some(i) = old.devamped else { return };
    if self.seg_idx >= 0 && self.seg_idx as usize == self.same_segment(old, i) {
      self.devamp(false);
    }
    // a single-slice cue had stopped looping as a whole
    if old.segs.len() == 1 {
      self.cue_left = 1;
    }
  }

  pub fn infinite(&self) -> bool {
    if self.no_loops {
      return false;
    }
    if self.cue_left == -1 || self.left == -1 {
      return true;
    }
    let from = (self.seg_idx + 1) as usize;
    self.segs.iter().skip(from).any(|s| s.count == -1)
  }

  /// total play time in file seconds (None if infinite)
  pub fn total_time(&self) -> Option<f64> {
    if self.infinite() {
      return None;
    }
    let mut t = self.done_time;
    if let Some(c) = self.current {
      t += (c.end - c.start) * self.left.max(1) as f64;
    }
    let from = (self.seg_idx + 1) as usize;
    for i in from..self.segs.len() {
      t += (self.segs[i].end - self.segs[i].start) * self.count_of(i).max(0) as f64;
    }
    if self.cue_left > 1 {
      let once: f64 = (0..self.segs.len()).map(|i| (self.segs[i].end - self.segs[i].start) * self.count_of(i).max(0) as f64).sum();
      t += once * (self.cue_left - 1) as f64;
    }
    Some(t)
  }

  /// where to carry on after the cue's range or loops were edited while it played (`self` is
  /// the new plan, `old` the one it played, `index` its segment there): the same segment in
  /// the new plan at `time` when that is still inside it; past its new end a loop starts over
  /// and anything else goes on to what follows (a loop left by a devamp too); before its new
  /// start, from that start
  pub fn resume_point(&self, old: &SegmentPlan, index: usize, time: f64) -> f64 {
    let Some(s) = self.segs.get(self.same_segment(old, index)) else { return time };
    let looping = s.count != 1 && s.count != 0 && !self.no_loops && !old.no_loops && old.devamped != Some(index);
    if time < s.start {
      s.start
    } else if time < s.end {
      time
    } else if looping {
      s.start
    } else {
      s.end
    }
  }

  /// the segment of this plan that is `old`'s segment `index`: the one starting where it
  /// started (a slice added or removed before it shifts every index); else, as many segments as
  /// before (its start moved), the same index; else (the slice it started at removed, or left
  /// out by a new range) the one that now holds the point it started at
  fn same_segment(&self, old: &SegmentPlan, index: usize) -> usize {
    let last = self.segs.len().saturating_sub(1);
    let Some(from) = old.segs.get(index).map(|s| s.start) else { return index.min(last) };
    if let Some(i) = self.segs.iter().position(|s| (s.start - from).abs() < 1e-6) {
      return i;
    }
    if self.segs.len() == old.segs.len() {
      return index.min(last);
    }
    self
      .segs
      .iter()
      .position(|s| from >= s.start && from < s.end)
      .unwrap_or(if self.segs.first().is_some_and(|s| from < s.start) { 0 } else { last })
  }

  /// restart from a file position (seek): counts reset, position mapped to its segment
  pub fn restart_at(&mut self, time: f64) -> Option<Pass> {
    if self.segs.is_empty() {
      return None;
    }
    self.done_time = 0.0;
    self.devamped = None;
    let idx = self.segs.iter().position(|s| time >= s.start && time < s.end).unwrap_or(self.segs.len() - 1);
    self.seg_idx = idx as isize;
    self.left = if self.count_of(idx) == 0 { 1 } else { self.count_of(idx) };
    self.current = Some(self.make(idx));
    self.current
  }

  /// the pass being played (None before the first / after the last)
  pub fn pass(&self) -> Option<Pass> {
    self.current
  }

  /// file seconds of the passes completed (since the start or the last `restart_at`)
  pub fn done_time(&self) -> f64 {
    self.done_time
  }

  #[cfg(test)]
  fn elapsed(&self, position: f64) -> f64 {
    match self.current {
      None => self.done_time,
      Some(c) => self.done_time + (position.min(c.end) - c.start).max(0.0),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn sl(time: f64, play_count: i32) -> Slice {
    Slice { time, play_count }
  }

  fn run(plan: &mut SegmentPlan) -> Vec<usize> {
    let mut out = vec![];
    while let Some(p) = plan.next() {
      out.push(p.index);
      if out.len() >= 20 {
        break;
      }
    }
    out
  }

  #[test]
  fn plays_a_plain_cue_once_or_n_times() {
    assert_eq!(run(&mut SegmentPlan::new(build_segments(0.0, 10.0, &[], 1), 1)), vec![0]);
    assert_eq!(run(&mut SegmentPlan::new(build_segments(0.0, 10.0, &[], 1), 3)), vec![0, 0, 0]);
  }

  #[test]
  fn loops_slices_by_their_play_counts_and_skips_zero() {
    let segs = build_segments(0.0, 30.0, &[sl(10.0, 3), sl(20.0, 0)], 1);
    let v: Vec<(f64, f64, i32)> = segs.iter().map(|s| (s.start, s.end, s.count)).collect();
    assert_eq!(v, vec![(0.0, 10.0, 1), (10.0, 20.0, 3), (20.0, 30.0, 0)]);
    assert_eq!(run(&mut SegmentPlan::new(segs, 1)), vec![0, 1, 1, 1]);
  }

  #[test]
  fn an_edited_loop_carries_on_from_the_right_place() {
    let spec = |slices: Vec<Slice>| PlanSpec { start_at: 0.0, end_at: 30.0, slices, first_slice_play_count: 1, play_count: 1 }.build(30.0);
    // a loop on 10..20 shortened to 10..15
    let old = spec(vec![sl(10.0, -1), sl(20.0, 1)]);
    let plan = spec(vec![sl(10.0, -1), sl(15.0, 1)]);
    assert_eq!(plan.resume_point(&old, 1, 12.0), 12.0, "still inside: carries on");
    assert_eq!(plan.resume_point(&old, 1, 17.0), 10.0, "past the new end of a loop: starts it over");
    // a loop put on 10..15 while the first pass played at 12
    assert_eq!(plan.resume_point(&spec(vec![]), 0, 12.0), 10.0, "a pass played once: on to what follows");
    // the start of the last part moved from 12 to 15 while it played at 13
    assert_eq!(plan.resume_point(&spec(vec![sl(10.0, -1), sl(12.0, 1)]), 2, 13.0), 15.0, "before the new start: from it");
  }

  #[test]
  fn an_edit_before_the_segment_playing_does_not_move_it() {
    let spec = |slices: Vec<Slice>| PlanSpec { start_at: 0.0, end_at: 30.0, slices, first_slice_play_count: 1, play_count: 1 }.build(30.0);
    let old = spec(vec![sl(10.0, 1), sl(20.0, 1)]);
    // playing 10..20 (segment 1) at 12: a slice added at 5 makes it segment 2
    assert_eq!(spec(vec![sl(5.0, 1), sl(10.0, 1), sl(20.0, 1)]).resume_point(&old, 1, 12.0), 12.0);
    // playing 20..30 (segment 2) at 25: the slice at 10 removed makes it segment 1
    assert_eq!(spec(vec![sl(20.0, 1)]).resume_point(&old, 2, 25.0), 25.0);
    // the slice it started at removed: it is now part of 0..20, still inside
    assert_eq!(spec(vec![sl(20.0, 1)]).resume_point(&old, 1, 12.0), 12.0);
    // the cue's start moved past that slice: from the new start
    let moved = PlanSpec { start_at: 15.0, end_at: 30.0, slices: vec![sl(10.0, 1), sl(20.0, 1)], first_slice_play_count: 1, play_count: 1 }.build(30.0);
    assert_eq!(moved.resume_point(&old, 1, 12.0), 15.0);
  }

  #[test]
  fn devamp_leaves_an_infinite_slice_and_continues() {
    let mut plan = SegmentPlan::new(build_segments(0.0, 30.0, &[sl(10.0, -1), sl(20.0, 1)], 1), 1);
    assert_eq!(plan.next().unwrap().index, 0);
    assert_eq!(plan.next().unwrap().index, 1);
    assert_eq!(plan.next().unwrap().index, 1);
    assert!(plan.infinite());
    plan.devamp(false);
    assert_eq!(plan.next().unwrap().index, 2);
    assert!(plan.next().is_none());
  }

  #[test]
  fn devamp_on_an_infinitely_looping_cue_plays_to_the_end_once() {
    let mut plan = SegmentPlan::new(build_segments(0.0, 10.0, &[], 1), 0);
    plan.next();
    assert_eq!(plan.next().unwrap().index, 0);
    plan.devamp(false);
    assert!(plan.next().is_none());
  }

  #[test]
  fn devamp_cue_ignores_every_loop() {
    let mut plan = SegmentPlan::new(build_segments(0.0, 30.0, &[sl(10.0, -1), sl(20.0, 5)], 1), 1);
    plan.next();
    plan.next();
    plan.devamp(true);
    assert_eq!(run(&mut plan), vec![2]);
  }

  #[test]
  fn an_edit_keeps_a_devamp() {
    let spec = |end: f64, slices: Vec<Slice>| PlanSpec { start_at: 0.0, end_at: end, slices, first_slice_play_count: 1, play_count: 1 }.build(30.0);
    let loops = vec![sl(10.0, -1), sl(20.0, 1)];
    // a slice devamp in the endless 10..20, then the end moved from 30 to 28 while it plays at 15
    let mut old = spec(30.0, loops.clone());
    old.next();
    old.next();
    old.devamp(false);
    let mut plan = spec(28.0, loops.clone());
    let t = plan.resume_point(&old, 1, 15.0);
    plan.restart_at(t);
    plan.carry_devamp(&old);
    assert!(!plan.infinite());
    assert_eq!(run(&mut plan), vec![2], "the loop is not played again");
    // past the new end of the devamped loop: on to what follows, not back to its start
    let short = spec(30.0, vec![sl(10.0, -1), sl(14.0, 1)]);
    assert_eq!(short.resume_point(&old, 1, 15.0), 14.0);
    // the devamped pass over (now in 20..30): the devamp is spent, a loop goes on looping
    old.next();
    let mut plan = spec(30.0, vec![sl(10.0, -1), sl(20.0, 2)]);
    plan.restart_at(25.0);
    plan.carry_devamp(&old);
    assert_eq!(run(&mut plan), vec![2], "a loop the devamp did not leave still loops");
  }

  #[test]
  fn an_edit_keeps_a_whole_cue_devamp() {
    let spec = |slices: Vec<Slice>| PlanSpec { start_at: 0.0, end_at: 30.0, slices, first_slice_play_count: 1, play_count: 0 }.build(30.0);
    let mut old = spec(vec![sl(10.0, -1), sl(20.0, 3)]);
    old.next();
    old.next();
    old.devamp(true);
    // a third loop added while it plays at 15 (still the devamped 10..20)
    let mut plan = spec(vec![sl(10.0, -1), sl(20.0, 3), sl(25.0, -1)]);
    plan.restart_at(plan.resume_point(&old, 1, 15.0));
    plan.carry_devamp(&old);
    assert!(!plan.infinite());
    assert_eq!(run(&mut plan), vec![2, 3], "no loop at all from here on");
    // a single-slice cue left by a slice devamp stops looping as a whole
    let mut old = spec(vec![]);
    old.next();
    old.devamp(false);
    let mut plan = PlanSpec { start_at: 0.0, end_at: 28.0, slices: vec![], first_slice_play_count: 1, play_count: 0 }.build(30.0);
    plan.restart_at(5.0);
    plan.carry_devamp(&old);
    assert_eq!(run(&mut plan), Vec::<usize>::new());
  }

  #[test]
  fn computes_total_time() {
    let mut plan = SegmentPlan::new(build_segments(0.0, 30.0, &[sl(10.0, 2)], 1), 1);
    plan.next();
    assert_eq!(plan.total_time(), Some(10.0 + 20.0 * 2.0));
    plan.next();
    plan.next();
    assert_eq!(plan.elapsed(25.0), 10.0 + 20.0 + 15.0);
  }

  #[test]
  fn does_not_spin_when_every_slice_is_skipped() {
    let mut plan = SegmentPlan::new(build_segments(0.0, 20.0, &[sl(10.0, 0)], 0), 0);
    assert!(run(&mut plan).is_empty());
  }

  #[test]
  fn restart_maps_a_time_to_its_segment() {
    let mut plan = SegmentPlan::new(build_segments(0.0, 30.0, &[sl(10.0, 3)], 1), 1);
    assert_eq!(plan.restart_at(15.0).unwrap().index, 1);
    assert_eq!(run(&mut plan), vec![1, 1]);
  }
}
