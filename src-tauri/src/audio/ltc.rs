//! LTC (SMPTE linear timecode) as audio: 80-bit frames, biphase mark coded.
//!
//! The Timecode cue plays it on a bus through an ordinary voice (see `Source::ltc`); the
//! frame clock is the sample count, so it is as steady as the device.

/// frames per second; 29.97 = drop-frame
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LtcRate(pub f64);

impl LtcRate {
  pub fn drop(self) -> bool {
    (self.0 - 29.97).abs() < 0.01
  }
  /// labels per second
  pub fn nominal(self) -> u64 {
    if self.drop() {
      30
    } else {
      self.0.round() as u64
    }
  }
  /// real frames per second
  pub fn real(self) -> f64 {
    if self.drop() {
      30000.0 / 1001.0
    } else {
      self.0
    }
  }
}

/// (h, m, s, f) of a frame number (labels, as `src/engine/timecode.ts`)
pub fn frame_label(frame: u64, rate: LtcRate) -> (u64, u64, u64, u64) {
  let nom = rate.nominal();
  let day = if rate.drop() { 2_589_408 } else { 24 * 3600 * nom };
  let mut n = frame % day;
  if rate.drop() {
    let ten = n / 17982;
    let rest = n % 17982;
    n += 18 * ten + if rest >= 2 { 2 * ((rest - 2) / 1798) } else { 0 };
  }
  let secs = n / nom;
  ((secs / 3600) % 24, (secs / 60) % 60, secs % 60, n % nom)
}

/// the 80 bits of one frame, bit 0 first
pub fn frame_bits(frame: u64, rate: LtcRate) -> [bool; 80] {
  let (h, m, s, f) = frame_label(frame, rate);
  let mut b = [false; 80];
  let mut put = |at: usize, bits: usize, v: u64| {
    for i in 0..bits {
      b[at + i] = (v >> i) & 1 == 1;
    }
  };
  put(0, 4, f % 10);
  put(8, 2, f / 10);
  put(16, 4, s % 10);
  put(24, 3, s / 10);
  put(32, 4, m % 10);
  put(40, 3, m / 10);
  put(48, 4, h % 10);
  put(56, 2, h / 10);
  b[10] = rate.drop();
  // sync word 0011 1111 1111 1101
  for (i, v) in [0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 1].iter().enumerate() {
    b[64 + i] = *v == 1;
  }
  // polarity correction: an even number of ones, so every frame starts on the same level
  let pc = if rate.nominal() == 25 { 59 } else { 27 };
  b[pc] = b.iter().filter(|x| **x).count() % 2 == 1;
  b
}

/// biphase mark samples from frame `start` on, at `sample_rate`; ±1.0
pub struct LtcEncoder {
  rate: LtcRate,
  /// samples per bit
  spb: f64,
  frame: u64,
  bits: [bool; 80],
  bit: usize,
  /// position in the current bit (samples)
  pos: f64,
  level: f32,
}

impl LtcEncoder {
  pub fn new(rate: LtcRate, start: u64, sample_rate: u32) -> Self {
    LtcEncoder { rate, spb: sample_rate as f64 / (rate.real() * 80.0), frame: start, bits: frame_bits(start, rate), bit: 0, pos: 0.0, level: 1.0 }
  }

  /// fills `out` (mono)
  pub fn fill(&mut self, out: &mut [f32]) {
    for o in out.iter_mut() {
      // half-way through a one: a transition
      let half = self.spb / 2.0;
      if self.bits[self.bit] && self.pos < half && self.pos + 1.0 >= half {
        // the sample is mostly on the side of the transition it falls in
        let first = (half - self.pos) as f32;
        *o = self.level * first - self.level * (1.0 - first);
        self.level = -self.level;
      } else {
        *o = self.level;
      }
      self.pos += 1.0;
      if self.pos >= self.spb {
        self.pos -= self.spb;
        self.bit += 1;
        if self.bit == 80 {
          self.bit = 0;
          self.frame += 1;
          self.bits = frame_bits(self.frame, self.rate);
        }
        // every bit starts with a transition
        self.level = -self.level;
      }
    }
  }
}

/// a frame read from an LTC signal: its label and the rate it runs at
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct LtcFrame {
  pub h: u8,
  pub m: u8,
  pub s: u8,
  pub f: u8,
  /// 24, 25, 29.97 (drop-frame flag set) or 30
  pub fps: f64,
}

const SYNC: u16 = 0b1011_1111_1111_1100;

/// Reads LTC from audio samples, whatever its speed: the bit length is learnt from the
/// signal (zeros are one long gap between edges, ones two short ones), frames are taken
/// at each sync word. Forward only (a signal played backwards gives nothing).
pub struct LtcDecoder {
  sample_rate: f64,
  /// samples per bit, learnt
  period: f64,
  /// samples since the last edge
  since: f64,
  high: bool,
  /// a first half-bit gap waits for its second (a one)
  half: bool,
  /// the last 80 bits, the oldest in bit 0
  bits: u128,
  /// bits since the last sync (a frame needs all 80)
  count: u32,
  /// the highest frame label read: once a second has gone by, it says the rate whatever
  /// the speed (23 → 24 fps, 24 → 25, 29 → 30)
  top: u8,
}

