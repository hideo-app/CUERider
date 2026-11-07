//! The effects built into the engine: parametric EQ, compressor, limiter, gate, delay.
//!
//! Each works on N interleaved channels, in place; the dynamics use one detector linked
//! across the channels. Everything they need is allocated when they are made (off the
//! audio thread); `process` never allocates.

use crate::audio::curves::{db_to_gain, gain_to_db};
use crate::audio::matrix::MAXC;

/// a parameter: the key the UI uses and its default
pub type ParamDef = (&'static str, f32);

// ---------------------------------------------------------------- EQ

const BANDS: [&str; 8] = ["hp", "ls", "p1", "p2", "p3", "p4", "hs", "lp"];

pub const EQ_PARAMS: &[ParamDef] = &[
  ("hpOn", 0.0), ("hpFreq", 80.0), ("hpGain", 0.0), ("hpQ", 0.707),
  ("lsOn", 0.0), ("lsFreq", 120.0), ("lsGain", 0.0), ("lsQ", 0.707),
  ("p1On", 0.0), ("p1Freq", 250.0), ("p1Gain", 0.0), ("p1Q", 1.0),
  ("p2On", 0.0), ("p2Freq", 1000.0), ("p2Gain", 0.0), ("p2Q", 1.0),
  ("p3On", 0.0), ("p3Freq", 3000.0), ("p3Gain", 0.0), ("p3Q", 1.0),
  ("p4On", 0.0), ("p4Freq", 8000.0), ("p4Gain", 0.0), ("p4Q", 1.0),
  ("hsOn", 0.0), ("hsFreq", 8000.0), ("hsGain", 0.0), ("hsQ", 0.707),
  ("lpOn", 0.0), ("lpFreq", 16000.0), ("lpGain", 0.0), ("lpQ", 0.707),
  ("gain", 0.0),
];

#[derive(Clone, Copy)]
struct Coefs {
  b0: f32,
  b1: f32,
  b2: f32,
  a1: f32,
  a2: f32,
}

const FLAT: Coefs = Coefs { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0 };

/// RBJ cookbook biquad of band `i` (0 hp, 1 low shelf, 2..5 peak, 6 high shelf, 7 lp)
fn design(i: usize, freq: f32, gain_db: f32, q: f32, rate: u32) -> Coefs {
  let nyq = rate as f32 * 0.5;
  let f = freq.clamp(10.0, nyq * 0.95);
  let w0 = 2.0 * std::f32::consts::PI * f / rate as f32;
  let (sn, cs) = w0.sin_cos();
  let q = q.clamp(0.1, 18.0);
  let alpha = sn / (2.0 * q);
  let a = 10f32.powf(gain_db / 40.0);
  let (b0, b1, b2, a0, a1, a2) = match i {
    0 => ((1.0 + cs) / 2.0, -(1.0 + cs), (1.0 + cs) / 2.0, 1.0 + alpha, -2.0 * cs, 1.0 - alpha),
    7 => ((1.0 - cs) / 2.0, 1.0 - cs, (1.0 - cs) / 2.0, 1.0 + alpha, -2.0 * cs, 1.0 - alpha),
    1 => {
      let s = 2.0 * a.sqrt() * alpha;
      (
        a * ((a + 1.0) - (a - 1.0) * cs + s),
        2.0 * a * ((a - 1.0) - (a + 1.0) * cs),
        a * ((a + 1.0) - (a - 1.0) * cs - s),
        (a + 1.0) + (a - 1.0) * cs + s,
        -2.0 * ((a - 1.0) + (a + 1.0) * cs),
        (a + 1.0) + (a - 1.0) * cs - s,
      )
    }
    6 => {
      let s = 2.0 * a.sqrt() * alpha;
      (
        a * ((a + 1.0) + (a - 1.0) * cs + s),
        -2.0 * a * ((a - 1.0) + (a + 1.0) * cs),
        a * ((a + 1.0) + (a - 1.0) * cs - s),
        (a + 1.0) - (a - 1.0) * cs + s,
        2.0 * ((a - 1.0) - (a + 1.0) * cs),
        (a + 1.0) - (a - 1.0) * cs - s,
      )
    }
    _ => (1.0 + alpha * a, -2.0 * cs, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cs, 1.0 - alpha / a),
  };
  Coefs { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0 }
}

pub struct Eq {
  vals: [f32; 33],
  rate: u32,
  on: [bool; 8],
  coefs: [Coefs; 8],
  /// transposed direct form II state, per band and channel
  z: Box<[[[f32; 2]; MAXC]; 8]>,
  gain: f32,
}

impl Eq {
  pub fn new(rate: u32) -> Self {
    let mut e = Eq { vals: [0.0; 33], rate, on: [false; 8], coefs: [FLAT; 8], z: Box::new([[[0.0; 2]; MAXC]; 8]), gain: 1.0 };
    for (i, (_, d)) in EQ_PARAMS.iter().enumerate() {
      e.vals[i] = *d;
    }
    for b in 0..8 {
      e.update(b);
    }
    e
  }

  fn update(&mut self, b: usize) {
    let v = &self.vals[b * 4..b * 4 + 4];
    let on = v[0] >= 0.5;
    if on && !self.on[b] {
      self.z[b] = [[0.0; 2]; MAXC];
    }
    self.on[b] = on;
    self.coefs[b] = design(b, v[1], v[2], v[3], self.rate);
  }

  pub fn set(&mut self, p: usize, v: f32) {
    if p >= self.vals.len() {
      return;
    }
    self.vals[p] = v;
    if p == 32 {
      self.gain = db_to_gain(v.clamp(-24.0, 24.0));
    } else {
      self.update(p / 4);
    }
  }

  pub fn process(&mut self, buf: &mut [f32], frames: usize, ch: usize) {
    let ch = ch.min(MAXC);
    for b in 0..8 {
      if !self.on[b] {
        continue;
      }
      let c = self.coefs[b];
      let z = &mut self.z[b];
      for f in 0..frames {
        let frame = &mut buf[f * ch..f * ch + ch];
        for (s, zc) in frame.iter_mut().zip(z.iter_mut()) {
          let x = *s;
          let y = c.b0 * x + zc[0];
          zc[0] = c.b1 * x - c.a1 * y + zc[1];
          zc[1] = c.b2 * x - c.a2 * y;
          *s = y;
        }
      }
      // denormals
      for zc in z.iter_mut() {
        for v in zc.iter_mut() {
          if v.abs() < 1e-20 {
            *v = 0.0;
          }
        }
      }
    }
    if self.gain != 1.0 {
      for s in buf[..frames * ch].iter_mut() {
        *s *= self.gain;
      }
    }
  }

  /// response in dB at `freq` (for tests; the UI draws its own)
  #[cfg(test)]
  pub fn response_db(&self, freq: f32) -> f32 {
    let w = 2.0 * std::f32::consts::PI * freq / self.rate as f32;
    let mut db = gain_to_db(self.gain).max(-200.0);
    if self.gain == 1.0 {
      db = 0.0;
    }
    for b in 0..8 {
      if !self.on[b] {
        continue;
      }
      let c = self.coefs[b];
      let (cw, sw) = (w.cos(), w.sin());
      let (c2, s2) = ((2.0 * w).cos(), (2.0 * w).sin());
      let nr = c.b0 + c.b1 * cw + c.b2 * c2;
      let ni = -(c.b1 * sw + c.b2 * s2);
      let dr = 1.0 + c.a1 * cw + c.a2 * c2;
      let di = -(c.a1 * sw + c.a2 * s2);
      let mag = ((nr * nr + ni * ni) / (dr * dr + di * di)).sqrt();
      db += 20.0 * mag.log10();
    }
    db
  }
}

#[allow(dead_code)]
pub fn band_names() -> &'static [&'static str] {
  &BANDS
}

