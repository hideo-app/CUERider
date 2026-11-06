//! Real-time part: the voices of one bus mixed into its output channels.
//!
//! Runs inside the device callback. Nothing here allocates, locks or blocks: commands
//! arrive through a lock-free queue, finished voices leave through another one (they
//! are dropped on the control thread) and the state is published with atomics.

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Instant;

use serde::Deserialize;

use super::curves::{db_to_gain, gain_to_db, Curve, Param};
use super::source::{Source, START_FRAMES};

/// frames rendered at once (larger callbacks are split)
pub const BLOCK: usize = 1024;
/// parameters are evaluated every SUB frames and interpolated in between
const SUB: usize = 64;
pub const MAX_VOICES: usize = 256;

pub const ST_WAITING: u8 = 0;
pub const ST_PLAYING: u8 = 1;
pub const ST_PAUSED: u8 = 2;
pub const ST_ENDED: u8 = 3;

/// what the control side reads about a voice
pub struct VoiceShared {
  pub state: AtomicU8,
  /// file seconds played since the cue's start point (f64 bits)
  pub elapsed: AtomicU64,
  /// current level in dB (f32 bits)
  pub level_db: AtomicU32,
  /// GO → first sample at the output, microseconds (0 = not yet)
  pub start_latency_us: AtomicU64,
  /// set by the control side (also on seek, before the new source is handed over)
  pub source: std::sync::Mutex<Arc<super::source::SourceShared>>,
}

impl VoiceShared {
  pub fn elapsed(&self) -> f64 {
    f64::from_bits(self.elapsed.load(Ordering::Relaxed))
  }
  pub fn level_db(&self) -> f32 {
    f32::from_bits(self.level_db.load(Ordering::Relaxed))
  }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FadeSpec {
  pub duration: f64,
  pub curve: Curve,
  pub intensity: f32,
  pub relative: bool,
  /// dB
  pub level: Option<f32>,
  pub pan: Option<f32>,
  pub stop_when_done: bool,
}

pub enum Cmd {
  Add(Box<Voice>),
  Stop { id: u32, fade: f64 },
  Pause(u32),
  Resume(u32),
  Fade { id: u32, spec: FadeSpec },
  Duck { id: u32, gain: f32, seconds: f64 },
  /// seek: a new source from the new position (`elapsed` = its place in the cue)
  Replace { id: u32, source: Box<Source>, elapsed: f64 },
  Volume(f32),
}

pub struct Voice {
  pub id: u32,
  pub shared: Arc<VoiceShared>,
  source: Box<Source>,
  level: Param,
  pan: Param,
  duck: Param,
  trim: f32,
  volume: f32,
  fade_out: f64,
  /// file end of the cue (0 = file end, known once the source has opened)
  end_at: f64,
  /// seconds of the cue before the current source's first frame
  base: f64,
  consumed: u64,
  state: u8,
  manual_fade: bool,
  end_fading: bool,
  stop_when_done: bool,
  /// a quick fade before a hard stop, to avoid a click
  stopping: bool,
  issued: Instant,
  /// fractional reader when the source rate differs from the output rate
  frac: f64,
  x0: [f32; 2],
  x1: [f32; 2],
}

pub struct VoiceInit {
  pub id: u32,
  pub volume_db: f32,
  pub trim_db: f32,
  pub pan: f32,
  pub fade_in: f64,
  pub fade_out: f64,
  pub end_at: f64,
  pub offset: f64,
}

impl Voice {
  pub fn new(init: VoiceInit, source: Box<Source>, out_rate: u32) -> (Box<Voice>, Arc<VoiceShared>) {
    let volume = db_to_gain(init.volume_db);
    let mut level = Param::new(volume);
    if init.fade_in > 0.0 {
      level.set(0.0);
      level.ramp_to(volume, (init.fade_in * out_rate as f64) as u64, Curve::Linear, 0.5, true);
    }
    let shared = Arc::new(VoiceShared {
      state: AtomicU8::new(ST_WAITING),
      elapsed: AtomicU64::new(init.offset.to_bits()),
      level_db: AtomicU32::new(gain_to_db(volume).to_bits()),
      start_latency_us: AtomicU64::new(0),
      source: std::sync::Mutex::new(source.shared.clone()),
    });
    let v = Box::new(Voice {
      id: init.id,
      shared: shared.clone(),
      source,
      level,
      pan: Param::new(init.pan.clamp(-1.0, 1.0)),
      duck: Param::new(1.0),
      trim: db_to_gain(init.trim_db),
      volume,
      fade_out: init.fade_out,
      end_at: init.end_at,
      base: init.offset,
      consumed: 0,
      state: ST_WAITING,
      manual_fade: false,
      end_fading: false,
      stop_when_done: false,
      stopping: false,
      issued: Instant::now(),
      frac: 0.0,
      x0: [0.0; 2],
      x1: [0.0; 2],
    });
    (v, shared)
  }