impl LtcDecoder {
  pub fn new(sample_rate: u32) -> LtcDecoder {
    let sample_rate = sample_rate.max(8000) as f64;
    LtcDecoder { sample_rate, period: sample_rate / (25.0 * 80.0), since: 0.0, high: false, half: false, bits: 0, count: 0, top: 0 }
  }

  /// the samples of one channel; the frames whose sync word ended in them
  pub fn push(&mut self, samples: &[f32], out: &mut Vec<LtcFrame>) {
    // a little hysteresis: noise around zero is no edge
    const THRESHOLD: f32 = 0.02;
    // from 10 fps at half speed to 60 fps at double: anything else is not LTC
    let (min, max) = (self.sample_rate / (60.0 * 80.0), self.sample_rate / (10.0 * 80.0));
    for &x in samples {
      self.since += 1.0;
      let edge = if self.high { x < -THRESHOLD } else { x > THRESHOLD };
      if !edge {
        // silence or a stuck signal: start over
        if self.since > max * 4.0 {
          self.half = false;
          self.count = 0;
          self.top = 0;
        }
        continue;
      }
      self.high = !self.high;
      let gap = self.since;
      self.since = 0.0;
      if gap < min * 0.4 || gap > max * 1.5 {
        self.half = false;
        continue;
      }
      if gap < self.period * 0.75 {
        // half a bit: two of them are a one
        self.period = (self.period * 0.95 + gap * 2.0 * 0.05).clamp(min, max);
        if self.half {
          self.half = false;
          self.bit(true, out);
        } else {
          self.half = true;
        }
      } else {
        self.period = (self.period * 0.95 + gap * 0.05).clamp(min, max);
        self.half = false;
        self.bit(false, out);
      }
    }
  }

  fn bit(&mut self, one: bool, out: &mut Vec<LtcFrame>) {
    self.bits = (self.bits >> 1) | ((one as u128) << 79);
    self.count = self.count.saturating_add(1);
    if self.count < 80 || (self.bits >> 64) as u16 != SYNC {
      return;
    }
    self.count = 0;
    let b = self.bits;
    let num = |at: u32, n: u32| ((b >> at) & ((1u128 << n) - 1)) as u8;
    let (f, s, m, h) = (num(0, 4) + 10 * num(8, 2), num(16, 4) + 10 * num(24, 3), num(32, 4) + 10 * num(40, 3), num(48, 4) + 10 * num(56, 2));
    if f > 29 || s > 59 || m > 59 || h > 23 {
      return;
    }
    let drop = (b >> 10) & 1 == 1;
    self.top = self.top.max(f);
    // the labels say the rate once a second has gone by; until then, the speed the bits come at
    let real = self.sample_rate / (self.period * 80.0);
    let fps = if drop {
      29.97
    } else if self.top >= 23 {
      match self.top {
        23 => 24.0,
        24 => 25.0,
        _ => 30.0,
      }
    } else if real < 24.5 {
      24.0
    } else if real < 27.5 {
      25.0
    } else {
      30.0
    };
    out.push(LtcFrame { h, m, s, f, fps });
  }
}

#[cfg(test)]
pub mod tests {
  use super::*;

  /// decodes biphase mark samples back to bits (the test's LTC reader)
  pub fn decode_bits(samples: &[f32], spb: f64) -> Vec<bool> {
    // the signal starts with a bit boundary: a transition
    let mut edges = vec![0.0];
    for i in 1..samples.len() {
      if (samples[i] > 0.0) != (samples[i - 1] > 0.0) {
        edges.push(i as f64);
      }
    }
    let mut bits = Vec::new();
    let mut i = 0;
    while i + 1 < edges.len() {
      let gap = edges[i + 1] - edges[i];
      if gap < spb * 0.75 {
        // two half-bit gaps: a one
        bits.push(true);
        i += 2;
      } else {
        bits.push(false);
        i += 1;
      }
    }
    bits
  }

  /// the frame numbers in a decoded bit stream (after each sync word)
  pub fn frames_in(bits: &[bool], rate: LtcRate) -> Vec<(u64, u64, u64, u64)> {
    let sync = [false, false, true, true, true, true, true, true, true, true, true, true, true, true, false, true];
    let num = |b: &[bool], at: usize, n: usize| (0..n).fold(0u64, |a, i| a | ((b[at + i] as u64) << i));
    let mut out = Vec::new();
    for end in 80..=bits.len() {
      let f = &bits[end - 80..end];
      if f[64..80] == sync {
        let _ = rate;
        out.push((num(f, 48, 4) + 10 * num(f, 56, 2), num(f, 32, 4) + 10 * num(f, 40, 3), num(f, 16, 4) + 10 * num(f, 24, 3), num(f, 0, 4) + 10 * num(f, 8, 2)));
      }
    }
    out
  }