// ---------------------------------------------------------------- dynamics helpers

/// one-pole coefficient reaching ~63 % in `ms`
fn coef(ms: f32, rate: u32) -> f32 {
  let n = (ms.max(0.01) * 0.001 * rate as f32).max(1.0);
  (-1.0 / n).exp()
}

/// the loudest channel of a frame
fn frame_peak(frame: &[f32]) -> f32 {
  frame.iter().fold(0f32, |m, s| m.max(s.abs()))
}

// ---------------------------------------------------------------- compressor

pub const COMP_PARAMS: &[ParamDef] = &[
  ("threshold", -20.0),
  ("ratio", 4.0),
  ("knee", 6.0),
  ("attack", 10.0),
  ("release", 150.0),
  ("makeup", 0.0),
  // 0 = peak, 1 = RMS
  ("rms", 0.0),
];

pub struct Comp {
  vals: [f32; 7],
  rate: u32,
  att: f32,
  rel: f32,
  rms_coef: f32,
  makeup: f32,
  /// smoothed gain reduction (dB, ≥ 0)
  gr: f32,
  ms: f32,
}

impl Comp {
  pub fn new(rate: u32) -> Self {
    let mut c = Comp { vals: [0.0; 7], rate, att: 0.0, rel: 0.0, rms_coef: coef(10.0, rate), makeup: 1.0, gr: 0.0, ms: 0.0 };
    for (i, (_, d)) in COMP_PARAMS.iter().enumerate() {
      c.vals[i] = *d;
    }
    c.update();
    c
  }

