//! Fade curves, same shapes as `src/engine/curves.ts` (QLab: S-curve, linear, parametric),
//! evaluated per audio block instead of being sampled into an AudioParam curve.

use serde::Deserialize;

/// -60 dB: an S-curve reaching it is treated as silence
const SILENCE: f32 = 0.001;

#[derive(Clone, Copy, PartialEq, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Curve {
  Scurve,
  Linear,
  Parametric,
}

fn smoothstep(t: f32) -> f32 {
  t * t * (3.0 - 2.0 * t)
}

/// shape 0…1 → 0…1
fn shape(kind: Curve, t: f32, rising: bool, intensity: f32) -> f32 {
  match kind {
    Curve::Linear => t,
    Curve::Parametric => {
      // equal power at intensity 0.5; lower = gentler start, higher = steeper start
      let k = 2f32.powf((0.5 - intensity) * 4.0);
      let half_pi = std::f32::consts::FRAC_PI_2;
      let base = if rising { (t * half_pi).sin() } else { 1.0 - (t * half_pi).cos() };
      base.max(0.0).powf(k)
    }
    Curve::Scurve => smoothstep(t),
  }
}

/// A ramp of a linear gain (`gain: true`, S-curves move in dB) or of a plain value (pan).
#[derive(Clone, Copy, Debug)]
pub struct Ramp {
  from: f32,
  to: f32,
  kind: Curve,
  intensity: f32,
  gain: bool,
  len: u64,
  pos: u64,
}

impl Ramp {
  fn at(&self, pos: u64) -> f32 {
    if pos >= self.len {
      return self.to;
    }
    let t = pos as f32 / self.len as f32;
    if self.gain && self.kind == Curve::Scurve {
      let a = 20.0 * self.from.max(SILENCE).log10();
      let b = 20.0 * self.to.max(SILENCE).log10();
      let g = 10f32.powf((a + (b - a) * smoothstep(t)) / 20.0);
      return if g <= SILENCE * 1.01 { 0.0 } else { g };
    }
    self.from + (self.to - self.from) * shape(self.kind, t, self.to > self.from, self.intensity)
  }
}

/// A parameter that is either steady or following a ramp, advanced by the audio thread.
#[derive(Clone, Copy, Debug)]
pub struct Param {
  value: f32,
  ramp: Option<Ramp>,
}

impl Param {
  pub fn new(value: f32) -> Self {
    Param { value, ramp: None }
  }

  pub fn value(&self) -> f32 {
    self.value
  }

  pub fn is_ramping(&self) -> bool {
    self.ramp.is_some()
  }

  pub fn set(&mut self, v: f32) {
    self.value = v;
    self.ramp = None;
  }

  /// start a ramp from the current value (`frames` = 0 jumps)
  pub fn ramp_to(&mut self, to: f32, frames: u64, kind: Curve, intensity: f32, gain: bool) {
    if frames == 0 {
      return self.set(to);
    }
    self.ramp = Some(Ramp { from: self.value, to, kind, intensity, gain, len: frames, pos: 0 });
  }

  /// value at the start and at the end of the next `n` frames; moves the ramp on
  pub fn advance(&mut self, n: usize) -> (f32, f32) {
    let start = self.value;
    if let Some(r) = &mut self.ramp {
      r.pos += n as u64;
      self.value = r.at(r.pos);
      if r.pos >= r.len {
        self.ramp = None;
      }
    }
    (start, self.value)
  }
}

pub fn db_to_gain(db: f32) -> f32 {
  if db <= -60.0 {
    0.0
  } else {
    10f32.powf(db / 20.0)
  }
}

pub fn gain_to_db(g: f32) -> f32 {
  if g <= 0.001 {
    -60.0
  } else {
    20.0 * g.log10()
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn ramps_reach_their_target() {
    for kind in [Curve::Scurve, Curve::Linear, Curve::Parametric] {
      let mut p = Param::new(1.0);
      p.ramp_to(0.0, 1000, kind, 0.5, true);
      let mut last = 1.0;
      for _ in 0..20 {
        let (_, v) = p.advance(50);
        assert!(v <= last + 1e-6, "{kind:?} fade-out must not rise");
        last = v;
      }
      assert_eq!(p.value(), 0.0);
      assert!(!p.is_ramping());
    }
  }

  #[test]
  fn scurve_moves_in_db() {
    let mut p = Param::new(0.001);
    p.ramp_to(1.0, 100, Curve::Scurve, 0.5, true);
    let (_, mid) = p.advance(50);
    // halfway in dB between -60 and 0 is -30 dB
    assert!((gain_to_db(mid) + 30.0).abs() < 0.5);
  }
}