  #[test]
  fn frames_carry_their_label_and_an_even_parity() {
    for rate in [LtcRate(24.0), LtcRate(25.0), LtcRate(29.97), LtcRate(30.0)] {
      let b = frame_bits(12345, rate);
      assert_eq!(b.iter().filter(|x| **x).count() % 2, 0);
      assert_eq!(b[10], rate.drop());
    }
    // 00:01:00;02 follows 00:00:59;29 at 29.97 DF
    assert_eq!(frame_label(1800, LtcRate(29.97)), (0, 1, 0, 2));
    assert_eq!(frame_label(25 * 3600, LtcRate(25.0)), (1, 0, 0, 0));
  }

  #[test]
  fn the_signal_decodes_back_to_its_frames() {
    for rate in [LtcRate(25.0), LtcRate(29.97), LtcRate(30.0)] {
      let start = rate.nominal() * 3600; // 01:00:00:00 (25 / 30) or later in DF
      let mut e = LtcEncoder::new(rate, start, 48000);
      let mut s = vec![0f32; 48000 / 2];
      e.fill(&mut s);
      let bits = decode_bits(&s, 48000.0 / (rate.real() * 80.0));
      let frames = frames_in(&bits, rate);
      assert!(frames.len() >= 10, "{rate:?}: {} frames", frames.len());
      let first = frame_label(start, rate);
      assert_eq!(frames[0], first, "{rate:?}");
      assert_eq!(frames[1], frame_label(start + 1, rate), "{rate:?}");
    }
  }

  #[test]
  fn a_decoder_reads_the_frames_at_any_rate_and_speed() {
    for (rate, sr, speed) in [(LtcRate(25.0), 48000, 1.0), (LtcRate(30.0), 44100, 1.0), (LtcRate(29.97), 48000, 1.0), (LtcRate(24.0), 48000, 1.0), (LtcRate(25.0), 48000, 1.1)] {
      let start = 3600 * rate.nominal() + 5;
      // a faster signal: the same frames made at a lower sample rate, read at `sr`
      let mut e = LtcEncoder::new(rate, start, (sr as f64 / speed) as u32);
      let mut s = vec![0f32; sr as usize];
      e.fill(&mut s);
      // at half level, with a little noise
      for (i, x) in s.iter_mut().enumerate() {
        *x = *x * 0.5 + if i % 7 == 0 { 0.01 } else { -0.005 };
      }
      let mut d = LtcDecoder::new(sr);
      let mut out = Vec::new();
      for chunk in s.chunks(441) {
        d.push(chunk, &mut out);
      }
      assert!(out.len() >= 15, "{rate:?} {speed}: {} frames", out.len());
      // the first frames go by while it learns the bit length; then each one in order
      let first = out[3];
      let at = |fr: &LtcFrame| (fr.h as u64, fr.m as u64, fr.s as u64, fr.f as u64);
      let n = (0..start + 100).find(|k| frame_label(*k, rate) == at(&first)).expect("a frame of the signal");
      for (k, fr) in out[3..].iter().enumerate() {
        assert_eq!(at(fr), frame_label(n + k as u64, rate), "{rate:?} {speed}");
      }
      assert_eq!(out.last().unwrap().fps, if rate.drop() { 29.97 } else { rate.0 }, "{rate:?} {speed}");
    }
  }

  #[test]
  fn ltc_on_an_input_channel_is_read_through_the_tap() {
    // an input of two channels at 44.1 kHz, LTC (30 fps) on the second, music-ish noise on the first
    let rate = 44100;
    let tap = crate::audio::live::Tap::local(rate, 2);
    let lr = LtcRate(30.0);
    let mut e = LtcEncoder::new(lr, 10 * 3600 * 30, rate);
    let mut d = LtcDecoder::new(rate);
    let (mut pos, mut buf, mut out) = (tap.written(), Vec::new(), Vec::new());
    let mut mono = vec![0f32; 441];
    for block in 0..100 {
      e.fill(&mut mono);
      let frames: Vec<f32> = mono.iter().enumerate().flat_map(|(i, x)| [((block * 441 + i) as f32 * 0.37).sin() * 0.8, *x * 0.3]).collect();
      tap.write(&frames);
      // the reader, as the LTC thread does it: every few blocks, what arrived
      if block % 3 == 2 {
        buf.clear();
        pos = tap.read_channel(pos, 1, &mut buf);
        d.push(&buf, &mut out);
      }
    }
    // a second of signal: about 30 frames, in order, at 30 fps from 10:00:00:00
    assert!(out.len() >= 25, "{}", out.len());
    let last = out.last().unwrap();
    assert_eq!((last.h, last.m, last.s), (10, 0, 0));
    assert_eq!(last.fps, 30.0);
    for w in out.windows(2) {
      assert_eq!(w[1].f, w[0].f + 1, "{out:?}");
    }
  }
}