  fn elapsed(&self) -> f64 {
    self.base + self.consumed as f64 / self.source.rate as f64
  }

  /// seconds of the cue left (None while the file length is unknown)
  fn remaining(&self) -> Option<f64> {
    let dur = self.source.shared.duration();
    let end = if self.end_at > 0.0 { if dur > 0.0 { self.end_at.min(dur) } else { self.end_at } } else { dur };
    (end > 0.0).then(|| end - self.source.start - self.consumed as f64 / self.source.rate as f64)
  }

  fn fade(&mut self, spec: &FadeSpec, rate: u32) {
    let frames = (spec.duration.max(0.0) * rate as f64) as u64;
    if let Some(l) = spec.level {
      self.manual_fade = true;
      let db = if spec.relative { (gain_to_db(self.level.value()) + l).min(12.0) } else { l };
      self.level.ramp_to(db_to_gain(db), frames, spec.curve, spec.intensity, true);
    }
    if let Some(p) = spec.pan {
      let to = if spec.relative { self.pan.value() + p } else { p };
      self.pan.ramp_to(to.clamp(-1.0, 1.0), frames, spec.curve, spec.intensity, false);
    }
    if spec.stop_when_done {
      self.manual_fade = true;
      self.stop_when_done = true;
      // a stop fade with no level change still has to end
      if !self.level.is_ramping() {
        self.level.ramp_to(self.level.value(), frames.max(1), Curve::Linear, 0.5, true);
      }
    }
  }

  fn stop(&mut self, fade: f64, rate: u32) {
    if fade <= 0.0 {
      self.stopping = true;
      self.stop_when_done = true;
      self.level.ramp_to(0.0, (rate / 200) as u64, Curve::Linear, 0.5, true);
    } else {
      let spec = FadeSpec { duration: fade, curve: Curve::Scurve, intensity: 0.5, relative: false, level: Some(-60.0), pan: None, stop_when_done: true };
      self.fade(&spec, rate);
    }
  }

  /// next stereo frame of the source, None on an underrun / the end
  #[inline]
  fn pop_frame(&mut self) -> Option<[f32; 2]> {
    if self.source.rx.slots() < 2 {
      return None;
    }
    let l = self.source.rx.pop().ok()?;
    let r = self.source.rx.pop().ok()?;
    self.consumed += 1;
    Some([l, r])
  }

