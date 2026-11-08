//! Real-time part: the voices of one bus mixed into its output channels.
//!
//! Runs inside the device callback. Nothing here allocates, locks or blocks: commands
//! arrive through a lock-free queue, finished voices and spent sources leave through
//! another one (they are dropped on the control thread) and the state is published
//! with atomics.
//!
//! Routing, as in QLab: each voice sends the channels of its file to the outputs of the
//! cue through its crosspoint matrix; the bus mixes those outputs and its audio patch
//! sends each one to channels of the device.

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Instant;

use serde::Deserialize;

use super::curves::{db_to_gain, gain_to_db, Curve, Param};
use super::fx::Chain;
use super::matrix::{default_mat, Mat, Routing, MAXC};
use super::source::{Source, START_FRAMES};

/// frames rendered at once (larger callbacks are split)
pub const BLOCK: usize = 1024;
/// parameters are evaluated every SUB frames and interpolated in between
const SUB: usize = 64;
pub const MAX_VOICES: usize = 256;
/// how long a voice waits for its plugins to be running before it starts anyway
const FX_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);
/// the id commands use for the bus itself (its effects)
pub const BUS_ID: u32 = u32::MAX;

pub const ST_WAITING: u8 = 0;
pub const ST_PLAYING: u8 = 1;
pub const ST_PAUSED: u8 = 2;
pub const ST_ENDED: u8 = 3;

/// what the control side reads about a voice
pub struct VoiceShared {
  pub state: AtomicU8,
  /// cue seconds played (f64 bits)
  pub elapsed: AtomicU64,
  /// current level in dB (f32 bits)
  pub level_db: AtomicU32,
  /// GO → first sample at the output, microseconds (0 = not yet)
  pub start_latency_us: AtomicU64,
  /// devamp splices done (the UI fires its "slice left" callback on each)
  pub splices: AtomicU32,
  /// every source switch by a splice (devamp or replan): the engine follows the source heard
  pub swaps: AtomicU32,
  /// seeks taken in: reports from before the latest one are stale for the UI
  pub seeks: AtomicU32,
  /// cue seconds still to play at the present speed (f64 bits; negative = not known)
  pub left: AtomicU64,
}

impl VoiceShared {
  /// cue seconds still to play, if known
  pub fn left(&self) -> Option<f64> {
    Some(f64::from_bits(self.left.load(Ordering::Relaxed))).filter(|l| *l >= 0.0)
  }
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
  /// playback speed to go to (absolute)
  #[serde(default)]
  pub rate: Option<f64>,
  /// a value ridden from outside (OSC): the cue's own fade-out at the end still happens
  #[serde(default)]
  pub ride: bool,
}

pub enum Cmd {
  Add(Box<Voice>),
  Stop { id: u32, fade: f64 },
  Pause(u32),
  Resume(u32),
  /// `matrix`: crosspoints to fade to (the box goes to the trash once taken in)
  Fade { id: u32, spec: FadeSpec, matrix: Option<Box<Mat>> },
  Duck { id: u32, gain: f32, seconds: f64 },
  /// seek: a new source from the new position
  /// a new source from a new position: `elapsed` the play time there, `file_base` the file
  /// seconds into its first pass the new source starts at (its lead)
  Replace { id: u32, source: Box<Source>, elapsed: f64, file_base: f64 },
  /// switch to `source` once `at` frames of the current source have been read: a devamp
  /// (`devamp`, the UI counts those), or a plan edited while it plays taken without a gap.
  /// `base`: file seconds of play time where `source` starts under its own plan (a replan:
  /// the play time is counted on from there); None = the plan goes on (a devamp)
  Splice { id: u32, source: Box<Source>, at: u64, devamp: bool, base: Option<f64> },
  Volume(f32),
  /// the bus's audio patch changed
  Routing(Box<Routing>),
  /// the bus was removed: every voice stops
  Clear,
  /// a parameter of an effect of a voice (`BUS_ID`: of the bus)
  FxParam { id: u32, slot: u16, param: u32, value: f32 },
  /// new effects for a voice (`BUS_ID`: for the bus); None = none
  FxChain { id: u32, chain: Option<Box<Chain>> },
  /// a Fade cue on effect parameters of a voice (`BUS_ID`: of the bus)
  FxFade { id: u32, fades: Box<[FxFadeRt]> },
  /// delay the bus by `frames` (latency alignment with the other buses of its device);
  /// `line`: the delay memory, made off the audio thread
  Align { frames: u32, line: Option<Box<[f32]>> },
}

/// one parameter of a Fade cue on effects, as the mixer takes it
#[derive(Clone, Copy, Debug)]
pub struct FxFadeRt {
  pub slot: u16,
  pub param: u32,
  /// NaN = from where it is
  pub from: f32,
  pub to: f32,
  pub frames: u64,
  pub curve: Curve,
  pub intensity: f32,
}

/// frames a bus can be delayed by to line up with the others
pub const ALIGN_MAX: usize = 8192;

/// what the audio thread hands back to be freed elsewhere (only ever dropped)
#[allow(dead_code)]
pub enum Trash {
  Voice(Box<Voice>),
  Source(Box<Source>),
  Matrix(Box<Mat>),
  Routing(Box<Routing>),
  Chain(Box<Chain>),
  FxFades(Box<[FxFadeRt]>),
  Line(Box<[f32]>),
}

/// a source waiting to take over (see Cmd::Splice)
struct Splice {
  at: u64,
  source: Box<Source>,
  devamp: bool,
  base: Option<f64>,
}

pub struct Voice {
  pub id: u32,
  pub shared: Arc<VoiceShared>,
  source: Box<Source>,
  /// a devamp or a replan waiting for its frame
  splice: Option<Splice>,
  /// a source left by a splice, to be trashed after the block
  spent: Option<Box<Source>>,
  level: Param,
  pan: Param,
  duck: Param,
  /// ducking by other cues does not apply (timecode)
  no_duck: bool,
  trim: f32,
  volume: f32,
  fade_out: f64,
  /// crosspoints (file channel × cue output): the target, and where a matrix fade started
  mat: Mat,
  mat_from: Mat,
  /// 0 → 1 while a matrix fade runs (1 = at `mat`)
  mat_fade: Param,
  /// the cue has its own matrix; otherwise `mat` follows the default for these dimensions
  custom_mat: bool,
  mat_dims: (usize, usize),
  /// playback rate (changes pitch)
  speed: f64,
  /// a speed change in progress: from, to, frames done, frames in all
  speed_ramp: Option<(f64, f64, u64, u64)>,
  /// cue seconds and file seconds at the last speed change (or seek): play time goes on from there
  play_base: f64,
  file_base: f64,
  /// file seconds into its first pass where the playing stream started (seek / load to time)
  lead: f64,
  lead_known: bool,
  /// frames read since the start / last seek (across devamp splices)
  consumed: u64,
  /// frames read from the current source
  src_read: u64,
  state: u8,
  manual_fade: bool,
  end_fading: bool,
  stop_when_done: bool,
  issued: Instant,
  /// fractional reader (other rate than the output, or a speed change): cubic interpolation
  frac: f64,
  hist: [[f32; MAXC]; 4],
  /// its effects (on the stream's channels, before the fader)
  fx: Option<Box<Chain>>,
  /// look-ahead for effects that delay the sound (a file is read ahead by their latency, so
  /// what is heard stays on time): NONE → FED (waiting for the host) → DONE
  prime: u8,
  /// source frames read ahead (not heard yet)
  ahead_src: u64,
  /// silence still to push through the effects after the stream's end (their tail)
  tail_left: usize,
  envelope: Box<[EnvPoint]>,
  /// the envelope's gain at the end of the last block (where the next one starts from)
  env_last: f32,
}