  fn update(&mut self) {
    self.att = coef(self.vals[3], self.rate);
    self.rel = coef(self.vals[4], self.rate);
    self.makeup = db_to_gain(self.vals[5].clamp(-24.0, 36.0));
  }

  pub fn set(&mut self, p: usize, v: f32) {
    if p < self.vals.len() {
      self.vals[p] = v;
      self.update();
    }
  }

  /// gain reduction (dB) the static curve asks for at `level_db`
  fn curve(&self, level_db: f32) -> f32 {
    let (t, r, k) = (self.vals[0], self.vals[1].max(1.0), self.vals[2].max(0.0));
    let over = level_db - t;
    let slope = 1.0 - 1.0 / r;
    if k > 0.0 && over.abs() <= k / 2.0 {
      slope * (over + k / 2.0).powi(2) / (2.0 * k)
    } else if over > 0.0 {
      slope * over
    } else {
      0.0
    }
  }

  /// returns the most gain reduction of the block (dB)
  pub fn process(&mut self, buf: &mut [f32], frames: usize, ch: usize) -> f32 {
    let rms = self.vals[6] >= 0.5;
    let mut most = 0f32;
    for f in 0..frames {
      let frame = &mut buf[f * ch..f * ch + ch];
      let level = if rms {
        let sq = frame.iter().fold(0f32, |m, s| m.max(s * s));
        self.ms = sq + self.rms_coef * (self.ms - sq);
        self.ms.sqrt()
      } else {
        frame_peak(frame)
      };
      let want = self.curve(gain_to_db(level).max(-120.0));
      let c = if want > self.gr { self.att } else { self.rel };
      self.gr = want + c * (self.gr - want);
      most = most.max(self.gr);
      let g = db_to_gain(-self.gr).max(if self.gr >= 60.0 { 0.0 } else { 0.001 }) * self.makeup;
      for s in frame.iter_mut() {
        *s *= g;
      }
    }
    most
  }
}

// ---------------------------------------------------------------- limiter

pub const LIMITER_PARAMS: &[ParamDef] = &[("ceiling", -1.0), ("release", 50.0), ("gain", 0.0)];

/// look-ahead time
const LOOKAHEAD_S: f32 = 0.0015;

pub struct Limiter {
  vals: [f32; 3],
  rate: u32,
  len: usize,
  /// delayed audio: `len` frames × MAXC
  delay: Box<[f32]>,
  /// gains wanted (min-held below), per frame
  want: Box<[f32]>,
  avg: Box<[f32]>,
  sum: f64,
  pos: usize,
  rel: f32,
  held: f32,
  ceiling: f32,
  input: f32,
}