  /// adds `frames` frames into `out` (stereo interleaved); false once the voice is over
  fn render(&mut self, out: &mut [f32], frames: usize, rate: u32, latency_us: u64) -> bool {
    if self.state == ST_ENDED {
      return false;
    }
    if self.state == ST_PAUSED {
      return true;
    }
    if self.state == ST_WAITING {
      if self.source.frames_ready() < START_FRAMES.min(self.source.rx.buffer().capacity() / 4) && !self.source.shared.eof.load(Ordering::Acquire) {
        return true;
      }
      self.state = ST_PLAYING;
      self.shared.state.store(ST_PLAYING, Ordering::Relaxed);
      if self.shared.start_latency_us.load(Ordering::Relaxed) == 0 {
        let us = self.issued.elapsed().as_micros() as u64 + latency_us;
        self.shared.start_latency_us.store(us.max(1), Ordering::Relaxed);
      }
    }

    // fade-out at the end of the cue
    if self.fade_out > 0.0 && !self.manual_fade && !self.end_fading {
      if let Some(left) = self.remaining() {
        if left <= self.fade_out {
          self.end_fading = true;
          self.level.ramp_to(0.0, (left.max(0.0) * rate as f64) as u64, Curve::Linear, 0.5, true);
        }
      }
    }

    let step = self.source.rate as f64 / rate as f64;
    let mut done = 0;
    let mut ran_out = false;
    while done < frames {
      let n = SUB.min(frames - done);
      let (l0, l1) = self.level.advance(n);
      let (d0, d1) = self.duck.advance(n);
      let (p0, p1) = self.pan.advance(n);
      let g0 = l0 * d0 * self.trim;
      let g1 = l1 * d1 * self.trim;
      // StereoPannerNode on a stereo input (same law as the Web Audio engine)
      let pan = 0.5 * (p0 + p1);
      let x = if pan <= 0.0 { pan + 1.0 } else { pan };
      let (gl, gr) = ((x * std::f32::consts::FRAC_PI_2).cos(), (x * std::f32::consts::FRAC_PI_2).sin());
      for i in 0..n {
        let frame = if step == 1.0 {
          match self.pop_frame() {
            Some(f) => f,
            None => {
              ran_out = true;
              break;
            }
          }
        } else {
          // the bus moved to a device at another rate: linear interpolation
          while self.frac >= 1.0 {
            match self.pop_frame() {
              Some(f) => {
                self.x0 = self.x1;
                self.x1 = f;
                self.frac -= 1.0;
              }
              None => {
                ran_out = true;
                break;
              }
            }
          }
          if ran_out {
            break;
          }
          let t = self.frac as f32;
          self.frac += step;
          [self.x0[0] + (self.x1[0] - self.x0[0]) * t, self.x0[1] + (self.x1[1] - self.x0[1]) * t]
        };
        let g = g0 + (g1 - g0) * (i as f32 / n as f32);
        let (l, r) = (frame[0] * g, frame[1] * g);
        let (ol, or) = if pan <= 0.0 { (l + r * gl, r * gr) } else { (l * gl, r + l * gr) };
        let k = (done + i) * 2;
        out[k] += ol;
        out[k + 1] += or;
      }
      if ran_out {
        break;
      }
      done += n;
    }

    self.shared.elapsed.store(self.elapsed().to_bits(), Ordering::Relaxed);
    self.shared.level_db.store(gain_to_db(self.level.value()).to_bits(), Ordering::Relaxed);
    if ran_out && self.source.finished() {
      return false;
    }
    if self.stop_when_done && !self.level.is_ramping() {
      return false;
    }
    true
  }
}

/// the voices of one bus and its volume
/// what the audio thread hands back to be freed elsewhere (only ever dropped)
#[allow(dead_code)]
pub enum Trash {
  Voice(Box<Voice>),
  Source(Box<Source>),
}

pub struct BusMixer {
  cmds: rtrb::Consumer<Cmd>,
  /// finished voices and replaced sources, dropped off the audio thread
  trash: rtrb::Producer<Trash>,
  voices: Vec<Box<Voice>>,
  volume: Param,
  scratch: Vec<f32>,
  pub peaks: Arc<[AtomicU32; 2]>,
}

impl BusMixer {
  pub fn new(cmds: rtrb::Consumer<Cmd>, trash: rtrb::Producer<Trash>, peaks: Arc<[AtomicU32; 2]>) -> Self {
    BusMixer { cmds, trash, voices: Vec::with_capacity(MAX_VOICES), volume: Param::new(1.0), scratch: vec![0.0; BLOCK * 2], peaks }
  }

  fn retire(trash: &mut rtrb::Producer<Trash>, mut v: Box<Voice>) {
    v.state = ST_ENDED;
    v.shared.state.store(ST_ENDED, Ordering::Release);
    // if the trash queue is full the voice is dropped here: rare, and only costs a free
    let _ = trash.push(Trash::Voice(v));
  }