const PRIME_NONE: u8 = 0;
const PRIME_FED: u8 = 1;
const PRIME_DONE: u8 = 2;

/// a level envelope point: `t` cue seconds (as heard), `db` added there
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct EnvPoint {
  pub t: f64,
  pub db: f32,
}

/// the envelope's gain at `t` (linear in dB between points, flat outside); 1 without points
pub fn envelope_gain(points: &[EnvPoint], t: f64) -> f32 {
  let (Some(first), Some(last)) = (points.first(), points.last()) else { return 1.0 };
  let db = if t <= first.t {
    first.db
  } else if t >= last.t {
    last.db
  } else {
    let i = points.partition_point(|p| p.t <= t);
    let (a, b) = (points[i - 1], points[i]);
    let k = if b.t > a.t { ((t - a.t) / (b.t - a.t)) as f32 } else { 1.0 };
    a.db + (b.db - a.db) * k
  };
  db_to_gain(db)
}

pub struct VoiceInit {
  pub id: u32,
  pub volume_db: f32,
  pub trim_db: f32,
  pub pan: f32,
  pub fade_in: f64,
  pub fade_out: f64,
  pub speed: f64,
  /// None = the default matrix for the file's channels and the bus's outputs
  pub matrix: Option<Box<Mat>>,
  pub no_duck: bool,
  pub fx: Option<Box<Chain>>,
  /// level envelope, sorted by time (empty = none)
  pub envelope: Box<[EnvPoint]>,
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
      elapsed: AtomicU64::new(0f64.to_bits()),
      level_db: AtomicU32::new(gain_to_db(volume).to_bits()),
      start_latency_us: AtomicU64::new(0),
      splices: AtomicU32::new(0),
      swaps: AtomicU32::new(0),
      seeks: AtomicU32::new(0),
      left: AtomicU64::new((-1.0f64).to_bits()),
    });
    let custom_mat = init.matrix.is_some();
    let mat = init.matrix.map_or([0.0; MAXC * MAXC], |m| *m);
    let v = Box::new(Voice {
      id: init.id,
      shared: shared.clone(),
      source,
      splice: None,
      spent: None,
      level,
      pan: Param::new(init.pan.clamp(-1.0, 1.0)),
      duck: Param::new(1.0),
      no_duck: init.no_duck,
      trim: db_to_gain(init.trim_db),
      volume,
      fade_out: init.fade_out,
      mat,
      mat_from: mat,
      mat_fade: Param::new(1.0),
      custom_mat,
      mat_dims: (0, 0),
      speed: if init.speed > 0.0 { init.speed } else { 1.0 },
      speed_ramp: None,
      play_base: 0.0,
      file_base: 0.0,
      lead: 0.0,
      lead_known: false,
      consumed: 0,
      src_read: 0,
      state: ST_WAITING,
      manual_fade: false,
      end_fading: false,
      stop_when_done: false,
      issued: Instant::now(),
      frac: 0.0,
      hist: [[0.0; MAXC]; 4],
      fx: init.fx.filter(|c| !c.is_empty()),
      prime: PRIME_NONE,
      ahead_src: 0,
      tail_left: 0,
      env_last: envelope_gain(&init.envelope, 0.0),
      envelope: init.envelope,
    });
    (v, shared)
  }

  /// file seconds played since the cue's start point
  fn file_elapsed(&self) -> f64 {
    // what has been heard: the frames read ahead for the effects are not yet
    self.lead + self.consumed.saturating_sub(self.ahead_src) as f64 / self.source.rate as f64
  }

  /// cue seconds played: at each speed its own share
  fn play_elapsed(&self) -> f64 {
    self.play_base + (self.file_elapsed() - self.file_base) / self.speed
  }

  /// a new playback speed from now on
  fn set_speed(&mut self, speed: f64) {
    self.play_base = self.play_elapsed();
    self.file_base = self.file_elapsed();
    self.speed = speed.clamp(0.03, 33.0);
  }

  /// the speed ramp's next step, once a block
  fn step_speed(&mut self, frames: usize) {
    let Some((from, to, done, total)) = self.speed_ramp else { return };
    let done = (done + frames as u64).min(total);
    let k = if total == 0 { 1.0 } else { done as f64 / total as f64 };
    self.set_speed(from + (to - from) * k);
    self.speed_ramp = if done >= total { None } else { Some((from, to, done, total)) };
  }

  /// cue seconds left (None: endless loop, or length not known yet)
  fn remaining(&self) -> Option<f64> {
    if let Some(s) = &self.splice {
      // a devamp: not known until it happens; a replan: up to the switch, then its source's plan
      let base = s.base.filter(|_| s.at != u64::MAX)?;
      let total = s.source.shared.total()?;
      let to_switch = (s.at.saturating_sub(self.src_read) + self.ahead_src) as f64 / self.source.rate as f64;
      return Some((to_switch + (total - base).max(0.0)) / self.speed);
    }
    self.source.shared.total().map(|t| (t - self.file_elapsed()) / self.speed)
  }

  /// the crosspoints heard now (during a matrix fade: between the start and the target)
  fn mat_now(&self, out: &mut Mat) {
    let p = self.mat_fade.value();
    if p >= 1.0 {
      *out = self.mat;
    } else {
      for (o, (a, b)) in out.iter_mut().zip(self.mat_from.iter().zip(self.mat.iter())) {
        *o = a + (b - a) * p;
      }
    }
  }

  fn fade(&mut self, spec: &FadeSpec, matrix: Option<&Mat>, rate: u32) {
    let frames = (spec.duration.max(0.0) * rate as f64) as u64;
    // a ridden level leaves the end fade alone: in it, nothing to do; before it, it still comes
    if let Some(l) = spec.level.filter(|_| !(spec.ride && self.end_fading)) {
      let db = if spec.relative { (gain_to_db(self.level.value()) + l).min(12.0) } else { l };
      if spec.ride {
        self.volume = db_to_gain(db);
      } else {
        self.manual_fade = true;
      }
      self.level.ramp_to(db_to_gain(db), frames, spec.curve, spec.intensity, true);
    }
    if let Some(r) = spec.rate.filter(|r| *r > 0.0) {
      let to = r.clamp(0.03, 33.0);
      if frames == 0 {
        self.set_speed(to);
        self.speed_ramp = None;
      } else {
        self.speed_ramp = Some((self.speed, to, 0, frames));
      }
    }
    if let Some(p) = spec.pan {
      let to = if spec.relative { self.pan.value() + p } else { p };
      self.pan.ramp_to(to.clamp(-1.0, 1.0), frames, spec.curve, spec.intensity, false);
    }
    if let Some(m) = matrix {
      let mut from = [0.0; MAXC * MAXC];
      self.mat_now(&mut from);
      self.mat_from = from;
      self.mat = *m;
      self.custom_mat = true;
      self.mat_fade.set(0.0);
      self.mat_fade.ramp_to(1.0, frames, spec.curve, spec.intensity, false);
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
      // 5 ms out, to avoid a click
      self.stop_when_done = true;
      self.level.ramp_to(0.0, (rate / 200) as u64, Curve::Linear, 0.5, true);
    } else {
      let spec = FadeSpec { duration: fade, curve: Curve::Scurve, intensity: 0.5, relative: false, level: Some(-60.0), pan: None, stop_when_done: true, rate: None, ride: false };
      self.fade(&spec, None, rate);
    }
  }

  /// next frame of the stream (`ch` samples), None on an underrun / the end
  #[inline]
  fn pop_frame(&mut self, ch: usize) -> Option<[f32; MAXC]> {
    if let Some(s) = &self.splice {
      if self.src_read >= s.at || self.source.finished() {
        let s = self.splice.take().unwrap();
        if let Some(base) = s.base {
          // a replan: the play time goes on, the file time from here is the new plan's
          self.play_base = self.play_elapsed();
          self.lead += base - self.file_elapsed();
          self.file_base = base;
        }
        let old = std::mem::replace(&mut self.source, s.source);
        self.source.shared.read.store(0, Ordering::Relaxed);
        self.spent = Some(old);
        self.src_read = 0;
        self.end_fading = false;
        if s.devamp {
          self.shared.splices.fetch_add(1, Ordering::Relaxed);
        }
        self.shared.swaps.fetch_add(1, Ordering::Relaxed);
      }
    }
    if let Some(l) = self.source.live.as_mut() {
      self.consumed += 1;
      self.src_read += 1;
      return Some(l.next_frame());
    }
    if self.source.rx.slots() < ch {
      return None;
    }
    let mut f = [0f32; MAXC];
    for v in f.iter_mut().take(ch) {
      *v = self.source.rx.pop().ok()?;
    }
    self.consumed += 1;
    self.src_read += 1;
    Some(f)
  }

  /// adds `frames` frames into `out` (`outs` cue outputs, interleaved); `pre` holds the
  /// stream's frames meanwhile (its effects run there); false once the voice is over
  // the audio thread's hot path: plain arguments, no struct built per voice per block
  #[allow(clippy::too_many_arguments)]
  fn render(&mut self, out: &mut [f32], frames: usize, outs: usize, rate: u32, latency_us: u64, pre: &mut [f32], bus_lat: usize) -> bool {
    if self.state == ST_ENDED {
      return false;
    }
    if self.state == ST_PAUSED {
      return true;
    }
    if self.state == ST_WAITING {
      if self.source.frames_ready() < START_FRAMES.min(self.source.capacity_frames() / 2) && !self.source.shared.eof.load(Ordering::Acquire) {
        return true;
      }
      // its plugins starting in the host (not for ever: then it plays, those dry)
      if self.fx.as_ref().is_some_and(|f| !f.ready()) && self.issued.elapsed() < FX_WAIT {
        return true;
      }
      if !self.look_ahead(pre, rate) {
        return true;
      }
      self.state = ST_PLAYING;
      self.shared.state.store(ST_PLAYING, Ordering::Relaxed);
      if !self.lead_known {
        self.lead_known = true;
        self.lead = self.source.shared.lead();
      }
      if self.shared.start_latency_us.load(Ordering::Relaxed) == 0 {
        let us = self.issued.elapsed().as_micros() as u64 + latency_us;
        self.shared.start_latency_us.store(us.max(1), Ordering::Relaxed);
      }
    }

    // channels in, outputs out: the default matrix follows them
    let ch = self.source.shared.channels();
    let outs = outs.clamp(1, MAXC);
    if !self.custom_mat && self.mat_dims != (ch, outs) {
      self.mat_dims = (ch, outs);
      default_mat(&mut self.mat, ch, outs);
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

    // 1. the stream's frames for the whole block
    let (got, ran_out) = self.pull(pre, frames, ch, rate);

    // 2. its effects, before the fader
    if let Some(fx) = self.fx.as_mut() {
      fx.process(pre, got, ch);
    }

    // the envelope from where the last block ended to where this one does
    let env = if self.envelope.is_empty() {
      (1.0, 1.0)
    } else {
      let to = envelope_gain(&self.envelope, self.play_elapsed());
      (std::mem::replace(&mut self.env_last, to), to)
    };
    self.mix(out, pre, got, ch, outs, env);

    // out of decoded sound before the end: the decoder fell behind (a gap was heard)
    if ran_out && self.splice.is_none() && !self.source.finished() {
      super::perf::UNDERRUNS.fetch_add(1, Ordering::Relaxed);
    }
    self.source.shared.read.store(self.src_read, Ordering::Relaxed);
    // the position heard: what the bus's own effects still hold back is not yet
    let held = bus_lat as f64 / rate as f64;
    let heard = self.play_elapsed() - held;
    self.shared.elapsed.store(heard.max(0.0).to_bits(), Ordering::Relaxed);
    self.shared.left.store(self.remaining().map_or(-1.0, |l| (l + held).max(0.0)).to_bits(), Ordering::Relaxed);
    self.step_speed(frames);
    self.shared.level_db.store(gain_to_db(self.level.value()).to_bits(), Ordering::Relaxed);
    if ran_out && self.splice.is_none() && self.source.finished() && self.tail_left == 0 {
      return false;
    }
    if self.stop_when_done && !self.level.is_ramping() {
      return false;
    }
    true
  }

  /// effects that delay the sound, on a file: their first `latency` frames go through them
  /// before the voice starts (their output dropped), so from then on what comes out is on
  /// time with the file. False while it waits (source not ready, host still processing)
  fn look_ahead(&mut self, pre: &mut [f32], rate: u32) -> bool {
    if self.prime == PRIME_DONE {
      return true;
    }
    let Some(fx) = self.fx.as_ref() else {
      self.prime = PRIME_DONE;
      return true;
    };
    let lat = fx.latency();
    // a live input cannot be read ahead (its effects' latency stays)
    if lat == 0 || self.source.live.is_some() {
      self.prime = PRIME_DONE;
      return true;
    }
    let late = self.issued.elapsed() >= FX_WAIT;
    if self.prime == PRIME_FED {
      if !fx.caught_up() && !late {
        return false;
      }
      self.prime = PRIME_DONE;
      return true;
    }
    let step = self.source.rate as f64 / rate as f64 * self.speed;
    let need = (lat as f64 * step) as usize + 8;
    if self.source.frames_ready() < need.min(self.source.capacity_frames() / 2) && !self.source.shared.eof.load(Ordering::Acquire) && !late {
      return false;
    }
    let ch = self.source.shared.channels();
    let chunk = fx.max_chunk().clamp(1, BLOCK);
    let mut fx = self.fx.take().unwrap();
    let mut left = lat;
    while left > 0 {
      let (got, _) = self.pull(pre, left.min(chunk), ch, rate);
      if got == 0 {
        break;
      }
      fx.process(pre, got, ch);
      left -= got;
    }
    self.fx = Some(fx);
    self.ahead_src = self.consumed;
    // the chain holds `lat` frames whatever was read ahead (a late start reads less): all
    // of them come out at the end
    self.tail_left = lat;
    self.prime = PRIME_FED;
    false
  }

  /// the stream's next `frames` frames into `pre` (`ch` wide), resampled when its rate or
  /// speed differs; once it has ended, silence while the effects' look-ahead empties.
  /// Returns the frames given and whether it ran out
  fn pull(&mut self, pre: &mut [f32], frames: usize, ch: usize, rate: u32) -> (usize, bool) {
    let step = self.source.rate as f64 / rate as f64 * self.speed;
    let mut got = 0;
    let mut ran_out = false;
    while got < frames {
      let frame = if step == 1.0 {
        match self.pop_frame(ch) {
          Some(f) => f,
          None => {
            ran_out = true;
            break;
          }
        }
      } else {
        while self.frac >= 1.0 {
          match self.pop_frame(ch) {
            Some(f) => {
              self.hist = [self.hist[1], self.hist[2], self.hist[3], f];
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
        let h = &self.hist;
        let mut f = [0f32; MAXC];
        for (c, v) in f.iter_mut().enumerate().take(ch) {
          // 4-point Hermite between hist[1] and hist[2]
          let (xm1, x0, x1, x2) = (h[0][c], h[1][c], h[2][c], h[3][c]);
          let c1 = 0.5 * (x1 - xm1);
          let c2 = xm1 - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
          let c3 = 0.5 * (x2 - xm1) + 1.5 * (x0 - x1);
          *v = ((c3 * t + c2) * t + c1) * t + x0;
        }
        f
      };
      pre[got * ch..got * ch + ch].copy_from_slice(&frame[..ch]);
      got += 1;
    }
    // the end: the effects' look-ahead still holds the last frames, pushed out by silence
    if ran_out && self.splice.is_none() && self.source.finished() && self.tail_left > 0 {
      let n = (frames - got).min(self.tail_left);
      pre[got * ch..(got + n) * ch].fill(0.0);
      got += n;
      self.tail_left -= n;
      ran_out = got < frames;
    }
    (got, ran_out)
  }

  /// level, fades, ducking, matrix, pan: `got` frames of `pre` added into the cue's outputs
  fn mix(&mut self, out: &mut [f32], pre: &[f32], got: usize, ch: usize, outs: usize, env: (f32, f32)) {
    let mut mat = [0f32; MAXC * MAXC];
    let mut done = 0;
    while done < got {
      let n = SUB.min(got - done);
      let (l0, l1) = self.level.advance(n);
      let (d0, d1) = if self.no_duck { (1.0, 1.0) } else { self.duck.advance(n) };
      let (p0, p1) = self.pan.advance(n);
      self.mat_fade.advance(n);
      self.mat_now(&mut mat);
      let at = |k: usize| env.0 + (env.1 - env.0) * (k as f32 / got.max(1) as f32);
      let g0 = l0 * d0 * self.trim * at(done);
      let g1 = l1 * d1 * self.trim * at(done + n);
      // on two outputs: StereoPannerNode law on the pair (same as the Web Audio engine)
      let pan = 0.5 * (p0 + p1);
      let panning = outs == 2 && pan != 0.0;
      let x = if pan <= 0.0 { pan + 1.0 } else { pan };
      let (gl, gr) = ((x * std::f32::consts::FRAC_PI_2).cos(), (x * std::f32::consts::FRAC_PI_2).sin());
      for i in 0..n {
        let frame = &pre[(done + i) * ch..(done + i) * ch + ch];
        let g = g0 + (g1 - g0) * (i as f32 / n as f32);
        let mut o = [0f32; MAXC];
        for (c, s) in frame.iter().enumerate() {
          let s = s * g;
          if s == 0.0 {
            continue;
          }
          let row = &mat[c * MAXC..c * MAXC + outs];
          for (ok, w) in o.iter_mut().zip(row) {
            *ok += s * w;
          }
        }
        if panning {
          let (l, r) = (o[0], o[1]);
          (o[0], o[1]) = if pan <= 0.0 { (l + r * gl, r * gr) } else { (l * gl, r + l * gr) };
        }
        let k = (done + i) * outs;
        for (dst, v) in out[k..k + outs].iter_mut().zip(o.iter()) {
          *dst += v;
        }
      }
      done += n;
    }
  }
}

/// peak meters of a bus: one per cue output
pub type Peaks = Arc<[AtomicU32; MAXC]>;

pub fn new_peaks() -> Peaks {
  Arc::new(std::array::from_fn(|_| AtomicU32::new(0)))
}

/// the voices of one bus, its volume and its audio patch
pub struct BusMixer {
  cmds: rtrb::Consumer<Cmd>,
  /// finished voices and spent sources, dropped off the audio thread
  trash: rtrb::Producer<Trash>,
  // boxed: a voice comes in and goes to the trash as the box it was made in (no move of
  // a large struct, no allocation on the audio thread)
  #[allow(clippy::vec_box)]
  voices: Vec<Box<Voice>>,
  volume: Param,
  routing: Box<Routing>,
  scratch: Vec<f32>,
  /// a voice's stream frames while its effects run
  pre: Vec<f32>,
  /// the bus's effects (on the cue outputs, before the bus volume and the patch)
  fx: Option<Box<Chain>>,
  /// latency alignment: a delay line (cue outputs interleaved), its length, write position
  align: Option<Box<[f32]>>,
  align_frames: usize,
  align_pos: usize,
  /// the latency of its effects, frames (the control side lines the buses up with it)
  pub fx_latency: Arc<AtomicU32>,
  pub peaks: Peaks,
}

impl BusMixer {
  pub fn new(cmds: rtrb::Consumer<Cmd>, trash: rtrb::Producer<Trash>, peaks: Peaks) -> Self {
    BusMixer { cmds, trash, voices: Vec::with_capacity(MAX_VOICES), volume: Param::new(1.0), routing: Routing::stereo(0), scratch: vec![0.0; BLOCK * MAXC], pre: vec![0.0; BLOCK * MAXC], fx: None, align: None, align_frames: 0, align_pos: 0, fx_latency: Arc::new(AtomicU32::new(0)), peaks }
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
        Cmd::Fade { id, spec, matrix } => {
          if let Some(v) = self.voice(id) {
            v.fade(&spec, matrix.as_deref(), rate);
          }
          if let Some(m) = matrix {
            let _ = self.trash.push(Trash::Matrix(m));
          }
        }
        Cmd::Duck { id, gain, seconds } => {
          if let Some(v) = self.voice(id) {
            v.duck.ramp_to(gain, (seconds.max(0.01) * rate as f64) as u64, Curve::Linear, 0.5, true);
          }
        }
        Cmd::Replace { id, source, elapsed, file_base } => {
          let spent = if let Some(v) = self.voice(id) {
            let old = std::mem::replace(&mut v.source, source);
            let pending = v.splice.take().map(|s| s.source);
            v.consumed = 0;
            v.src_read = 0;
            v.lead_known = false;
            // effects that delay the sound look ahead again from the new position
            v.prime = PRIME_NONE;
            v.ahead_src = 0;
            v.tail_left = 0;
            v.frac = 0.0;
            v.hist = [[0.0; MAXC]; 4];
            if v.state == ST_PLAYING {
              v.state = ST_WAITING;
              v.shared.state.store(ST_WAITING, Ordering::Relaxed);
            }
            // the new position is known now: no report of the old one while the source fills
            v.shared.elapsed.store(elapsed.to_bits(), Ordering::Relaxed);
            v.shared.seeks.fetch_add(1, Ordering::Release);
            // play time counts on from the new position
            v.play_base = elapsed;
            v.file_base = file_base;
            // seeking out of the end fade restores the level
            if v.end_fading && !v.manual_fade {
              v.end_fading = false;
              let vol = v.volume;
              v.level.ramp_to(vol, (rate / 20) as u64, Curve::Linear, 0.5, true);
            }
            [Some(old), pending]
          } else {
            [Some(source), None]
          };
          for s in spent.into_iter().flatten() {
            let _ = self.trash.push(Trash::Source(s));
          }
        }
        Cmd::Splice { id, source, at, devamp, base } => {
          let spent = if let Some(v) = self.voice(id) {
            // a replan: out of the end fade, as Replace (the end may have moved; it comes
            // again from the new plan if it is due)
            if base.is_some() && v.end_fading && !v.manual_fade {
              v.end_fading = false;
              let vol = v.volume;
              v.level.ramp_to(vol, (rate / 20) as u64, Curve::Linear, 0.5, true);
            }
            v.splice.replace(Splice { at, source, devamp, base }).map(|s| s.source)
          } else {
            Some(source)
          };
          if let Some(s) = spent {
            let _ = self.trash.push(Trash::Source(s));
          }
        }
        Cmd::Volume(db) => self.volume.ramp_to(db_to_gain(db), (rate / 50) as u64, Curve::Linear, 0.5, true),
        Cmd::Routing(r) => {
          let old = std::mem::replace(&mut self.routing, r);
          let _ = self.trash.push(Trash::Routing(old));
        }
        Cmd::Clear => {
          while let Some(v) = self.voices.pop() {
            Self::retire(&mut self.trash, v);
          }
        }
        Cmd::FxParam { id, slot, param, value } => {
          let fx = if id == BUS_ID { self.fx.as_mut() } else { self.voices.iter_mut().find(|v| v.id == id).and_then(|v| v.fx.as_mut()) };
          if let Some(fx) = fx {
            fx.set_param(slot as usize, param, value);
          }
        }
        Cmd::FxFade { id, fades } => {
          let fx = if id == BUS_ID { self.fx.as_mut() } else { self.voices.iter_mut().find(|v| v.id == id).and_then(|v| v.fx.as_mut()) };
          if let Some(fx) = fx {
            for f in fades.iter() {
              fx.fade(f);
            }
          }
          let _ = self.trash.push(Trash::FxFades(fades));
        }
        Cmd::Align { frames, line } => {
          if let Some(l) = line {
            if let Some(old) = self.align.replace(l) {
              let _ = self.trash.push(Trash::Line(old));
            }
            self.align_pos = 0;
          }
          let want = (frames as usize).min(ALIGN_MAX - 1);
          if want != self.align_frames {
            // a jump in the delay: start the line over in silence (a short dip, not a repeat)
            if let Some(l) = self.align.as_mut() {
              l.fill(0.0);
            }
            self.align_frames = want;
          }
        }
        Cmd::FxChain { id, chain } => {
          let chain = chain.filter(|c| !c.is_empty());
          let old = if id == BUS_ID {
            std::mem::replace(&mut self.fx, chain)
          } else if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
            std::mem::replace(&mut v.fx, chain)
          } else {
            chain
          };
          if let Some(c) = old {
            let _ = self.trash.push(Trash::Chain(c));
          }
        }
      }
    }
  }

  /// mixes the bus into `out` (device interleaved, `channels` wide) through its patch
  pub fn render(&mut self, out: &mut [f32], channels: usize, rate: u32, latency_us: u64) {
    self.apply(rate);
    let outs = self.routing.outputs;
    let frames = out.len() / channels;
    let mut done = 0;
    let mut peak = [0f32; MAXC];
    while done < frames {
      let n = BLOCK.min(frames - done);
      let buf = &mut self.scratch[..n * outs];
      buf.fill(0.0);
      // what this bus holds its sound back by (its effects, its alignment): the voices
      // report their position as heard
      let chain_lat = self.fx.as_ref().map_or(0, |f| f.latency());
      self.fx_latency.store(chain_lat as u32, Ordering::Relaxed);
      let bus_lat = chain_lat + self.align_frames;
      let mut i = 0;
      while i < self.voices.len() {
        let alive = self.voices[i].render(buf, n, outs, rate, latency_us, &mut self.pre, bus_lat);
        if let Some(s) = self.voices[i].spent.take() {
          let _ = self.trash.push(Trash::Source(s));
        }
        if alive {
          i += 1;
        } else {
          let v = self.voices.swap_remove(i);
          Self::retire(&mut self.trash, v);
        }
      }
      if let Some(fx) = self.fx.as_mut() {
        fx.process(buf, n, outs);
      }
      if self.align_frames > 0 {
        if let Some(line) = self.align.as_mut() {
          let len = line.len() / MAXC;
          for f in 0..n {
            let w = self.align_pos;
            let r = (w + len - self.align_frames) % len;
            for c in 0..outs {
              let x = buf[f * outs + c];
              line[w * MAXC + c] = x;
              buf[f * outs + c] = line[r * MAXC + c];
            }
            self.align_pos = (w + 1) % len;
          }
        }
      }
      let (v0, v1) = self.volume.advance(n);
      let routes = self.routing.routes();
      for f in 0..n {
        let g = v0 + (v1 - v0) * (f as f32 / n as f32);
        let frame = &mut buf[f * outs..(f + 1) * outs];
        for (p, s) in peak.iter_mut().zip(frame.iter_mut()) {
          *s *= g;
          *p = p.max(s.abs());
        }
        let o = (done + f) * channels;
        for &(from, ch, gain) in routes {
          let ch = ch as usize;
          if ch < channels {
            out[o + ch] += frame[from as usize] * gain;
          }
        }
      }
      done += n;
    }
    for (c, p) in peak.iter().enumerate().take(outs) {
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
  use crate::audio::matrix::{MatrixSpec, Route};
  use crate::audio::plan::PlanSpec;
  use crate::audio::source::tests::{frame_no, write_dc, write_ramp, write_wav};
  use crate::audio::source::Start;
  use std::time::Duration;

  fn mixer() -> (BusMixer, rtrb::Producer<Cmd>, rtrb::Consumer<Trash>) {
    let (tx, rx) = rtrb::RingBuffer::new(64);
    let (ttx, trx) = rtrb::RingBuffer::new(64);
    (BusMixer::new(rx, ttx, new_peaks()), tx, trx)
  }

  fn init(id: u32) -> VoiceInit {
    VoiceInit { id, volume_db: 0.0, trim_db: 0.0, pan: 0.0, fade_in: 0.0, fade_out: 0.0, speed: 1.0, matrix: None, no_duck: false, fx: None, envelope: Box::new([]) }
  }

  fn open(p: &str, spec: &PlanSpec) -> Box<Source> {
    let src = Box::new(Source::open(p, spec, Start::Fresh, 48000, 0));
    // wait for the decoder to fill the ring
    for _ in 0..500 {
      if src.frames_ready() >= START_FRAMES || src.shared.eof.load(Ordering::Acquire) {
        break;
      }
      std::thread::sleep(Duration::from_millis(2));
    }
    src
  }

  /// renders until the bus is silent and empty (at most `blocks` blocks of 480 frames)
  fn run(m: &mut BusMixer, blocks: usize) -> usize {
    let mut out = vec![0.0f32; 480 * 2];
    for b in 0..blocks {
      out.fill(0.0);
      m.render(&mut out, 2, 48000, 0);
      if !m.has_voices() {
        return b;
      }
      std::thread::sleep(Duration::from_millis(1));
    }
    blocks
  }

  /// the level of each device channel (max of |sample|) in `out`, `channels` wide
  fn levels(out: &[f32], channels: usize) -> Vec<f32> {
    (0..channels).map(|c| out.iter().skip(c).step_by(channels).fold(0f32, |a, v| a.max(v.abs()))).collect()
  }

  #[test]
  fn plays_to_the_end_and_retires_the_voice() {
    let p = write_wav(48000, 0.5);
    let (mut m, mut tx, mut trash) = mixer();
    let (v, shared) = Voice::new(init(1), open(&p, &PlanSpec::plain(0.0, 0.0)), 48000);
    tx.push(Cmd::Add(v)).ok();
    let mut out = vec![0.0f32; 480 * 2];
    m.render(&mut out, 2, 48000, 0);
    assert!(out.iter().any(|s| s.abs() > 0.1));
    run(&mut m, 200);
    assert!(!m.has_voices());
    assert_eq!(shared.state.load(Ordering::Relaxed), ST_ENDED);
    assert!((shared.elapsed() - 0.5).abs() < 0.01, "{}", shared.elapsed());
    assert!(trash.pop().is_ok());
  }

  #[test]
  fn routes_to_the_chosen_channels() {
    let p = write_wav(48000, 1.0);
    let (mut m, mut tx, _trash) = mixer();
    tx.push(Cmd::Routing(Routing::stereo(2))).ok();
    tx.push(Cmd::Add(Voice::new(init(1), open(&p, &PlanSpec::plain(0.0, 0.0)), 48000).0)).ok();
    let mut out = vec![0.0f32; 256 * 4];
    m.render(&mut out, 4, 48000, 0);
    let l = levels(&out, 4);
    assert_eq!((l[0], l[1]), (0.0, 0.0));
    assert!(l[2] > 0.1 && l[3] > 0.1);
  }

  #[test]
  fn a_patch_sends_outputs_anywhere_on_the_device() {
    // 4 cue outputs; output 1 → channels 5 and 8, output 3 → channel 2 at -6 dB
    let p = write_dc(48000, 0.5, &[0.1, 0.2, 0.3, 0.4]);
    let (mut m, mut tx, _trash) = mixer();
    let routes = [Route { out: 0, ch: 4, db: 0.0 }, Route { out: 0, ch: 7, db: 0.0 }, Route { out: 2, ch: 1, db: -6.0 }];
    tx.push(Cmd::Routing(Routing::new(4, &routes))).ok();
    tx.push(Cmd::Add(Voice::new(init(1), open(&p, &PlanSpec::plain(0.0, 0.0)), 48000).0)).ok();
    let mut out = vec![0.0f32; 256 * 8];
    m.render(&mut out, 8, 48000, 0);
    let l = levels(&out, 8);
    assert!((l[4] - 0.1).abs() < 0.01 && (l[7] - 0.1).abs() < 0.01, "{l:?}");
    assert!((l[1] - 0.3 * 0.501).abs() < 0.01, "{l:?}");
    assert_eq!((l[0], l[2], l[3], l[5], l[6]), (0.0, 0.0, 0.0, 0.0, 0.0));
  }

  #[test]
  fn a_matrix_sends_file_channels_to_cue_outputs() {
    // 4-channel file, 2 outputs: channel 3 → output 1, channel 1 → output 2 at half gain
    let p = write_dc(48000, 0.5, &[0.1, 0.2, 0.3, 0.4]);
    let (mut m, mut tx, _trash) = mixer();
    let spec = MatrixSpec { rows: 4, cols: 2, gains: vec![0.0, 0.5, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0] };
    let (v, _) = Voice::new(VoiceInit { matrix: Some(spec.to_mat()), ..init(1) }, open(&p, &PlanSpec::plain(0.0, 0.0)), 48000);
    tx.push(Cmd::Add(v)).ok();
    let mut out = vec![0.0f32; 256 * 2];
    m.render(&mut out, 2, 48000, 0);
    let l = levels(&out, 2);
    assert!((l[0] - 0.3).abs() < 0.01 && (l[1] - 0.05).abs() < 0.01, "{l:?}");
  }

  #[test]
  fn a_multichannel_file_keeps_the_front_pair_by_default() {
    let p = write_dc(48000, 0.5, &[0.1, 0.2, 0.3, 0.4, 0.5, 0.6]);
    let (mut m, mut tx, _trash) = mixer();
    tx.push(Cmd::Add(Voice::new(init(1), open(&p, &PlanSpec::plain(0.0, 0.0)), 48000).0)).ok();
    let mut out = vec![0.0f32; 256 * 2];
    m.render(&mut out, 2, 48000, 0);
    let l = levels(&out, 2);
    assert!((l[0] - 0.1).abs() < 0.01 && (l[1] - 0.2).abs() < 0.01, "{l:?}");
    // on six outputs, one channel each
    let (mut m, mut tx, _trash) = mixer();
    let routes: Vec<Route> = (0..6).map(|i| Route { out: i, ch: i, db: 0.0 }).collect();
    tx.push(Cmd::Routing(Routing::new(6, &routes))).ok();
    tx.push(Cmd::Add(Voice::new(init(1), open(&p, &PlanSpec::plain(0.0, 0.0)), 48000).0)).ok();
    let mut out = vec![0.0f32; 256 * 6];
    m.render(&mut out, 6, 48000, 0);
    let l = levels(&out, 6);
    for (c, v) in l.iter().enumerate() {
      assert!((v - 0.1 * (c + 1) as f32).abs() < 0.01, "{l:?}");
    }
  }

  #[test]
  fn a_matrix_fade_moves_the_crosspoints() {
    // mono file, 2 outputs: from both outputs to the second only, in 0.1 s
    let p = write_dc(48000, 1.0, &[0.5]);
    let (mut m, mut tx, _trash) = mixer();
    tx.push(Cmd::Add(Voice::new(init(4), open(&p, &PlanSpec::plain(0.0, 0.0)), 48000).0)).ok();
    let spec = FadeSpec { duration: 0.1, curve: Curve::Linear, intensity: 0.5, relative: false, level: None, pan: None, stop_when_done: false, rate: None, ride: false };
    let to = MatrixSpec { rows: 1, cols: 2, gains: vec![0.0, 1.0] };
    let mut out = vec![0.0f32; 480 * 2];
    m.render(&mut out, 2, 48000, 0);
    assert!((levels(&out, 2)[0] - 0.5).abs() < 0.01);
    tx.push(Cmd::Fade { id: 4, spec, matrix: Some(to.to_mat()) }).ok();
    for _ in 0..12 {
      out.fill(0.0);
      m.render(&mut out, 2, 48000, 0);
    }
    let l = levels(&out, 2);
    assert!(l[0] < 0.001 && (l[1] - 0.5).abs() < 0.01, "{l:?}");
  }

  #[test]
  fn a_stop_fade_ends_the_voice() {
    let p = write_wav(48000, 5.0);
    let (mut m, mut tx, _trash) = mixer();
    let (v, shared) = Voice::new(init(7), open(&p, &PlanSpec::plain(0.0, 0.0)), 48000);
    tx.push(Cmd::Add(v)).ok();
    tx.push(Cmd::Stop { id: 7, fade: 0.05 }).ok();
    let mut out = vec![0.0f32; 480 * 2];
    for _ in 0..20 {
      out.fill(0.0);
      m.render(&mut out, 2, 48000, 0);
    }
    assert_eq!(shared.state.load(Ordering::Relaxed), ST_ENDED);
    assert!(out.iter().all(|s| *s == 0.0));
  }

  #[test]
  fn double_speed_halves_the_play_time() {
    let p = write_wav(48000, 0.5);
    let (mut m, mut tx, _trash) = mixer();
    let (v, shared) = Voice::new(VoiceInit { speed: 2.0, ..init(2) }, open(&p, &PlanSpec::plain(0.0, 0.0)), 48000);
    tx.push(Cmd::Add(v)).ok();
    // 0.25 s = 25 blocks of 480 frames, plus the waiting block
    let blocks = run(&mut m, 200);
    assert!((24..=28).contains(&blocks), "{blocks}");
    assert!((shared.elapsed() - 0.25).abs() < 0.01, "{}", shared.elapsed());
  }

  #[test]
  fn a_speed_change_counts_play_time_from_there() {
    let p = write_wav(48000, 1.0);
    let (mut m, mut tx, _trash) = mixer();
    let (v, shared) = Voice::new(init(5), open(&p, &PlanSpec::plain(0.0, 0.0)), 48000);
    tx.push(Cmd::Add(v)).ok();
    // 0.25 s at normal speed (and the waiting block)
    run(&mut m, 26);
    let before = shared.elapsed();
    let spec = FadeSpec { duration: 0.0, curve: Curve::Linear, intensity: 0.5, relative: false, level: None, pan: None, stop_when_done: false, rate: Some(2.0), ride: true };
    tx.push(Cmd::Fade { id: 5, spec, matrix: None }).ok();
    let mut out = vec![0.0f32; 480 * 2];
    m.render(&mut out, 2, 48000, 0);
    m.render(&mut out, 2, 48000, 0);
    // the rest of the file in half its time
    let left = shared.left().unwrap();
    assert!((left - (1.0 - before) / 2.0).abs() < 0.03, "{before} {left}");
    run(&mut m, 200);
    assert!((shared.elapsed() - (before + (1.0 - before) / 2.0)).abs() < 0.03, "{before} {}", shared.elapsed());
  }

  #[test]
  fn an_envelope_shapes_the_level_over_the_cue() {
    let pts = [EnvPoint { t: 0.0, db: 0.0 }, EnvPoint { t: 0.2, db: -60.0 }];
    assert_eq!(envelope_gain(&pts, -1.0), 1.0);
    assert!((envelope_gain(&pts, 0.1) - db_to_gain(-30.0)).abs() < 1e-6);
    assert!((envelope_gain(&pts, 5.0) - db_to_gain(-60.0)).abs() < 1e-6);
    assert_eq!(envelope_gain(&[], 1.0), 1.0);

    let p = write_wav(48000, 0.5);
    let (mut m, mut tx, _trash) = mixer();
    let (v, _) = Voice::new(VoiceInit { envelope: Box::new(pts), ..init(8) }, open(&p, &PlanSpec::plain(0.0, 0.0)), 48000);
    tx.push(Cmd::Add(v)).ok();
    let mut out = vec![0.0f32; 480 * 2];
    let mut level = Vec::new();
    for _ in 0..40 {
      out.fill(0.0);
      m.render(&mut out, 2, 48000, 0);
      level.push(levels(&out, 2)[0]);
      std::thread::sleep(Duration::from_millis(1));
    }
    // full at the start, about half way down (in dB) at 0.1 s, silent after 0.2 s
    let started = level.iter().position(|l| *l > 0.0).unwrap();
    assert!(level[started] > 0.4, "{level:?}");
    assert!(level[started + 30] < 0.001, "{level:?}");
  }

  #[test]
  fn a_ridden_level_keeps_the_fade_out() {
    let p = write_wav(48000, 0.5);
    let (mut m, mut tx, _trash) = mixer();
    let (v, _shared) = Voice::new(VoiceInit { fade_out: 0.2, ..init(6) }, open(&p, &PlanSpec::plain(0.0, 0.0)), 48000);
    tx.push(Cmd::Add(v)).ok();
    let spec = FadeSpec { duration: 0.0, curve: Curve::Linear, intensity: 0.5, relative: false, level: Some(-6.0), pan: None, stop_when_done: false, rate: None, ride: true };
    tx.push(Cmd::Fade { id: 6, spec, matrix: None }).ok();
    let mut out = vec![0.0f32; 480 * 2];
    let mut last = Vec::new();
    for _ in 0..60 {
      out.fill(0.0);
      m.render(&mut out, 2, 48000, 0);
      last.push(levels(&out, 2)[0]);
      std::thread::sleep(Duration::from_millis(1));
    }
    // -6 dB in the middle, then down to nothing in the last 0.2 s
    assert!((last[10] - 0.5 * 0.501).abs() < 0.02, "{}", last[10]);
    let tail = last.iter().rev().find(|l| **l > 0.0).copied().unwrap_or(0.0);
    assert!(tail < 0.05, "{tail}");
  }

  #[test]
  fn a_splice_switches_source_at_its_frame() {
    // endless loop of 0.1 s; devamp splices to "nothing left" after the first pass
    let p = write_wav(48000, 1.0);
    let spec = PlanSpec { play_count: 0, ..PlanSpec::plain(0.0, 0.1) };
    let (mut m, mut tx, _trash) = mixer();
    let (v, shared) = Voice::new(init(3), open(&p, &spec), 48000);
    tx.push(Cmd::Add(v)).ok();
    let mut plan = spec.build(1.0);
    plan.next();
    plan.devamp(false);
    tx.push(Cmd::Splice { id: 3, source: Box::new(Source::open(&p, &spec, Start::Continue(plan), 48000, 0)), at: 4800, devamp: true, base: None }).ok();
    let blocks = run(&mut m, 200);
    assert!(blocks <= 12, "{blocks}");
    assert_eq!(shared.splices.load(Ordering::Relaxed), 1);
    assert!((shared.elapsed() - 0.1).abs() < 0.011, "{}", shared.elapsed());
  }

  /// a plan edited while it plays taken without a gap (AudioEngine's seamless replan): the
  /// pass heard plays on, a source under the new plan takes over at its frame
  #[test]
  fn a_replan_splice_has_no_gap() {
    let p = write_ramp(48000, 48000);
    let play = |old: PlanSpec, new: PlanSpec, later: bool| -> (Vec<i64>, f64, f64) {
      let (mut m, mut tx, _trash) = mixer();
      let (v, shared) = Voice::new(init(1), open(&p, &old), 48000);
      tx.push(Cmd::Add(v)).ok();
      let mut plan = new.build(1.0);
      let (start, base) = if later {
        // the end moved later: the rest of the segment from the old end (0.3)
        plan.restart_at(0.3);
        (Start::Resume(plan, 0.3), 0.3)
      } else {
        // the end moved earlier: the pass is cut at the new end (0.3), nothing follows
        plan.restart_at(0.1);
        (Start::Continue(plan), 0.3)
      };
      let mut all = Vec::new();
      let (mut last_elapsed, mut left) = (0.0, -1.0);
      for i in 0..400 {
        if i == 5 {
          tx.push(Cmd::Splice { id: 1, source: Box::new(Source::open(&p, &new, start.clone(), 48000, 0)), at: 14400, devamp: false, base: Some(base) }).ok();
        }
        let mut out = vec![0.0f32; 480 * 2];
        m.render(&mut out, 2, 48000, 0);
        all.extend(out.iter().step_by(2).map(|v| frame_no(*v)));
        if i == 8 {
          // what is left counts the new plan already
          left = shared.left().unwrap_or(-1.0) + shared.elapsed();
        }
        if shared.state.load(Ordering::Relaxed) == ST_PLAYING {
          last_elapsed = shared.elapsed();
        }
        if !m.has_voices() {
          break;
        }
        std::thread::sleep(Duration::from_millis(1));
      }
      let first = all.iter().position(|f| *f != 0).unwrap_or(0);
      (all[first.saturating_sub(1)..].to_vec(), last_elapsed, left)
    };
    for (old_end, new_end, later) in [(0.3, 0.5, true), (0.5, 0.3, false)] {
      let (frames, elapsed, left) = play(PlanSpec::plain(0.0, old_end), PlanSpec::plain(0.0, new_end), later);
      let n = (new_end * 48000.0) as i64;
      let expect: Vec<i64> = (0..n).collect();
      assert_eq!(&frames[..n as usize], &expect[..], "{old_end} → {new_end}");
      assert!(frames[n as usize..].iter().all(|f| *f == 0), "{old_end} → {new_end}: nothing after the new end");
      assert!((elapsed - new_end).abs() < 0.011, "{old_end} → {new_end}: elapsed {elapsed}");
      assert!((left - new_end).abs() < 0.011, "{old_end} → {new_end}: length {left}");
    }
  }

  /// every frame a voice plays, as frame numbers of a ramp file (left output)
  fn frames_played(p: &str, fx: Option<Box<Chain>>) -> (Vec<i64>, f64) {
    let (mut m, mut tx, _trash) = mixer();
    let (v, shared) = Voice::new(VoiceInit { fx, ..init(1) }, open(p, &PlanSpec::plain(0.0, 0.0)), 48000);
    tx.push(Cmd::Add(v)).ok();
    let mut all = Vec::new();
    let mut last_elapsed = 0.0;
    for _ in 0..400 {
      let mut out = vec![0.0f32; 480 * 2];
      m.render(&mut out, 2, 48000, 0);
      all.extend(out.iter().step_by(2).map(|v| frame_no(*v)));
      if shared.state.load(Ordering::Relaxed) == ST_PLAYING {
        last_elapsed = shared.elapsed();
      }
      if !m.has_voices() {
        break;
      }
      std::thread::sleep(Duration::from_millis(1));
    }
    // from the first sound on
    let first = all.iter().position(|f| *f != 0).unwrap_or(0);
    (all[first.saturating_sub(1)..].to_vec(), last_elapsed)
  }

  /// effects that delay the sound (a limiter's look-ahead) on a file: the voice reads ahead
  /// by their latency, so what comes out is the file on time, end included
  #[test]
  fn effects_with_latency_stay_on_time() {
    let p = write_ramp(48000, 24000);
    let (plain, _) = frames_played(&p, None);
    // ceiling at 0 dB: the ramp is never limited, only delayed by the look-ahead
    let spec: Vec<crate::audio::fx::FxSpec> = vec![serde_json::from_str(r#"{"id":"l","kind":"limiter","params":{"ceiling":0}}"#).unwrap()];
    let chain = Box::new(Chain::build(&spec, 1, 48000, 0, None, "t"));
    assert!(chain.latency() > 0);
    let (with_fx, elapsed) = frames_played(&p, Some(chain));
    // the same frames in the same order: no delay, no frame lost at the end
    let n = plain.iter().rposition(|f| *f != 0).unwrap() + 1;
    assert_eq!(&with_fx[..n], &plain[..n]);
    assert!(with_fx[n..].iter().all(|f| *f == 0));
    // the position is the one heard (not the frames read ahead)
    assert!(elapsed <= 0.5 + 1e-6, "{elapsed}");
  }

  /// a cue with a plugin in the host process (CueRider Send passes its sound on): read ahead
  /// by the host's delay, it plays on time, sample for sample
  #[test]
  fn a_plugin_in_the_host_stays_on_time() {
    let _heavy = crate::audio::HEAVY_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let dll = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/daw-plugin/release/cuerider_clap.dll");
    if !dll.exists() || !crate::audio::fx::ext::host_included() {
      return;
    }
    let p = write_ramp(48000, 24000);
    let (plain, _) = frames_played(&p, None);
    let host = crate::audio::fx::ext::FxHost::new();
    let spec: Vec<crate::audio::fx::FxSpec> = vec![serde_json::from_value(serde_json::json!({
      "id": "s", "kind": "clap", "clap": { "path": dll.to_string_lossy(), "pluginId": "org.cuerider.send" }
    }))
    .unwrap()];
    let chain = Box::new(Chain::build(&spec, 1, 48000, 480, Some(&host), "cue:t"));
    let t = std::time::Instant::now();
    while !chain.ready() && t.elapsed() < Duration::from_secs(10) {
      std::thread::sleep(Duration::from_millis(10));
    }
    assert!(chain.ready());
    assert!(chain.latency() >= 480);
    let wet = chain.wet_counters();
    let (with_fx, _) = frames_played(&p, Some(chain));
    let n = plain.iter().rposition(|f| *f != 0).unwrap() + 1;
    assert_eq!(&with_fx[..n], &plain[..n]);
    // and it came through the plugin (not the dry fallback): the test plays ten times
    // faster than real time, so under load the host may not keep up all the way
    let w = wet[0].load(std::sync::atomic::Ordering::Relaxed) as usize;
    assert!(w * 3 > n, "{w} of {n} frames through the plugin");
  }

  #[test]
  fn a_bus_is_delayed_to_line_up() {
    let p = write_dc(48000, 0.5, &[0.5]);
    let (mut m, mut tx, _trash) = mixer();
    let (v, _) = Voice::new(init(1), open(&p, &PlanSpec::plain(0.0, 0.0)), 48000);
    tx.push(Cmd::Align { frames: 100, line: Some(vec![0f32; ALIGN_MAX * MAXC].into_boxed_slice()) }).ok();
    tx.push(Cmd::Add(v)).ok();
    let mut out = vec![0.0f32; 480 * 2];
    m.render(&mut out, 2, 48000, 0);
    let first = out.iter().step_by(2).position(|v| v.abs() > 0.1).unwrap();
    assert_eq!(first, 100);
  }
}
