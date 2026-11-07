//! Reads CueRider's ring (48 kHz stereo, written by CueRider's own clock) at the DAW's rate.
//!
//! - resampling with cubic Hermite interpolation (48 kHz → 44.1 / 48 / 96 kHz…)
//! - a small margin behind the writer: one DAW block plus ~15 ms (CueRider writes 10 ms at a time)
//! - the two clocks never run at exactly the same speed: the reading speed is nudged by
//!   at most ±0.3 % (inaudible) to keep that margin, so no delay builds up and nothing runs dry
//! - a gap (CueRider closed or stalled) gives silence, and it starts again in step

use std::sync::atomic::Ordering;

use crate::shared::{now_ms, AudioHeader, AUDIO_MAGIC};

pub struct Reader {
  /// the DAW's sample rate
  rate: f64,
  /// largest block the DAW asks for
  block: u32,
  /// read position in the ring's frame count (fractional)
  pos: f64,
  synced: bool,
  /// speed correction, smoothed
  adjust: f64,
}

/// the margin kept behind the writer, beyond one DAW block (seconds): CueRider writes
/// 10 ms at a time, plus a little for scheduling jitter
const CUSHION_S: f64 = 0.015;
/// how fast the speed follows the margin, and its limit
const GAIN: f64 = 0.5;
const MAX_ADJUST: f64 = 0.003;

fn hermite(xm1: f32, x0: f32, x1: f32, x2: f32, t: f32) -> f32 {
  let c = (x1 - xm1) * 0.5;
  let v = x0 - x1;
  let w = c + v;
  let a = w + v + (x2 - x0) * 0.5;
  let b = w + a;
  ((a * t - b) * t + c) * t + x0
}

impl Reader {
  pub fn new(rate: f64) -> Reader {
    Reader { rate: if rate > 0.0 { rate } else { 48000.0 }, block: 512, pos: 0.0, synced: false, adjust: 0.0 }
  }

  pub fn set_block(&mut self, frames: u32) {
    self.block = frames.clamp(16, 16384);
  }

  pub fn resync(&mut self) {
    self.synced = false;
  }

  /// the margin (in ring frames) the reader keeps behind the writer
  fn target(&self, src_rate: f64) -> f64 {
    self.block as f64 * src_rate / self.rate + CUSHION_S * src_rate
  }