  fn voice(&mut self, id: u32) -> Option<&mut Box<Voice>> {
    self.voices.iter_mut().find(|v| v.id == id)
  }

  fn apply(&mut self, rate: u32) {
    while let Ok(cmd) = self.cmds.pop() {
      match cmd {
        Cmd::Add(v) => {
          if self.voices.len() < MAX_VOICES {
            self.voices.push(v);
          } else {
            Self::retire(&mut self.trash, v);
          }
        }
        Cmd::Stop { id, fade } => {
          if let Some(v) = self.voice(id) {
            v.stop(fade, rate);
          }
        }
        Cmd::Pause(id) => {
          if let Some(v) = self.voice(id) {
            if v.state != ST_ENDED {
              v.state = ST_PAUSED;
              v.shared.state.store(ST_PAUSED, Ordering::Relaxed);
            }
          }
        }
        Cmd::Resume(id) => {
          if let Some(v) = self.voice(id) {
            if v.state == ST_PAUSED {
              v.state = ST_WAITING;
              v.shared.state.store(ST_WAITING, Ordering::Relaxed);
            }
          }
        }
        Cmd::Fade { id, spec } => {
          if let Some(v) = self.voice(id) {
            v.fade(&spec, rate);
          }
        }
        Cmd::Duck { id, gain, seconds } => {
          if let Some(v) = self.voice(id) {
            v.duck.ramp_to(gain, (seconds.max(0.01) * rate as f64) as u64, Curve::Linear, 0.5, true);
          }
        }
        Cmd::Replace { id, source, elapsed } => {
          let rest = if let Some(v) = self.voice(id) {
            let old = std::mem::replace(&mut v.source, source);
            v.base = elapsed;
            v.consumed = 0;
            v.frac = 0.0;
            if v.state == ST_PLAYING {
              v.state = ST_WAITING;
            }
            // seeking out of the end fade restores the level
            if v.end_fading && !v.manual_fade {
              v.end_fading = false;
              let vol = v.volume;
              v.level.ramp_to(vol, (rate / 20) as u64, Curve::Linear, 0.5, true);
            }
            v.shared.elapsed.store(elapsed.to_bits(), Ordering::Relaxed);
            old
          } else {
            source
          };
          let _ = self.trash.push(Trash::Source(rest));
        }
        Cmd::Volume(db) => self.volume.ramp_to(db_to_gain(db), (rate / 50) as u64, Curve::Linear, 0.5, true),
      }
    }
  }

  /// mixes the bus into `out` (device interleaved, `channels` wide) at `start` (mono: one channel)
  pub fn render(&mut self, out: &mut [f32], channels: usize, rate: u32, start: usize, mono: bool, latency_us: u64) {
    self.apply(rate);
    let frames = out.len() / channels;
    let mut done = 0;
    let mut peak = [0f32; 2];
    while done < frames {
      let n = BLOCK.min(frames - done);
      let buf = &mut self.scratch[..n * 2];
      buf.fill(0.0);
      let mut i = 0;
      while i < self.voices.len() {
        if self.voices[i].render(buf, n, rate, latency_us) {
          i += 1;
        } else {
          let v = self.voices.swap_remove(i);
          Self::retire(&mut self.trash, v);
        }
      }
      let (v0, v1) = self.volume.advance(n);
      for f in 0..n {
        let g = v0 + (v1 - v0) * (f as f32 / n as f32);
        let (l, r) = (buf[f * 2] * g, buf[f * 2 + 1] * g);
        peak[0] = peak[0].max(l.abs());
        peak[1] = peak[1].max(r.abs());
        let o = (done + f) * channels;
        if mono {
          if start < channels {
            out[o + start] += 0.5 * (l + r);
          }
        } else if start + 1 < channels {
          out[o + start] += l;
          out[o + start + 1] += r;
        } else if start < channels {
          out[o + start] += 0.5 * (l + r);
        }
      }
      done += n;
    }
    for (c, p) in peak.iter().enumerate() {
      let prev = f32::from_bits(self.peaks[c].load(Ordering::Relaxed));
      if *p > prev {
        self.peaks[c].store(p.to_bits(), Ordering::Relaxed);
      }
    }
  }