impl Limiter {
  pub fn new(rate: u32) -> Self {
    let len = ((LOOKAHEAD_S * rate as f32) as usize).max(4);
    let mut l = Limiter {
      vals: [0.0; 3],
      rate,
      len,
      delay: vec![0.0; len * MAXC].into_boxed_slice(),
      want: vec![1.0; len].into_boxed_slice(),
      avg: vec![1.0; len].into_boxed_slice(),
      sum: len as f64,
      pos: 0,
      rel: 0.0,
      held: 1.0,
      ceiling: 1.0,
      input: 1.0,
    };
    for (i, (_, d)) in LIMITER_PARAMS.iter().enumerate() {
      l.vals[i] = *d;
    }
    l.update();
    l
  }

  fn update(&mut self) {
    self.ceiling = db_to_gain(self.vals[0].clamp(-30.0, 0.0)).max(0.001);
    self.rel = coef(self.vals[1], self.rate);
    self.input = db_to_gain(self.vals[2].clamp(-24.0, 36.0));
  }

  pub fn set(&mut self, p: usize, v: f32) {
    if p < self.vals.len() {
      self.vals[p] = v;
      self.update();
    }
  }

  /// frames of delay it adds
  #[allow(dead_code)]
  pub fn latency(&self) -> usize {
    self.len - 1
  }

  /// min over the look-ahead, release upwards, then a box average over the look-ahead:
  /// the gain is down to what a peak needs by the time that peak leaves the delay line
  pub fn process(&mut self, buf: &mut [f32], frames: usize, ch: usize) -> f32 {
    let ch = ch.min(MAXC);
    let len = self.len;
    let mut most = 1f32;
    for f in 0..frames {
      let frame = &mut buf[f * ch..f * ch + ch];
      for s in frame.iter_mut() {
        *s *= self.input;
      }
      let peak = frame_peak(frame);
      let w = if peak > self.ceiling { self.ceiling / peak } else { 1.0 };
      self.want[self.pos] = w;
      let min = self.want.iter().fold(1f32, |m, v| m.min(*v));
      // release towards 1, never above what the window needs
      self.held = (1.0 + self.rel * (self.held - 1.0)).min(min);
      self.sum += self.held as f64 - self.avg[self.pos] as f64;
      self.avg[self.pos] = self.held;
      let g = ((self.sum / len as f64) as f32).min(1.0);
      most = most.min(g);
      // out: the frame `len - 1` ago
      self.delay[self.pos * MAXC..self.pos * MAXC + ch].copy_from_slice(frame);
      let old = (self.pos + 1) % len;
      let out = &self.delay[old * MAXC..old * MAXC + ch];
      for (s, o) in frame.iter_mut().zip(out) {
        // ceiling guaranteed even where the averaged gain rounds a hair above
        *s = (o * g).clamp(-self.ceiling, self.ceiling);
      }
      self.pos = old;
    }
    // re-sum now and then: float drift
    self.sum = self.avg.iter().map(|v| *v as f64).sum();
    -gain_to_db(most).min(0.0)
  }
}

// ---------------------------------------------------------------- gate

pub const GATE_PARAMS: &[ParamDef] = &[("threshold", -50.0), ("range", -80.0), ("attack", 1.0), ("hold", 50.0), ("release", 150.0)];

pub struct Gate {
  vals: [f32; 5],
  rate: u32,
  env: f32,
  env_rel: f32,
  gain: f32,
  att: f32,
  rel: f32,
  hold_left: usize,
  floor: f32,
  thresh: f32,
}

impl Gate {
  pub fn new(rate: u32) -> Self {
    let mut g = Gate { vals: [0.0; 5], rate, env: 0.0, env_rel: coef(5.0, rate), gain: 0.0, att: 0.0, rel: 0.0, hold_left: 0, floor: 0.0, thresh: 0.0 };
    for (i, (_, d)) in GATE_PARAMS.iter().enumerate() {
      g.vals[i] = *d;
    }
    g.update();
    g.gain = g.floor;
    g
  }