  /// fill `l` and `r` from the ring at `ring` (its header first; null = no bus)
  pub fn render(&mut self, ring: *const u8, l: &mut [f32], r: &mut [f32]) {
    let silence = |l: &mut [f32], r: &mut [f32]| {
      l.fill(0.0);
      r.fill(0.0);
    };
    if ring.is_null() {
      self.synced = false;
      return silence(l, r);
    }
    let h = unsafe { &*(ring as *const AudioHeader) };
    if h.magic != AUDIO_MAGIC || h.channels != 2 || h.capacity == 0 || h.rate == 0 {
      self.synced = false;
      return silence(l, r);
    }
    // CueRider closed, or that bus is on another device now
    if now_ms().saturating_sub(h.heartbeat_ms.load(Ordering::Acquire)) > 500 {
      self.synced = false;
      return silence(l, r);
    }
    let data = unsafe { ring.add(std::mem::size_of::<AudioHeader>()) as *const f32 };
    let written = h.written.load(Ordering::Acquire);
    let cap = h.capacity as u64;
    let src_rate = h.rate as f64;
    let target = self.target(src_rate);
    let w = written as f64;
    if !self.synced || self.pos > w || w - self.pos > cap as f64 / 2.0 {
      self.pos = (w - target - 2.0).max(0.0);
      self.adjust = 0.0;
      self.synced = true;
    }
    // keep the margin: a little faster when it grows, a little slower when it shrinks
    let err = (w - self.pos - target) / src_rate;
    let want = (err * GAIN).clamp(-MAX_ADJUST, MAX_ADJUST);
    self.adjust += (want - self.adjust) * 0.02;
    let step = src_rate / self.rate * (1.0 + self.adjust);
    let oldest = written.saturating_sub(cap - 1);
    let at = |k: u64, ch: usize| -> f32 {
      let k = k.max(oldest);
      unsafe { *data.add(((k % cap) * 2) as usize + ch) }
    };
    for n in 0..l.len() {
      let i = self.pos.floor() as u64;
      if i + 2 >= written {
        // ran dry: silence, and start again with the margin next time
        l[n..].fill(0.0);
        r[n..].fill(0.0);
        self.synced = false;
        return;
      }
      let t = (self.pos - i as f64) as f32;
      let im1 = i.saturating_sub(1);
      l[n] = hermite(at(im1, 0), at(i, 0), at(i + 1, 0), at(i + 2, 0), t);
      r[n] = hermite(at(im1, 1), at(i, 1), at(i + 1, 1), at(i + 2, 1), t);
      self.pos += step;
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::sync::atomic::AtomicU64;

  /// a ring as CueRider makes it
  struct Ring {
    mem: Vec<u64>,
  }

  impl Ring {
    fn new(cap: u32) -> Ring {
      let words = (std::mem::size_of::<AudioHeader>() + cap as usize * 2 * 4) / 8 + 1;
      let mut r = Ring { mem: vec![0; words] };
      let h = r.header();
      h.magic = AUDIO_MAGIC;
      h.rate = 48000;
      h.channels = 2;
      h.capacity = cap;
      r
    }
    fn header(&mut self) -> &mut AudioHeader {
      unsafe { &mut *(self.mem.as_mut_ptr() as *mut AudioHeader) }
    }
    fn ptr(&self) -> *const u8 {
      self.mem.as_ptr() as *const u8
    }
    fn write(&mut self, frames: &[[f32; 2]]) {
      let cap = self.header().capacity as u64;
      let data = unsafe { (self.mem.as_mut_ptr() as *mut u8).add(std::mem::size_of::<AudioHeader>()) as *mut f32 };
      let h: &AtomicU64 = unsafe { &(*(self.mem.as_ptr() as *const AudioHeader)).written };
      let mut pos = h.load(Ordering::Relaxed);
      for f in frames {
        unsafe {
          *data.add(((pos % cap) * 2) as usize) = f[0];
          *data.add(((pos % cap) * 2) as usize + 1) = f[1];
        }
        pos += 1;
      }
      h.store(pos, Ordering::Release);
      self.header().heartbeat_ms.store(now_ms(), Ordering::Release);
    }
  }

  /// CueRider writing 10 ms blocks of a 1 kHz tone with a clock 0.05 % fast, REAPER at
  /// 44.1 kHz in 512-frame blocks: a minute later no gap, the margin held, the tone right
  #[test]
  fn follows_another_clock_without_gaps() {
    run(44100.0, 512, 1.0005);
  }

  /// the other way round: a 48 kHz card, small blocks, CueRider's clock 0.05 % slow
  #[test]
  fn follows_a_slower_clock_with_small_blocks() {
    run(48000.0, 128, 0.9995);
  }

  fn run(daw_rate: f64, block: usize, drift: f64) {
    let mut ring = Ring::new(32768);
    let mut reader = Reader::new(daw_rate);
    reader.set_block(block as u32);
    let (mut l, mut r) = (vec![0f32; block], vec![0f32; block]);
    let writer_rate = 48000.0 * drift;
    let mut written_t = 0.0f64;
    let mut phase = 0.0f64;
    let mut src_frames = 0u64;
    let mut out = Vec::new();
    let mut gaps = 0;
    let blocks = (60.0 * daw_rate / block as f64) as usize;
    for b in 0..blocks {
      let now = (b + 1) as f64 * block as f64 / daw_rate;
      // the writer's clock, in 480-frame blocks
      while written_t + 480.0 / writer_rate <= now + 0.02 {
        let block: Vec<[f32; 2]> = (0..480)
          .map(|_| {
            let s = (phase * std::f64::consts::TAU).sin() as f32 * 0.5;
            phase += 1000.0 / 48000.0;
            src_frames += 1;
            [s, s]
          })
          .collect();
        ring.write(&block);
        written_t += 480.0 / writer_rate;
      }
      let was = reader.synced;
      reader.render(ring.ptr(), &mut l, &mut r);
      if b > 10 && was && !reader.synced {
        gaps += 1;
      }
      if b > blocks - (100_000 / block) {
        out.extend_from_slice(&l);
      }
    }
    assert_eq!(gaps, 0, "ran dry");
    // the tone: zero crossings over the last ~2.3 s
    let ups = out.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f64;
    let secs = out.len() as f64 / daw_rate;
    // 1 kHz in CueRider's time, in REAPER's clock
    assert!((ups / secs - 1000.0 * drift).abs() < 3.0, "{} Hz", ups / secs);
    let margin = (ring.header().written.load(Ordering::Relaxed) as f64 - reader.pos) / 48000.0;
    // around the target, give or take one 10 ms write
    assert!(margin > 0.002 && margin < 0.045, "margin {margin} s");
  }
}