  #[cfg(test)]
  pub fn has_voices(&self) -> bool {
    !self.voices.is_empty()
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::audio::source::tests::write_wav;
  use std::time::Duration;

  fn mixer() -> (BusMixer, rtrb::Producer<Cmd>, rtrb::Consumer<Trash>) {
    let (tx, rx) = rtrb::RingBuffer::new(64);
    let (ttx, trx) = rtrb::RingBuffer::new(64);
    (BusMixer::new(rx, ttx, Arc::new([AtomicU32::new(0), AtomicU32::new(0)])), tx, trx)
  }

  fn init(id: u32) -> VoiceInit {
    VoiceInit { id, volume_db: 0.0, trim_db: 0.0, pan: 0.0, fade_in: 0.0, fade_out: 0.0, end_at: 0.0, offset: 0.0 }
  }

  /// waits for the decoder to fill the ring
  fn ready(src: &Source) {
    for _ in 0..500 {
      if src.frames_ready() >= START_FRAMES || src.shared.eof.load(Ordering::Acquire) {
        return;
      }
      std::thread::sleep(Duration::from_millis(2));
    }
  }

  #[test]
  fn plays_to_the_end_and_retires_the_voice() {
    let p = write_wav(48000, 0.5);
    let (mut m, mut tx, mut trash) = mixer();
    let src = Box::new(Source::open(&p, 0.0, 0.0, 48000));
    ready(&src);
    let (v, shared) = Voice::new(init(1), src, 48000);
    tx.push(Cmd::Add(v)).ok();
    let mut out = vec![0.0f32; 480 * 2];
    let mut sounded = false;
    for _ in 0..200 {
      out.fill(0.0);
      m.render(&mut out, 2, 48000, 0, false, 0);
      sounded |= out.iter().any(|s| s.abs() > 0.1);
      if !m.has_voices() {
        break;
      }
      std::thread::sleep(Duration::from_millis(1));
    }
    assert!(sounded);
    assert!(!m.has_voices());
    assert_eq!(shared.state.load(Ordering::Relaxed), ST_ENDED);
    assert!((shared.elapsed() - 0.5).abs() < 0.01, "{}", shared.elapsed());
    assert!(trash.pop().is_ok());
  }

  #[test]
  fn routes_to_the_chosen_channels() {
    let p = write_wav(48000, 1.0);
    let (mut m, mut tx, _trash) = mixer();
    let src = Box::new(Source::open(&p, 0.0, 0.0, 48000));
    ready(&src);
    tx.push(Cmd::Add(Voice::new(init(1), src, 48000).0)).ok();
    let mut out = vec![0.0f32; 256 * 4];
    m.render(&mut out, 4, 48000, 2, false, 0);
    let ch = |c: usize| out.iter().skip(c).step_by(4).fold(0f32, |a, v| a.max(v.abs()));
    assert_eq!(ch(0), 0.0);
    assert_eq!(ch(1), 0.0);
    assert!(ch(2) > 0.1 && ch(3) > 0.1);
  }

  #[test]
  fn a_stop_fade_ends_the_voice() {
    let p = write_wav(48000, 5.0);
    let (mut m, mut tx, _trash) = mixer();
    let src = Box::new(Source::open(&p, 0.0, 0.0, 48000));
    ready(&src);
    let (v, shared) = Voice::new(init(7), src, 48000);
    tx.push(Cmd::Add(v)).ok();
    tx.push(Cmd::Stop { id: 7, fade: 0.05 }).ok();
    let mut out = vec![0.0f32; 480 * 2];
    for _ in 0..20 {
      out.fill(0.0);
      m.render(&mut out, 2, 48000, 0, false, 0);
    }
    assert_eq!(shared.state.load(Ordering::Relaxed), ST_ENDED);
    assert!(out.iter().all(|s| *s == 0.0));
  }
}