  fn update(&mut self) {
    self.thresh = db_to_gain(self.vals[0].clamp(-90.0, 0.0)).max(1e-5);
    self.floor = if self.vals[1] <= -80.0 { 0.0 } else { db_to_gain(self.vals[1].clamp(-80.0, 0.0)) };
    self.att = coef(self.vals[2], self.rate);
    self.rel = coef(self.vals[4], self.rate);
  }

  pub fn set(&mut self, p: usize, v: f32) {
    if p < self.vals.len() {
      self.vals[p] = v;
      self.update();
    }
  }

  /// returns the attenuation at the end of the block (dB, ≥ 0)
  pub fn process(&mut self, buf: &mut [f32], frames: usize, ch: usize) -> f32 {
    let hold = (self.vals[3].max(0.0) * 0.001 * self.rate as f32) as usize;
    for f in 0..frames {
      let frame = &mut buf[f * ch..f * ch + ch];
      let p = frame_peak(frame);
      self.env = if p > self.env { p } else { p + self.env_rel * (self.env - p) };
      let open = if self.env >= self.thresh {
        self.hold_left = hold;
        true
      } else if self.hold_left > 0 {
        self.hold_left -= 1;
        true
      } else {
        false
      };
      let (to, c) = if open { (1.0, self.att) } else { (self.floor, self.rel) };
      self.gain = to + c * (self.gain - to);
      for s in frame.iter_mut() {
        *s *= self.gain;
      }
    }
    -gain_to_db(self.gain.max(0.001)).min(0.0)
  }
}

// ---------------------------------------------------------------- delay

pub const DELAY_PARAMS: &[ParamDef] = &[("time", 250.0), ("feedback", 30.0), ("mix", 30.0)];
const MAX_DELAY_S: f32 = 2.0;

pub struct Delay {
  vals: [f32; 3],
  rate: u32,
  ch: usize,
  line: Box<[f32]>,
  len: usize,
  pos: usize,
  frames: usize,
}

impl Delay {
  pub fn new(rate: u32, ch: usize) -> Self {
    let ch = ch.clamp(1, MAXC);
    let len = (MAX_DELAY_S * rate as f32) as usize + 1;
    let mut d = Delay { vals: [0.0; 3], rate, ch, line: vec![0.0; len * ch].into_boxed_slice(), len, pos: 0, frames: 1 };
    for (i, (_, v)) in DELAY_PARAMS.iter().enumerate() {
      d.vals[i] = *v;
    }
    d.update();
    d
  }

  fn update(&mut self) {
    self.frames = ((self.vals[0].clamp(1.0, MAX_DELAY_S * 1000.0) * 0.001 * self.rate as f32) as usize).clamp(1, self.len - 1);
  }

  pub fn set(&mut self, p: usize, v: f32) {
    if p < self.vals.len() {
      self.vals[p] = v;
      self.update();
    }
  }

  pub fn process(&mut self, buf: &mut [f32], frames: usize, ch: usize) {
    let fb = (self.vals[1] / 100.0).clamp(0.0, 0.95);
    let mix = (self.vals[2] / 100.0).clamp(0.0, 1.0);
    let n = ch.min(self.ch);
    for f in 0..frames {
      let read = (self.pos + self.len - self.frames) % self.len;
      for c in 0..n {
        let x = buf[f * ch + c];
        let d = self.line[read * self.ch + c];
        self.line[self.pos * self.ch + c] = x + d * fb;
        buf[f * ch + c] = x * (1.0 - mix) + d * mix;
      }
      self.pos = (self.pos + 1) % self.len;
    }
  }
}

/// a parameter's value now (where a fade starts from)
macro_rules! getter {
  ($($t:ty),*) => {
    $(impl $t {
      pub fn get(&self, p: usize) -> f32 {
        self.vals.get(p).copied().unwrap_or(0.0)
      }
    })*
  };
}
getter!(Eq, Comp, Limiter, Gate, Delay);

#[cfg(test)]
mod tests {
  use super::*;

