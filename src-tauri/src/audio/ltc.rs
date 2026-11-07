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
}