  fn sine(freq: f32, amp: f32, frames: usize, ch: usize, rate: u32) -> Vec<f32> {
    let mut v = vec![0.0; frames * ch];
    for f in 0..frames {
      let s = amp * (2.0 * std::f32::consts::PI * freq * f as f32 / rate as f32).sin();
      for c in 0..ch {
        v[f * ch + c] = s;
      }
    }
    v
  }

  fn peak(v: &[f32]) -> f32 {
    v.iter().fold(0f32, |m, s| m.max(s.abs()))
  }

  #[test]
  fn eq_bands_shape_the_response() {
    let mut e = Eq::new(48000);
    assert!(e.response_db(1000.0).abs() < 0.01);
    // peak +6 dB at 1 kHz
    e.set(12, 1.0);
    e.set(14, 6.0);
    assert!((e.response_db(1000.0) - 6.0).abs() < 0.1);
    assert!(e.response_db(100.0).abs() < 0.5);
    // high-pass at 200 Hz: 50 Hz well down
    e.set(0, 1.0);
    e.set(1, 200.0);
    assert!(e.response_db(50.0) < -20.0);
    // and it filters for real: a 50 Hz sine loses most of its level
    let mut buf = sine(50.0, 0.5, 48000, 2, 48000);
    e.process(&mut buf, 48000, 2);
    assert!(peak(&buf[24000..]) < 0.05);
  }

  #[test]
  fn compressor_reduces_above_the_threshold() {
    let mut c = Comp::new(48000);
    c.set(0, -20.0);
    c.set(1, 4.0);
    c.set(2, 0.0);
    // a 0 dB sine: 20 dB over → 15 dB of reduction
    let mut buf = sine(1000.0, 1.0, 48000, 2, 48000);
    let gr = c.process(&mut buf, 48000, 2);
    assert!((gr - 15.0).abs() < 1.0, "gr {gr}");
    assert!((gain_to_db(peak(&buf[40000 * 2..])) + 15.0).abs() < 1.5);
    // below the threshold: untouched
    let mut quiet = sine(1000.0, 0.05, 48000, 2, 48000);
    let mut c2 = Comp::new(48000);
    assert!(c2.process(&mut quiet, 48000, 2) < 0.01);
  }

  #[test]
  fn limiter_holds_the_ceiling() {
    let mut l = Limiter::new(48000);
    l.set(0, -6.0);
    let ceil = db_to_gain(-6.0);
    // a hard step from silence to full scale: the look-ahead catches it
    let mut buf = vec![0.0; 4800 * 2];
    buf.extend(sine(440.0, 1.0, 48000, 2, 48000));
    let n = buf.len() / 2;
    let gr = l.process(&mut buf, n, 2);
    assert!(peak(&buf) <= ceil + 1e-6);
    assert!(gr > 5.0);
    // loud parts end up close to the ceiling, not crushed
    assert!(peak(&buf[30000 * 2..]) > ceil * 0.9);
  }

  #[test]
  fn gate_closes_on_silence_and_opens_on_sound() {
    let mut g = Gate::new(48000);
    g.set(0, -40.0);
    let mut quiet = sine(1000.0, 0.001, 9600, 1, 48000);
    let att = g.process(&mut quiet, 9600, 1);
    assert!(att > 40.0);
    let mut loud = sine(1000.0, 0.5, 9600, 1, 48000);
    let att = g.process(&mut loud, 9600, 1);
    assert!(att < 0.1);
    assert!(peak(&loud[4800..]) > 0.49);
  }

  #[test]
  fn delay_repeats_after_its_time() {
    let mut d = Delay::new(48000, 1);
    d.set(0, 100.0);
    d.set(1, 0.0);
    d.set(2, 50.0);
    let mut buf = vec![0.0; 9600];
    buf[0] = 1.0;
    d.process(&mut buf, 9600, 1);
    assert!((buf[0] - 0.5).abs() < 1e-6);
    assert!((buf[4800] - 0.5).abs() < 1e-6);
    assert!(buf[1..4800].iter().all(|v| *v == 0.0));
  }
}
