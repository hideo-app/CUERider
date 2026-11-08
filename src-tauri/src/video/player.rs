//! One video bus: a thread drawing its layers (videos, held last frames, texts, same rules
//! as the web output page, src/output/main.ts) either into a plain Win32 window at the
//! monitor's refresh rate, or offscreen into an NDI source at its own frame rate.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_F4, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::decode::{Cmd, Decoder, Frame, Item};
use super::geometry::{place, GeoRamps, Geometry};
use super::gpu::{Gpu, ImageTex, Rect, Source, VideoTex};
use super::image::{self, Picture};
use super::text::{parse_color, TextImage, TextRenderer, TextSpec};
use super::ndi;
use super::obs_share;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use super::{ClockRef, Fade, Fit, FromOutput, Msg, Opts, Screen, TextStyle, ToOutput};
use crate::audio::mixer::{VoiceShared, ST_ENDED, ST_PLAYING};

/// the longest a bus with nothing to draw sleeps between looks at its window's messages
/// (the UI's messages wake it at once)
const IDLE_WAIT: Duration = Duration::from_millis(50);

type Emit = Box<dyn Fn(FromOutput) + Send>;
type ClockFn = Box<dyn Fn(u32) -> Option<Arc<VoiceShared>> + Send>;

/// what a video bus draws into
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
  Window,
  Ndi { width: u32, height: u32, fps: u32 },
  /// the CueRider OBS plugin's source: shared textures
  Obs { width: u32, height: u32, fps: u32 },
}

/// start the thread of a video bus; dropping the sender ends it
pub fn start(kind: Kind, id: String, name: String, emit: Emit, clock: ClockFn) -> Option<Sender<Msg>> {
  let (tx, rx) = mpsc::channel();
  let (ok_tx, ok_rx) = mpsc::channel();
  thread::Builder::new()
    .name(format!("cuerider-video-{id}"))
    .spawn(move || {
      let player = match kind {
        Kind::Window => Window::create(&name).map(|win| Player::new(Some(win), None, id, name, emit, clock)),
        Kind::Ndi { width, height, fps } => Ok(Player::new(None, Some(NdiOut::new(width, height, fps)), id, name, emit, clock)),
        Kind::Obs { width, height, fps } => Ok(Player::new_obs(id, name, width, height, fps, emit, clock)),
      };
      match player {
        Ok(p) => {
          let _ = ok_tx.send(true);
          p.run(rx);
        }
        Err(e) => {
          log::error!("video output window: {e}");
          let _ = ok_tx.send(false);
        }
      }
    })
    .ok()?;
  if ok_rx.recv().unwrap_or(false) {
    Some(tx)
  } else {
    None
  }
}

// ------------------------------------------------------------------ ramps

/// the shape of a picture ramp: as the Fade cue's curves (src/engine/curves.ts)
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Shape {
  Linear,
  /// S-curve (CSS "ease" for text fades in and out)
  Smooth,
  /// parametric: intensity 0…1 (0.5 ≈ equal power)
  Param(f64),
}

impl Shape {
  /// a Fade cue's curve ("scurve", "linear", "parametric")
  pub(crate) fn of(curve: Option<&str>, intensity: Option<f64>, default: Shape) -> Shape {
    match curve {
      Some("linear") => Shape::Linear,
      Some("scurve") => Shape::Smooth,
      Some("parametric") => Shape::Param(intensity.unwrap_or(0.5).clamp(0.0, 1.0)),
      _ => default,
    }
  }

  fn at(self, k: f64, rising: bool) -> f64 {
    match self {
      Shape::Linear => k,
      Shape::Smooth => k * k * (3.0 - 2.0 * k),
      Shape::Param(i) => {
        let p = 2f64.powf((0.5 - i) * 4.0);
        let half = std::f64::consts::FRAC_PI_2;
        let base = if rising { (k * half).sin() } else { 1.0 - (k * half).cos() };
        base.max(0.0).powf(p)
      }
    }
  }
}

#[derive(Clone, Copy)]
pub(crate) struct Ramp {
  from: f64,
  to: f64,
  start: Instant,
  secs: f64,
  shape: Shape,
}

impl Ramp {
  fn fixed(v: f64) -> Ramp {
    Ramp { from: v, to: v, start: Instant::now(), secs: 0.0, shape: Shape::Linear }
  }
  /// `ease`: its own fades (in, out) are smooth (text) rather than linear (video)
  pub(crate) fn fixed_ease(v: f64, ease: bool) -> Ramp {
    Ramp { from: v, to: v, start: Instant::now(), secs: 0.0, shape: if ease { Shape::Smooth } else { Shape::Linear } }
  }
  pub(crate) fn value(&self, now: Instant) -> f64 {
    if self.secs <= 0.0 {
      return self.to;
    }
    let k = (now.saturating_duration_since(self.start).as_secs_f64() / self.secs).clamp(0.0, 1.0);
    self.from + (self.to - self.from) * self.shape.at(k, self.to > self.from)
  }
  /// to `to` in `secs` with the ramp's own shape
  pub(crate) fn go(&mut self, to: f64, secs: f64, now: Instant) {
    let shape = self.base_shape();
    self.go_shaped(to, secs, now, shape);
  }
  /// to `to` in `secs` along `shape` (a Fade cue's curve)
  pub(crate) fn go_shaped(&mut self, to: f64, secs: f64, now: Instant, shape: Shape) {
    let base = self.base_shape();
    *self = Ramp { from: self.value(now), to, start: now, secs: secs.max(0.0), shape };
    // its own later fades keep their usual shape
    if secs <= 0.0 {
      self.shape = base;
    }
  }
  fn base_shape(&self) -> Shape {
    if self.shape == Shape::Smooth { Shape::Smooth } else { Shape::Linear }
  }
}

// ------------------------------------------------------------------ video layers

struct Clock {
  shared: Arc<VoiceShared>,
  offset: f64,
  /// last value read and when it changed (the mixer updates it once per audio block)
  seen: f64,
  seen_at: Instant,
}

struct VideoLayer {
  iid: String,
  z: u64,
  dec: Option<Decoder>,
  tex: Option<VideoTex>,
  /// visible size and pixel aspect of the frame in `tex`
  shape: (u32, u32, f64),
  queue: VecDeque<Frame>,
  /// generation of frames wanted (bumped by each seek)
  gen: u32,
  opts: Opts,
  fit: Fit,
  hold: bool,
  explicit_stop: bool,
  opacity: Ramp,
  /// opacity the cue asks for (relative fades start from it)
  nominal: f64,
  /// position, scale, rotation, crop, layer
  geo: GeoRamps,
  fade_in_pending: bool,
  clock: Option<Clock>,
  /// the sound voice to follow, until the engine has it (it starts a moment later)
  clock_ref: Option<ClockRef>,
  clock_until: Instant,
  /// a frame arrived since the decoder (re)started
  got_frame: bool,
  /// own clock (no sound voice to follow): play time and when it was last advanced
  own_p: f64,
  own_at: Instant,
  own_running: bool,
  paused: bool,
  rate: Ramp,
  /// cue seconds = p / rate + c_offset (moved by seeks)
  c_offset: f64,
  seek_time: Option<f64>,
  /// after a seek the picture waits for the sound to get there
  freeze: Option<(f64, Instant)>,
  started: bool,
  total: Option<f64>,
  end_p: Option<f64>,
  slice_ends: Vec<f64>,
  finish_at: Option<Instant>,
  end_fading: bool,
  manual_fade: bool,
  shown_first: bool,
  last_p: f64,
  last_status: Instant,
}

enum Event {
  FirstFrame,
  Status(f64, f64),
  SliceEnd,
  Error(String),
  Finished,
}

impl VideoLayer {
  #[allow(clippy::too_many_arguments)]
  fn new(iid: String, z: u64, file: String, opts: Opts, fit: Fit, hold: bool, opacity: f64, clock_ref: Option<ClockRef>, geometry: Geometry) -> VideoLayer {
    let now = Instant::now();
    let rate = opts.rate();
    let dec = Decoder::spawn(file, opts.plan(), opts.offset.unwrap_or(0.0), rate);
    let fade_in = opts.fade_picture == Some(true) && opts.fade_in > 0.0;
    VideoLayer {
      iid,
      z,
      dec: Some(dec),
      tex: None,
      shape: (1, 1, 1.0),
      queue: VecDeque::new(),
      gen: 0,
      fit,
      hold,
      explicit_stop: false,
      opacity: Ramp::fixed(if fade_in { 0.0 } else { opacity }),
      nominal: opacity.clamp(0.0, 1.0),
      geo: GeoRamps::new(geometry, false),
      fade_in_pending: fade_in,
      clock: None,
      clock_ref,
      clock_until: now + Duration::from_secs(3),
      got_frame: false,
      own_p: 0.0,
      own_at: now,
      own_running: false,
      paused: false,
      rate: Ramp::fixed(rate),
      c_offset: 0.0,
      seek_time: None,
      freeze: None,
      started: false,
      total: None,
      end_p: None,
      slice_ends: Vec::new(),
      finish_at: None,
      end_fading: false,
      manual_fade: false,
      shown_first: false,
      last_p: 0.0,
      last_status: now,
      opts,
    }
  }

  fn base_rate(&self) -> f64 {
    self.opts.rate()
  }

  fn recycle(&self, f: Frame) {
    if let Some(d) = &self.dec {
      d.recycle(f.data);
    }
  }

  /// cue seconds of the sound this picture follows (None: own clock)
  fn clock_time(&mut self, now: Instant) -> Option<f64> {
    let c = self.clock.as_mut()?;
    let state = c.shared.state.load(Ordering::Relaxed);
    if state == ST_ENDED {
      return None;
    }
    let v = c.shared.elapsed();
    if v != c.seen {
      c.seen = v;
      c.seen_at = now;
    }
    // between two audio blocks the sound keeps moving
    let ahead = if state == ST_PLAYING { now.saturating_duration_since(c.seen_at).as_secs_f64().min(0.06) } else { 0.0 };
    Some(v + ahead + c.offset)
  }

  fn waiting_clock(&self, now: Instant) -> bool {
    self.clock.is_none() && self.clock_ref.is_some() && now < self.clock_until
  }

  /// play time to show now (None before the decoder has started)
  fn position(&mut self, now: Instant) -> Option<f64> {
    if !self.started {
      return None;
    }
    if self.waiting_clock(now) {
      // the first frame waits for its sound
      self.own_at = now;
      return Some(self.own_p);
    }
    let rate = self.base_rate();
    if let Some(c) = self.clock_time(now) {
      if let Some((target, deadline)) = self.freeze {
        if (c - target).abs() < 0.25 || now >= deadline {
          self.freeze = None;
        } else {
          return Some(self.own_p);
        }
      }
      let p = (c - self.c_offset) * rate;
      self.own_p = p;
      self.own_at = now;
      return Some(p);
    }
    if self.clock.take().is_some() {
      // the sound ended first: carry on alone from here
      self.own_running = true;
      self.own_at = now;
    }
    if !self.own_running && self.got_frame && (self.queue.len() >= 3 || self.end_p.is_some()) {
      // own clock starts with a few frames ready (opening the file takes a moment)
      self.own_running = true;
      self.own_at = now;
    }
    if self.own_running && !self.paused {
      let dt = now.saturating_duration_since(self.own_at).as_secs_f64();
      self.own_p += dt * self.rate.value(now);
    }
    self.own_at = now;
    Some(self.own_p)
  }

  fn elapsed_of(&self, p: f64) -> f64 {
    p / self.base_rate() + self.c_offset
  }

  fn tick(&mut self, gpu: &Gpu, now: Instant, out: &mut Vec<Event>) {
    if self.dec.is_none() {
      return;
    }
    // what the decoder has
    loop {
      if self.queue.len() >= 3 {
        break;
      }
      let item = match self.dec.as_ref().unwrap().rx.try_recv() {
        Ok(i) => i,
        Err(TryRecvError::Empty) => break,
        Err(TryRecvError::Disconnected) => {
          if self.end_p.is_none() {
            self.end_p = Some(self.last_p);
          }
          break;
        }
      };
      match item {
        Item::Started { gen, p0, total, hardware } if gen == self.gen => {
          if gen == 0 {
            log::info!("video {}: {} decoding", self.iid, if hardware { "hardware" } else { "software" });
          }
          self.started = true;
          self.own_p = p0;
          self.own_at = now;
          self.own_running = false;
          self.got_frame = false;
          self.total = total;
          self.end_p = None;
          if let Some(t) = self.seek_time.take() {
            self.c_offset = t - p0 / self.base_rate();
            if self.clock.is_some() {
              self.freeze = Some((t, now + Duration::from_millis(1000)));
            }
          }
        }
        Item::Frame(f) if f.gen == self.gen => {
          self.got_frame = true;
          self.queue.push_back(f);
        }
        Item::Frame(f) => self.recycle(f),
        Item::Cut { from } => {
          let (keep, drop): (VecDeque<Frame>, VecDeque<Frame>) = self.queue.drain(..).partition(|f| f.p < from);
          self.queue = keep;
          drop.into_iter().for_each(|f| self.recycle(f));
        }
        Item::Total(t) => self.total = t,
        Item::SliceEnd(p) => self.slice_ends.push(p),
        Item::End { gen, p } if gen == self.gen => self.end_p = Some(p),
        Item::Error(e) => {
          out.push(Event::Error(e));
          out.push(Event::Finished);
          return;
        }
        _ => {}
      }
    }

    let Some(p) = self.position(now) else { return };
    self.last_p = p;
    // the frame due now
    while self.queue.len() >= 2 && self.queue[1].p <= p + 0.002 {
      let f = self.queue.pop_front().unwrap();
      self.recycle(f);
    }
    if self.queue.front().is_some_and(|f| f.p <= p + 0.004) {
      let f = self.queue.pop_front().unwrap();
      let fits = self.tex.as_ref().is_some_and(|t| t.w == f.w && t.h == f.h);
      if !fits {
        self.tex = gpu.video_texture(f.w, f.h).map_err(|e| log::error!("video texture: {e}")).ok();
      }
      if let Some(t) = self.tex.as_mut() {
        gpu.upload(t, &f.data, f.bt709, f.full_range);
        self.shape = (f.vw, f.vh, f.par);
      }
      self.recycle(f);
      if !self.shown_first {
        self.shown_first = true;
        out.push(Event::FirstFrame);
        if self.fade_in_pending {
          self.fade_in_pending = false;
          self.opacity = Ramp { from: 0.0, to: self.nominal, start: now, secs: self.opts.fade_in, shape: Shape::Linear };
        }
      }
    }

    // devamped slices left
    let before = self.slice_ends.len();
    self.slice_ends.retain(|e| p < *e - 0.001);
    for _ in self.slice_ends.len()..before {
      out.push(Event::SliceEnd);
    }

    // picture fade at the end of the cue
    let fade_out = self.opts.fade_out;
    if self.opts.fade_picture == Some(true) && fade_out > 0.0 && !self.end_fading && !self.manual_fade {
      if let Some(total) = self.total {
        let left = (total - p) / self.base_rate();
        if left <= fade_out && left > 0.0 {
          self.end_fading = true;
          self.opacity.go(0.0, left, now);
        }
      }
    }

    if now.saturating_duration_since(self.last_status) >= Duration::from_millis(200) {
      self.last_status = now;
      let duration = self.total.map(|t| t / self.base_rate() + self.c_offset).unwrap_or(0.0);
      let elapsed = self.clock_now().unwrap_or_else(|| self.elapsed_of(p));
      out.push(Event::Status(elapsed, duration));
    }

    let natural_end = self.end_p.is_some_and(|e| p >= e - 0.001) && self.queue.is_empty();
    if natural_end || self.finish_at.is_some_and(|t| now >= t) {
      out.push(Event::Finished);
    }
  }

  /// cue seconds by the sound clock, for the status
  fn clock_now(&self) -> Option<f64> {
    let c = self.clock.as_ref()?;
    Some(c.shared.elapsed() + c.offset)
  }

  /// a new generation for the decoder (seek, replan): the old one's frames, end and slice
  /// ends dropped; gives the decoder and the new gen (None without a decoder)
  fn restart(&mut self) -> Option<(&Decoder, u32)> {
    let dec = self.dec.as_ref()?;
    self.gen += 1;
    while let Some(f) = self.queue.pop_front() {
      dec.recycle(f.data);
    }
    self.end_p = None;
    self.slice_ends.clear();
    Some((dec, self.gen))
  }

  fn seek(&mut self, time: f64, now: Instant) {
    let Some((dec, gen)) = self.restart() else { return };
    dec.send(Cmd::Seek { gen, time: time.max(0.0) });
    self.seek_time = Some(time.max(0.0));
    self.started = false;
    if self.end_fading && !self.manual_fade {
      // rewound out of the end fade
      self.end_fading = false;
      self.opacity.go(self.nominal, 0.05, now);
    }
  }

  /// the cue's range or loops were edited: the decoder carries on from the frame shown, the
  /// play time going on (the clock relation to the sound stays as it is)
  fn replan(&mut self, spec: crate::audio::plan::PlanSpec) {
    let p = self.last_p;
    let Some((dec, gen)) = self.restart() else { return };
    dec.send(Cmd::Replan { gen, spec, p });
  }

  fn devamp(&mut self, whole: bool) {
    if let Some(dec) = &self.dec {
      dec.send(Cmd::Devamp { p: self.last_p, whole });
    }
  }

  fn fade(&mut self, spec: &Fade, now: Instant) {
    self.manual_fade = true;
    self.end_fading = false;
    let shape = Shape::of(spec.curve.as_deref(), spec.intensity, Shape::Linear);
    if let Some(g) = &spec.geometry {
      self.geo.fade(g, spec.relative, spec.duration, now, shape);
    }
    if let Some(o) = spec.opacity {
      let to = (if spec.relative { self.nominal * o } else { o }).clamp(0.0, 1.0);
      self.nominal = to;
      self.fade_in_pending = false;
      self.opacity.go_shaped(to, spec.duration, now, shape);
    }
    if let Some(r) = spec.rate {
      // only the picture's own clock: a picture following its sound follows its rate too
      let to = (if spec.relative { self.rate.value(now) * r } else { r }).clamp(0.03, 33.0);
      self.rate.go(to, spec.duration, now);
    }
    if spec.stop_when_done {
      self.finish_at = Some(now + Duration::from_secs_f64(spec.duration.max(0.0)));
    }
  }

  fn stop(&mut self, fade: f64, now: Instant) -> bool {
    self.explicit_stop = true;
    if fade <= 0.0 {
      return true;
    }
    if self.opts.fade_picture == Some(true) {
      self.opacity.go(0.0, fade, now);
    }
    self.finish_at = Some(now + Duration::from_secs_f64(fade));
    false
  }

  /// keep the last frame on screen: no decoder, no clock
  fn into_held(mut self) -> VideoLayer {
    while let Some(f) = self.queue.pop_front() {
      drop(f);
    }
    self.dec = None;
    self.clock = None;
    self
  }

  fn draw(&self, gpu: &Gpu, now: Instant) {
    let Some(tex) = &self.tex else { return };
    let (vw, vh, par) = self.shape;
    let (w, h) = (gpu.w as f32, gpu.h as f32);
    let (dw, dh) = ((vw as f64 * par) as f32, vh as f32);
    let (u1, v1) = (vw as f32 / tex.w as f32, vh as f32 / tex.h as f32);
    let (rect, uv) = match self.fit {
      Fit::Fill => (Rect { x: 0.0, y: 0.0, w, h }, [0.0, 0.0, u1, v1]),
      Fit::Contain => {
        let s = (w / dw).min(h / dh);
        let (rw, rh) = (dw * s, dh * s);
        (Rect { x: (w - rw) / 2.0, y: (h - rh) / 2.0, w: rw, h: rh }, [0.0, 0.0, u1, v1])
      }
      Fit::Cover => {
        let s = (w / dw).max(h / dh);
        // the part of the frame that fits the window
        let (fu, fv) = ((w / s / dw).min(1.0), (h / s / dh).min(1.0));
        let (mu, mv) = ((1.0 - fu) / 2.0 * u1, (1.0 - fv) / 2.0 * v1);
        (Rect { x: 0.0, y: 0.0, w, h }, [mu, mv, u1 - mu, v1 - mv])
      }
    };
    let (rect, uv, rot, pivot) = place(rect, uv, &self.geo.at(now), w, h);
    gpu.draw_turned(Source::Video(tex), rect, uv, self.opacity.value(now) as f32, rot, pivot);
  }
}

// ------------------------------------------------------------------ text layers

struct TextLayer {
  iid: String,
  z: u64,
  text: String,
  style: TextStyle,
  opacity: Ramp,
  geo: GeoRamps,
  image: Option<TextImage>,
  /// window size the image was made for
  made_for: (u32, u32),
  remove_at: Option<Instant>,
  /// a still picture instead of a text
  still: Option<Still>,
}

/// a picture file on the output: decoded on its own thread, then a texture
struct Still {
  fit: Fit,
  rx: Option<Receiver<Result<Picture, String>>>,
  tex: Option<ImageTex>,
}

impl TextLayer {
  fn text(iid: String, z: u64, text: String, style: TextStyle, opacity: Ramp, geo: GeoRamps) -> TextLayer {
    TextLayer { iid, z, text, style, opacity, geo, image: None, made_for: (0, 0), remove_at: None, still: None }
  }

  fn draw_still(&self, gpu: &Gpu, now: Instant) {
    let Some(tex) = self.still.as_ref().and_then(|s| s.tex.as_ref()) else { return };
    let (w, h) = (gpu.w as f32, gpu.h as f32);
    let (dw, dh) = (tex.w as f32, tex.h as f32);
    let (rect, uv) = match self.still.as_ref().map_or(Fit::Contain, |s| s.fit) {
      Fit::Fill => (Rect { x: 0.0, y: 0.0, w, h }, [0.0, 0.0, 1.0, 1.0]),
      Fit::Contain => {
        let s = (w / dw).min(h / dh);
        let (rw, rh) = (dw * s, dh * s);
        (Rect { x: (w - rw) / 2.0, y: (h - rh) / 2.0, w: rw, h: rh }, [0.0, 0.0, 1.0, 1.0])
      }
      Fit::Cover => {
        let s = (w / dw).max(h / dh);
        let (fu, fv) = ((w / s / dw).min(1.0), (h / s / dh).min(1.0));
        let (mu, mv) = ((1.0 - fu) / 2.0, (1.0 - fv) / 2.0);
        (Rect { x: 0.0, y: 0.0, w, h }, [mu, mv, 1.0 - mu, 1.0 - mv])
      }
    };
    let (rect, uv, rot, pivot) = place(rect, uv, &self.geo.at(now), w, h);
    gpu.draw_turned(Source::Image(tex), rect, uv, self.opacity.value(now) as f32, rot, pivot);
  }

  fn draw(&mut self, gpu: &Gpu, texts: &TextRenderer, now: Instant) {
    if self.still.is_some() {
      return self.draw_still(gpu, now);
    }
    let (w, h) = (gpu.w as f32, gpu.h as f32);
    if self.image.is_none() || self.made_for != (gpu.w, gpu.h) {
      let st = &self.style;
      let size = (if st.size > 0.0 { st.size } else { 64.0 }) as f32 * h / 1080.0;
      let spec = TextSpec {
        text: &self.text,
        font: &st.font,
        size,
        bold: st.bold,
        italic: st.italic,
        color: parse_color(&st.color).unwrap_or([1.0, 1.0, 1.0, 1.0]),
        background: parse_color(&st.background),
        align: match st.align.as_str() {
          "center" => 1,
          "right" => 2,
          _ => 0,
        },
        max_width: w * 0.9,
      };
      self.image = texts.render(gpu, &spec).map_err(|e| log::error!("text cue: {e}")).ok();
      self.made_for = (gpu.w, gpu.h);
    }
    let Some(img) = &self.image else { return };
    let (bw, bh) = (img.box_w, img.box_h);
    let (dx, dy) = (self.style.offset_x as f32 / 100.0 * bw, self.style.offset_y as f32 / 100.0 * bh);
    // as the page's CSS: .pos-lowerThird / center / top / bottom, offsets in % of the box
    let (x, y) = match self.style.position.as_str() {
      "center" => (w / 2.0 - bw / 2.0, h / 2.0 - bh / 2.0),
      "top" => (w / 2.0 - bw / 2.0, h * 0.06),
      "bottom" => (w / 2.0 - bw / 2.0, h - h * 0.06 - bh),
      _ => (w * 0.05, h - h * 0.10 - bh),
    };
    let m = img.margin;
    let rect = Rect { x: x + dx - m, y: y + dy - m, w: img.tex.w as f32, h: img.tex.h as f32 };
    let (rect, uv, rot, pivot) = place(rect, [0.0, 0.0, 1.0, 1.0], &self.geo.at(now), w, h);
    gpu.draw_turned(Source::Image(&img.tex), rect, uv, self.opacity.value(now) as f32, rot, pivot);
  }
}

// ------------------------------------------------------------------ window

#[derive(Clone, Copy)]
enum WinEvent {
  Resize(u32, u32),
  Close,
  Key(u32, bool),
  DoubleClick,
  Displays,
}

thread_local! {
  static EVENTS: RefCell<Vec<WinEvent>> = const { RefCell::new(Vec::new()) };
}

fn push(e: WinEvent) {
  EVENTS.with(|v| v.borrow_mut().push(e));
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
  match msg {
    WM_SIZE => {
      push(WinEvent::Resize((lp.0 & 0xffff) as u32, ((lp.0 >> 16) & 0xffff) as u32));
      LRESULT(0)
    }
    WM_CLOSE => {
      push(WinEvent::Close);
      LRESULT(0)
    }
    WM_KEYDOWN | WM_SYSKEYDOWN => {
      if msg == WM_SYSKEYDOWN && wp.0 as u16 == VK_F4.0 {
        return DefWindowProcW(hwnd, msg, wp, lp);
      }
      // auto-repeat is not a new key press
      if lp.0 & (1 << 30) == 0 {
        push(WinEvent::Key(((lp.0 >> 16) & 0xff) as u32, lp.0 & (1 << 24) != 0));
      }
      LRESULT(0)
    }
    WM_LBUTTONDBLCLK => {
      push(WinEvent::DoubleClick);
      LRESULT(0)
    }
    WM_SETCURSOR if (lp.0 & 0xffff) as u32 == HTCLIENT => {
      // no pointer over the picture
      SetCursor(None);
      LRESULT(1)
    }
    WM_ERASEBKGND => LRESULT(1),
    WM_DISPLAYCHANGE => {
      push(WinEvent::Displays);
      DefWindowProcW(hwnd, msg, wp, lp)
    }
    _ => DefWindowProcW(hwnd, msg, wp, lp),
  }
}

struct Window {
  hwnd: HWND,
  visible: bool,
  /// full screen on this screen id ("" = the one the window is on)
  fullscreen: Option<String>,
  /// window rectangle to go back to from full screen
  saved: RECT,
}

impl Window {
  fn create(name: &str) -> windows::core::Result<Window> {
    unsafe {
      let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
      let instance = GetModuleHandleW(None)?;
      // the app icon (tauri-build embeds it as resource 32512)
      let icon = LoadIconW(Some(instance.into()), PCWSTR(32512 as _)).unwrap_or_default();
      let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_DBLCLKS | CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wndproc),
        hInstance: instance.into(),
        hIcon: icon,
        hIconSm: icon,
        hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
        lpszClassName: w!("CueRiderOutput"),
        ..Default::default()
      };
      RegisterClassExW(&class);
      let mut r = RECT { left: 0, top: 0, right: 960, bottom: 540 };
      let _ = AdjustWindowRectEx(&mut r, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE::default());
      let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        w!("CueRiderOutput"),
        &windows::core::HSTRING::from(format!("CueRider — {name}")),
        WS_OVERLAPPEDWINDOW,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        r.right - r.left,
        r.bottom - r.top,
        None,
        None,
        Some(instance.into()),
        None,
      )?;
      let mut saved = RECT::default();
      let _ = GetWindowRect(hwnd, &mut saved);
      Ok(Window { hwnd, visible: false, fullscreen: None, saved })
    }
  }

  fn client_size(&self) -> (u32, u32) {
    let mut r = RECT::default();
    unsafe {
      let _ = GetClientRect(self.hwnd, &mut r);
    }
    ((r.right - r.left).max(1) as u32, (r.bottom - r.top).max(1) as u32)
  }

  /// shown (again) in front of the other windows: a window shown without being activated
  /// otherwise lands behind whatever is in front. Keyboard focus stays on the operator window
  fn show(&mut self) {
    unsafe {
      if !self.visible || IsIconic(self.hwnd).as_bool() {
        let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
      }
      if self.fullscreen.is_none() {
        let _ = SetWindowPos(self.hwnd, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
      }
    }
    self.visible = true;
  }

  fn hide(&mut self) {
    self.set_screen(None);
    unsafe {
      let _ = ShowWindow(self.hwnd, SW_HIDE);
    }
    self.visible = false;
  }

  /// window (None) or borderless full screen on a screen ("" = where the window is)
  fn set_screen(&mut self, screen: Option<&str>) {
    unsafe {
      match screen {
        Some(id) => {
          let monitor = monitor_by_id(id).unwrap_or_else(|| MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST));
          let mut ex = MONITORINFOEXW::default();
          ex.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
          if !GetMonitorInfoW(monitor, &mut ex as *mut MONITORINFOEXW as *mut MONITORINFO).as_bool() {
            return;
          }
          let info = ex.monitorInfo;
          if self.fullscreen.is_none() {
            let _ = GetWindowRect(self.hwnd, &mut self.saved);
          }
          let r = info.rcMonitor;
          let visible = if self.visible { WS_VISIBLE.0 } else { 0 };
          SetWindowLongPtrW(self.hwnd, GWL_STYLE, (WS_POPUP.0 | visible) as isize);
          // above the taskbar of that screen, though the focus stays on the operator window
          let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
          // the screen it fills, also when asked for "the one it is on"
          self.fullscreen = Some(wide_str(&ex.szDevice));
        }
        None => {
          if self.fullscreen.take().is_none() {
            return;
          }
          let visible = if self.visible { WS_VISIBLE.0 } else { 0 };
          SetWindowLongPtrW(self.hwnd, GWL_STYLE, (WS_OVERLAPPEDWINDOW.0 | visible) as isize);
          let r = self.saved;
          let _ = SetWindowPos(self.hwnd, Some(HWND_NOTOPMOST), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
        }
      }
    }
  }

  fn minimized(&self) -> bool {
    unsafe { IsIconic(self.hwnd).as_bool() }
  }
}

// ------------------------------------------------------------------ screens

unsafe extern "system" fn collect_monitor(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
  let list = &mut *(data.0 as *mut Vec<(HMONITOR, MONITORINFOEXW)>);
  let mut info = MONITORINFOEXW::default();
  info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
  if GetMonitorInfoW(monitor, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO).as_bool() {
    list.push((monitor, info));
  }
  true.into()
}

fn monitors() -> Vec<(HMONITOR, MONITORINFOEXW)> {
  let mut list: Vec<(HMONITOR, MONITORINFOEXW)> = Vec::new();
  unsafe {
    let _ = EnumDisplayMonitors(None, None, Some(collect_monitor), LPARAM(&mut list as *mut _ as isize));
  }
  list
}

fn wide_str(w: &[u16]) -> String {
  let n = w.iter().position(|c| *c == 0).unwrap_or(w.len());
  String::from_utf16_lossy(&w[..n])
}

fn monitor_by_id(id: &str) -> Option<HMONITOR> {
  if id.is_empty() {
    return None;
  }
  monitors().into_iter().find(|(_, i)| wide_str(&i.szDevice) == id).map(|(m, _)| m)
}

pub fn screens() -> Vec<Screen> {
  let mut out: Vec<Screen> = monitors()
    .into_iter()
    .map(|(_, info)| {
      let id = wide_str(&info.szDevice);
      let number = id.trim_start_matches(|c: char| !c.is_ascii_digit()).parse().unwrap_or(0);
      // the monitor's name ("DELL U2719D", "Generic PnP Monitor"…)
      let mut dev = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
      let name = unsafe {
        let device: Vec<u16> = id.encode_utf16().chain(Some(0)).collect();
        if EnumDisplayDevicesW(PCWSTR(device.as_ptr()), 0, &mut dev, 0).as_bool() {
          wide_str(&dev.DeviceString)
        } else {
          String::new()
        }
      };
      let r = info.monitorInfo.rcMonitor;
      Screen { id, name, number, width: r.right - r.left, height: r.bottom - r.top, primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0 }
    })
    .collect();
  out.sort_by_key(|s| s.number);
  out
}

/// KeyboardEvent.code of a scan code (the hotkeys match physical keys, see eventToHotkey)
fn key_code(scan: u32, ext: bool) -> Option<&'static str> {
  const KEYS: [&str; 0x59] = [
    "", "Escape", "1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "Minus", "Equal", "Backspace", "Tab", // 0x00
    "Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P", "BracketLeft", "BracketRight", "Enter", "", "A", "S", // 0x10
    "D", "F", "G", "H", "J", "K", "L", "Semicolon", "Quote", "Backquote", "", "Backslash", "Z", "X", "C", "V", // 0x20
    "B", "N", "M", "Comma", "Period", "Slash", "", "NumpadMultiply", "", "Space", "CapsLock", "F1", "F2", "F3", "F4", "F5", // 0x30
    "F6", "F7", "F8", "F9", "F10", "NumLock", "ScrollLock", "Numpad7", "Numpad8", "Numpad9", "NumpadSubtract", "Numpad4", "Numpad5", "Numpad6", "NumpadAdd", "Numpad1", // 0x40
    "Numpad2", "Numpad3", "Numpad0", "NumpadDecimal", "", "", "IntlBackslash", "F11", "F12", // 0x50
  ];
  if ext {
    return match scan {
      0x1c => Some("NumpadEnter"),
      0x35 => Some("NumpadDivide"),
      0x47 => Some("Home"),
      0x48 => Some("ArrowUp"),
      0x49 => Some("PageUp"),
      0x4b => Some("ArrowLeft"),
      0x4d => Some("ArrowRight"),
      0x4f => Some("End"),
      0x50 => Some("ArrowDown"),
      0x51 => Some("PageDown"),
      0x52 => Some("Insert"),
      0x53 => Some("Delete"),
      _ => None,
    };
  }
  KEYS.get(scan as usize).copied().filter(|k| !k.is_empty())
}

fn down(vk: u16) -> bool {
  unsafe { GetKeyState(vk as i32) < 0 }
}

// ------------------------------------------------------------------ NDI

/// an NDI bus: the picture drawn offscreen at a fixed size, sent at its frame rate
struct NdiOut {
  sender: Option<ndi::Sender>,
  /// why there is no sender (no runtime…)
  error: Option<String>,
  width: u32,
  height: u32,
  fps: u32,
  frame: Vec<u8>,
  receivers: i32,
  checked: Instant,
}

impl NdiOut {
  fn new(width: u32, height: u32, fps: u32) -> NdiOut {
    NdiOut { sender: None, error: None, width: width.clamp(16, 7680), height: height.clamp(16, 4320), fps: fps.clamp(1, 120), frame: Vec::new(), receivers: -1, checked: Instant::now() }
  }

  fn open(&mut self, name: &str) {
    self.sender = None;
    match ndi::Sender::new(&format!("CueRider {name}"), self.width, self.height, self.fps) {
      Ok(s) => {
        self.sender = Some(s);
        self.error = None;
      }
      Err(e) => self.error = Some(e),
    }
    self.receivers = -1;
  }
}

// ------------------------------------------------------------------ OBS plugin

/// an OBS bus: the picture drawn offscreen into shared textures the plugin's source opens
struct ObsOut {
  textures: Vec<ID3D11Texture2D>,
  frames: Option<obs_share::Frames>,
  next: usize,
  period: Duration,
  due: Instant,
}

// ------------------------------------------------------------------ player

struct Player {
  /// the bus id (cue target) and its name
  id: String,
  name: String,
  win: Option<Window>,
  ndi: Option<NdiOut>,
  obs: Option<ObsOut>,
  gpu: Option<Gpu>,
  texts_r: Option<TextRenderer>,
  /// the last thumbnail for the Bus preview
  thumb_at: Instant,
  emit: Emit,
  clock: ClockFn,
  layers: Vec<VideoLayer>,
  /// earlier layer of a replayed iid, shown until the new one has a frame
  retiring: Vec<VideoLayer>,
  held: Vec<VideoLayer>,
  texts: Vec<TextLayer>,
  ident: Option<(Instant, TextLayer)>,
  /// window / full screen choice for the next show
  screen: String,
  z: u64,
  /// load figures for the Performance panel
  stats: Arc<super::BusStats>,
  last_frame: Option<Instant>,
  /// usual time between frames (s), to spot late ones
  pace: f64,
  /// a layer's events, reused at each tick
  events: Vec<Event>,
  /// what `compose` draws, in order (reused at each frame)
  draw_items: Vec<((i32, u64), DrawItem)>,
}

/// one thing `compose` draws: a video layer (of held / retiring / layers) or a text
enum DrawItem {
  Video(usize, u8),
  Text(usize),
}

impl Player {
  fn new(win: Option<Window>, mut ndi: Option<NdiOut>, id: String, name: String, emit: Emit, clock: ClockFn) -> Player {
    let gpu = match (&win, &ndi) {
      (Some(win), _) => {
        let (w, h) = win.client_size();
        Some(Gpu::new(win.hwnd, w, h))
      }
      (None, Some(n)) => Some(Gpu::offscreen(n.width, n.height)),
      // an OBS bus: new_obs makes its own (not an error)
      (None, None) => None,
    }
    .and_then(|g| g.map_err(|e| log::error!("video output: Direct3D: {e}")).ok());
    let texts_r = gpu.as_ref().and_then(|g| TextRenderer::new(&g.device).map_err(|e| log::error!("video output: Direct2D: {e}")).ok());
    if let Some(n) = ndi.as_mut() {
      n.open(&name);
    }
    let stats = super::bus_stats(&id);
    let p = Player { id, name, win, ndi, obs: None, gpu, texts_r, thumb_at: Instant::now(), emit, clock, layers: Vec::new(), retiring: Vec::new(), held: Vec::new(), texts: Vec::new(), ident: None, screen: String::new(), z: 0, stats, last_frame: None, pace: 0.0, events: Vec::new(), draw_items: Vec::new() };
    p.report_ndi();
    // an NDI source is there as soon as it exists
    p.announce();
    p
  }

  fn new_obs(id: String, name: String, width: u32, height: u32, fps: u32, emit: Emit, clock: ClockFn) -> Player {
    let (width, height) = (width.clamp(16, 7680), height.clamp(16, 4320));
    // drawn like an NDI bus, without the NDI sender
    let mut p = Player::new(None, None, id, name, emit, clock);
    p.gpu = Gpu::offscreen(width, height).map_err(|e| log::error!("OBS bus: Direct3D: {e}")).ok();
    p.texts_r = p.gpu.as_ref().and_then(|g| TextRenderer::new(&g.device).ok());
    let mut textures = Vec::new();
    let mut handles = [0u64; obs_share::BUFFERS];
    if let Some(g) = &p.gpu {
      for h in handles.iter_mut() {
        match g.shared_texture() {
          Ok((t, handle)) => {
            textures.push(t);
            *h = handle;
          }
          Err(e) => log::error!("OBS bus: shared texture: {e}"),
        }
      }
    }
    let frames = if textures.len() == obs_share::BUFFERS {
      let luid = p.gpu.as_ref().map(|g| g.adapter_luid()).unwrap_or(0);
      obs_share::Frames::create(&p.id, &p.name, width, height, handles, luid).map_err(|e| log::error!("OBS bus: shared memory: {e}")).ok()
    } else {
      None
    };
    let period = Duration::from_secs_f64(1.0 / fps.clamp(1, 120) as f64);
    p.obs = Some(ObsOut { textures, frames, next: 0, period, due: Instant::now() });
    p.announce();
    p
  }

  /// one frame for the OBS plugin, at the bus's frame rate
  fn send_obs(&mut self, now: Instant) {
    let due = self.obs.as_ref().unwrap().due;
    if now < due {
      thread::sleep((due - now).min(Duration::from_millis(5)));
      return;
    }
    let drawn = self.draw(now, [0.0, 0.0, 0.0, 0.0]);
    if drawn && self.thumb_due(now) {
      self.take_thumb(now);
    }
    let o = self.obs.as_mut().unwrap();
    o.due = (o.due + o.period).max(now.checked_sub(o.period).unwrap_or(now));
    match (&o.frames, drawn, self.gpu.as_ref()) {
      (Some(f), true, Some(g)) => {
        let i = o.next;
        if g.copy_to(&o.textures[i]) {
          f.publish(i);
          o.next = (i + 1) % obs_share::BUFFERS;
        }
      }
      (Some(f), _, _) => f.beat(),
      _ => {}
    }
  }

  fn target(&self) -> String {
    self.id.clone()
  }

  /// a window shown, or an NDI source (always on)
  fn visible(&self) -> bool {
    self.win.as_ref().is_none_or(|w| w.visible)
  }

  fn next_z(&mut self) -> u64 {
    self.z += 1;
    self.z
  }

  fn playing(&self) -> Vec<String> {
    self.layers.iter().map(|l| l.iid.clone()).chain(self.texts.iter().filter(|t| t.remove_at.is_none()).map(|t| t.iid.clone())).collect()
  }

  fn announce(&self) {
    if self.visible() {
      (self.emit)(FromOutput::Ready { target: self.target(), playing: self.playing() });
    }
  }

  /// receivers / problem of an NDI source, for the UI
  fn report_ndi(&self) {
    if let Some(n) = &self.ndi {
      (self.emit)(FromOutput::Ndi { target: self.target(), receivers: n.receivers.max(0), error: n.error.clone() });
    }
  }

  fn run(mut self, rx: Receiver<Msg>) {
    loop {
      unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
          let _ = TranslateMessage(&msg);
          DispatchMessageW(&msg);
        }
      }
      for e in EVENTS.with(|v| std::mem::take(&mut *v.borrow_mut())) {
        self.window_event(e);
      }
      loop {
        match rx.try_recv() {
          Ok(m) => self.message(m),
          Err(TryRecvError::Empty) => break,
          Err(TryRecvError::Disconnected) => {
            super::drop_bus_stats(&self.id);
            // the bus was removed
            if self.visible() {
              (self.emit)(FromOutput::Closed { target: self.target() });
            }
            return;
          }
        }
      }
      let now = Instant::now();
      self.tick(now);
      if self.ndi.is_some() {
        self.send_ndi(now);
        continue;
      }
      if self.obs.is_some() {
        self.send_obs(now);
        continue;
      }
      let shown = self.win.as_ref().is_some_and(|w| w.visible && !w.minimized());
      // the Bus preview open: a thumbnail now and then, drawn even while the window is hidden
      let due = self.thumb_due(now);
      let mut drawn = false;
      if shown || due {
        let ok = self.draw(now, [0.0, 0.0, 0.0, 1.0]);
        if ok && due {
          self.take_thumb(now);
        }
        drawn = ok && shown && self.gpu.as_ref().is_some_and(|g| g.present());
      }
      if !drawn {
        if self.idle() && !self.win.as_ref().is_some_and(|w| w.minimized()) {
          // nothing to tick or draw: asleep until a message comes (its window's own
          // messages, hidden meanwhile, wait a little)
          if let Ok(m) = rx.recv_timeout(IDLE_WAIT) {
            self.message(m);
          }
        } else {
          thread::sleep(Duration::from_millis(8));
        }
      }
    }
  }

  /// nothing playing, fading or due: no reason to wake up but a message
  fn idle(&self) -> bool {
    self.layers.is_empty() && self.retiring.is_empty() && self.texts.is_empty() && self.ident.is_none() && !super::thumbs_wanted()
  }

  /// the Bus preview is open and this bus's thumbnail is due (5 a second)
  fn thumb_due(&self, now: Instant) -> bool {
    super::thumbs_wanted() && now.saturating_duration_since(self.thumb_at) >= Duration::from_millis(200)
  }

  /// the frame just drawn, as the Bus preview's thumbnail
  fn take_thumb(&mut self, now: Instant) {
    self.thumb_at = now;
    if let Some(t) = self.gpu.as_mut().and_then(|g| g.thumbnail(super::THUMB_W)) {
      super::put_thumb(&self.id, t);
    }
  }

  /// one NDI frame: drawn with a transparent background, read back, sent (the SDK waits
  /// for its slot, which paces the loop at the source's frame rate)
  fn send_ndi(&mut self, now: Instant) {
    let mut frame = std::mem::take(&mut self.ndi.as_mut().unwrap().frame);
    let ok = self.draw(now, [0.0, 0.0, 0.0, 0.0]);
    let ok = ok && self.gpu.as_ref().is_some_and(|g| g.read(&mut frame));
    if ok && self.thumb_due(now) {
      // shrunk from the frame just read back (not read from the GPU a second time)
      self.thumb_at = now;
      let g = self.gpu.as_ref().unwrap();
      if let Some(t) = super::gpu::thumbnail_of(&frame, g.w, g.h, super::THUMB_W) {
        super::put_thumb(&self.id, t);
      }
    }
    let n = self.ndi.as_mut().unwrap();
    match (&n.sender, ok) {
      (Some(s), true) => s.send(&frame),
      _ => thread::sleep(Duration::from_secs_f64(1.0 / n.fps as f64)),
    }
    n.frame = frame;
    if now.saturating_duration_since(n.checked) >= Duration::from_millis(500) {
      n.checked = now;
      let r = n.sender.as_ref().map(|s| s.receivers()).unwrap_or(0);
      if r != n.receivers {
        n.receivers = r;
        self.report_ndi();
      }
    }
  }

  fn window_event(&mut self, e: WinEvent) {
    if self.win.is_none() {
      return;
    }
    match e {
      WinEvent::Resize(w, h) => {
        if let Some(g) = self.gpu.as_mut() {
          if w > 0 && h > 0 {
            g.resize(w, h);
          }
        }
      }
      WinEvent::Close => self.close(),
      WinEvent::DoubleClick => self.toggle_fullscreen(),
      WinEvent::Key(scan, ext) => {
        let Some(code) = key_code(scan, ext) else { return };
        let ctrl = down(VK_CONTROL.0) || down(VK_LWIN.0) || down(VK_RWIN.0);
        if code == "F" && !ctrl {
          self.toggle_fullscreen();
          return;
        }
        let mut parts: Vec<&str> = Vec::new();
        if ctrl {
          parts.push("Ctrl");
        }
        if down(VK_MENU.0) {
          parts.push("Alt");
        }
        if down(VK_SHIFT.0) {
          parts.push("Shift");
        }
        parts.push(code);
        (self.emit)(FromOutput::Key { hotkey: parts.join("+") });
      }
      WinEvent::Displays => {
        // a monitor came or went: fit the full screen again
        let win = self.win.as_mut().unwrap();
        if let Some(id) = win.fullscreen.clone() {
          win.fullscreen = None;
          win.set_screen(Some(&id));
          self.report_screen();
        }
      }
    }
  }

  /// closing only hides it; the cues go on and show up again when it is reopened
  fn close(&mut self) {
    let Some(win) = self.win.as_mut() else { return };
    if !win.visible {
      return;
    }
    win.hide();
    // what it plays goes on unseen (the Bus preview shows it, opening the window again
    // shows it where it is): only the identify overlay goes
    self.ident = None;
    (self.emit)(FromOutput::Closed { target: self.target() });
  }

  /// tell the UI where the window is: '' = a window, else the screen it fills
  fn report_screen(&self) {
    if let Some(win) = self.win.as_ref().filter(|w| w.visible) {
      (self.emit)(FromOutput::Screen { target: self.target(), screen: win.fullscreen.clone().unwrap_or_default() });
    }
  }

  fn toggle_fullscreen(&mut self) {
    let Some(win) = self.win.as_mut() else { return };
    if win.fullscreen.is_some() {
      win.set_screen(None);
    } else {
      win.set_screen(Some(""));
    }
    self.report_screen();
  }

  fn message(&mut self, m: Msg) {
    match m {
      Msg::Show(screen) => {
        self.screen = screen;
        if let Some(win) = self.win.as_mut() {
          win.show();
          self.apply_screen();
        }
        self.announce();
        self.report_screen();
      }
      Msg::Screen(screen) => {
        self.screen = screen;
        if self.win.as_ref().is_some_and(|w| w.visible) {
          self.apply_screen();
          self.report_screen();
        }
      }
      Msg::Hide => self.close(),
      Msg::Rename(name) => {
        self.name = name;
        if let Some(win) = &self.win {
          unsafe {
            let _ = SetWindowTextW(win.hwnd, &windows::core::HSTRING::from(format!("CueRider — {}", self.name)));
          }
        }
        let name = self.name.clone();
        if let Some(n) = self.ndi.as_mut() {
          n.open(&name);
        }
        if let Some(f) = self.obs.as_ref().and_then(|o| o.frames.as_ref()) {
          f.rename(&name);
        }
        self.report_ndi();
      }
      Msg::Post(p) => self.post(*p),
    }
  }

  fn apply_screen(&mut self) {
    let screen = self.screen.clone();
    let Some(win) = self.win.as_mut() else { return };
    if screen.is_empty() || monitor_by_id(&screen).is_none() {
      // a window ('' or a monitor no longer connected)
      win.set_screen(None);
    } else {
      win.set_screen(Some(&screen));
    }
  }

  fn layer(&mut self, iid: &str) -> Option<&mut VideoLayer> {
    self.layers.iter_mut().find(|l| l.iid == iid)
  }

  fn post(&mut self, m: ToOutput) {
    let now = Instant::now();
    match m {
      ToOutput::Ping => {
        self.announce();
        self.report_ndi();
      }
      ToOutput::Play { iid, file, opts, fit, hold_last_frame, opacity, clock, geometry } => {
        if !self.visible() {
          return;
        }
        if let Some(i) = self.layers.iter().position(|l| l.iid == iid) {
          // same cue sent again (reroute, resync): the new one replaces it once it shows
          let prev = self.layers.remove(i).into_held();
          self.retiring.push(prev);
        }
        let z = self.next_z();
        self.layers.push(VideoLayer::new(iid, z, file, opts, fit, hold_last_frame, opacity, clock, geometry));
      }
      ToOutput::Stop { iid, fade } => {
        if let Some(t) = self.texts.iter_mut().find(|t| t.iid == iid && t.remove_at.is_none()) {
          t.opacity.go(0.0, fade, now);
          t.remove_at = Some(now + Duration::from_secs_f64(fade.max(0.0)));
          return;
        }
        match self.layers.iter().position(|l| l.iid == iid) {
          Some(i) => {
            if self.layers[i].stop(fade, now) {
              self.finish(i);
            }
          }
          None => (self.emit)(FromOutput::Ended { target: self.target(), iid }),
        }
      }
      ToOutput::FadeSpec { iid, spec } => {
        if let Some(t) = self.texts.iter_mut().find(|t| t.iid == iid && t.remove_at.is_none()) {
          let shape = Shape::of(spec.curve.as_deref(), spec.intensity, Shape::Smooth);
          if let Some(o) = spec.opacity {
            t.opacity.go_shaped(o.clamp(0.0, 1.0), spec.duration, now, shape);
          }
          if let Some(g) = &spec.geometry {
            t.geo.fade(g, spec.relative, spec.duration, now, shape);
          }
          return;
        }
        if let Some(l) = self.layer(&iid) {
          l.fade(&spec, now);
        }
      }
      ToOutput::Replan { iid, spec } => {
        if let Some(l) = self.layer(&iid) {
          l.replan(spec);
        }
      }
      ToOutput::Devamp { iid, mode } => {
        if let Some(l) = self.layer(&iid) {
          l.devamp(mode == "cue");
        }
      }
      ToOutput::Pause { iid } => {
        if let Some(l) = self.layer(&iid) {
          l.paused = true;
        }
      }
      ToOutput::Resume { iid } => {
        if let Some(l) = self.layer(&iid) {
          l.paused = false;
          l.own_at = now;
        }
      }
      ToOutput::Seek { iid, time } => {
        if let Some(l) = self.layer(&iid) {
          l.seek(time, now);
        }
      }
      ToOutput::Text { iid, text, style, fade_in, opacity, geometry } => {
        self.texts.retain(|t| t.iid != iid);
        let z = self.next_z();
        let opacity = Ramp { from: 0.0, to: opacity.clamp(0.0, 1.0), start: now, secs: fade_in.max(0.0), shape: Shape::Smooth };
        self.texts.push(TextLayer::text(iid, z, text, style, opacity, GeoRamps::new(geometry, true)));
      }
      ToOutput::Image { iid, file, fit, fade_in, opacity, geometry } => {
        if !self.visible() {
          return;
        }
        self.texts.retain(|t| t.iid != iid);
        let z = self.next_z();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
          let _ = tx.send(image::load(&file));
        });
        let opacity = Ramp { from: 0.0, to: opacity.clamp(0.0, 1.0), start: now, secs: fade_in.max(0.0), shape: Shape::Smooth };
        let mut layer = TextLayer::text(iid, z, String::new(), TextStyle::default(), opacity, GeoRamps::new(geometry, false));
        layer.still = Some(Still { fit, rx: Some(rx), tex: None });
        self.texts.push(layer);
      }
      ToOutput::Clear => {
        for t in &mut self.texts {
          t.remove_at = Some(now);
        }
        while !self.layers.is_empty() {
          self.layers[0].explicit_stop = true;
          self.finish(0);
        }
        self.held.clear();
      }
      ToOutput::Identify { text, names } => {
        let name = names.get(&self.id).cloned().unwrap_or_else(|| self.name.clone());
        let style = TextStyle {
          font: "Segoe UI".into(),
          size: 0.0,
          bold: true,
          color: "#ffffff".into(),
          align: "center".into(),
          position: "center".into(),
          ..Default::default()
        };
        let layer = TextLayer::text(String::new(), u64::MAX, format!("{text}\n{name}"), style, Ramp::fixed(1.0), GeoRamps::new(Geometry::default(), true));
        self.ident = Some((now + Duration::from_millis(2500), layer));
      }
      ToOutput::Other => {}
    }
  }

  /// a layer is done: tell the UI; its last frame may stay (hold)
  fn finish(&mut self, i: usize) {
    let l = self.layers.remove(i);
    (self.emit)(FromOutput::Ended { target: self.target(), iid: l.iid.clone() });
    self.retiring.retain(|r| r.iid != l.iid);
    if l.hold && !l.explicit_stop && l.tex.is_some() {
      self.held.clear();
      self.held.push(l.into_held());
    }
  }

  fn tick(&mut self, now: Instant) {
    let Some(gpu) = self.gpu.take() else { return };
    // sound voices pictures follow, once the audio engine has them
    for l in self.layers.iter_mut().filter(|l| l.clock_ref.is_some()) {
      if let Some(shared) = (self.clock)(l.clock_ref.unwrap().id) {
        let offset = l.clock_ref.take().unwrap().offset;
        l.clock = Some(Clock { shared, offset, seen: f64::NAN, seen_at: now });
      } else if now >= l.clock_until {
        l.clock_ref = None;
      }
    }
    // reused from frame to frame
    let mut events = std::mem::take(&mut self.events);
    let mut i = 0;
    while i < self.layers.len() {
      events.clear();
      self.layers[i].tick(&gpu, now, &mut events);
      if events.is_empty() {
        i += 1;
        continue;
      }
      let iid = self.layers[i].iid.clone();
      let mut finished = false;
      for e in events.drain(..) {
        match e {
          Event::FirstFrame => {
            // a new picture replaces any frame being held, and its own earlier copy
            self.held.clear();
            self.retiring.retain(|r| r.iid != iid);
          }
          Event::Status(elapsed, duration) => (self.emit)(FromOutput::Status { target: self.target(), iid: iid.clone(), elapsed, duration }),
          Event::SliceEnd => (self.emit)(FromOutput::SliceEnd { target: self.target(), iid: iid.clone() }),
          Event::Error(message) => {
            self.retiring.retain(|r| r.iid != iid);
            self.layers[i].explicit_stop = true;
            (self.emit)(FromOutput::Error { target: self.target(), iid: iid.clone(), message });
          }
          Event::Finished => finished = true,
        }
      }
      if finished {
        self.finish(i);
      } else {
        i += 1;
      }
    }
    self.events = events;
    // pictures decoded meanwhile: into textures (or the error to the UI)
    let mut failed = Vec::new();
    for t in &mut self.texts {
      let Some(s) = t.still.as_mut() else { continue };
      let Some(rx) = s.rx.as_ref() else { continue };
      match rx.try_recv() {
        Ok(Ok(p)) => {
          s.rx = None;
          match gpu.picture_texture(p.w, p.h, &p.data) {
            Ok(tex) => s.tex = Some(tex),
            Err(e) => failed.push((t.iid.clone(), e.message())),
          }
        }
        Ok(Err(e)) => {
          s.rx = None;
          failed.push((t.iid.clone(), e));
        }
        Err(TryRecvError::Disconnected) => s.rx = None,
        Err(TryRecvError::Empty) => {}
      }
    }
    self.gpu = Some(gpu);
    for (iid, message) in failed {
      (self.emit)(FromOutput::Error { target: self.target(), iid, message });
    }
    self.texts.retain(|t| t.remove_at.is_none_or(|r| now < r));
    if self.ident.as_ref().is_some_and(|(until, _)| now >= *until) {
      self.ident = None;
    }
  }

  /// draw one frame (on `clear`); false without a device
  fn draw(&mut self, now: Instant, clear: [f32; 4]) -> bool {
    let t0 = Instant::now();
    let ok = self.compose(now, clear);
    if ok {
      self.count_frame(t0);
    }
    ok
  }

  /// frames, drawing time, frames much later than the usual pace
  fn count_frame(&mut self, t0: Instant) {
    use std::sync::atomic::Ordering::Relaxed;
    let s = &self.stats;
    let took = t0.elapsed();
    s.frames.fetch_add(1, Relaxed);
    s.draw_ns.fetch_add(took.as_nanos() as u64, Relaxed);
    s.peak_us.fetch_max(took.as_micros() as u64, Relaxed);
    s.layers.store((self.layers.len() + self.texts.len()) as u32, Relaxed);
    if let Some(last) = self.last_frame {
      let gap = t0.saturating_duration_since(last).as_secs_f64();
      if self.pace > 0.0 && gap > self.pace * 1.6 && gap < 1.0 {
        s.late.fetch_add(1, Relaxed);
      }
      // a hidden window or a pause is not a pace
      if gap < 0.25 {
        self.pace = if self.pace == 0.0 { gap } else { self.pace * 0.98 + gap * 0.02 };
      }
    }
    self.last_frame = Some(t0);
  }

  fn compose(&mut self, now: Instant, clear: [f32; 4]) -> bool {
    let (Some(gpu), Some(texts_r)) = (self.gpu.as_ref(), self.texts_r.as_ref()) else { return false };
    gpu.begin(clear);
    // the cues' layers (geometry), then the newest above; the list is reused frame to frame
    let mut items = std::mem::take(&mut self.draw_items);
    items.clear();
    items.extend(self.held.iter().enumerate().map(|(i, l)| ((l.geo.layer, l.z), DrawItem::Video(i, 0))));
    items.extend(self.retiring.iter().enumerate().map(|(i, l)| ((l.geo.layer, l.z), DrawItem::Video(i, 1))));
    items.extend(self.layers.iter().enumerate().map(|(i, l)| ((l.geo.layer, l.z), DrawItem::Video(i, 2))));
    items.extend(self.texts.iter().enumerate().map(|(i, t)| ((t.geo.layer, t.z), DrawItem::Text(i))));
    items.sort_by_key(|(z, _)| *z);
    for (_, it) in items.iter() {
      match *it {
        DrawItem::Video(i, 0) => self.held[i].draw(gpu, now),
        DrawItem::Video(i, 1) => self.retiring[i].draw(gpu, now),
        DrawItem::Video(i, _) => self.layers[i].draw(gpu, now),
        DrawItem::Text(i) => self.texts[i].draw(gpu, texts_r, now),
      }
    }
    self.draw_items = items;
    if let Some((_, layer)) = self.ident.as_mut() {
      let full = Rect { x: 0.0, y: 0.0, w: gpu.w as f32, h: gpu.h as f32 };
      gpu.draw(Source::Color([0.0, 144.0 / 255.0 * 0.35, 0.35, 0.35]), full, [0.0, 0.0, 1.0, 1.0], 1.0);
      // CSS: 8vw, bold
      layer.style.size = (gpu.w as f64 * 0.08) * 1080.0 / gpu.h as f64;
      layer.draw(gpu, texts_r, now);
    }
    true
  }
}


/// Opens the real window, plays a test video with a title over it and saves what is on
/// screen to `<temp>/cuerider-output-*.ppm`. Needs a desktop and ffmpeg:
/// `cargo test -- --ignored shows_a_video_and_a_title`
#[cfg(test)]
mod tests {
  use super::*;
  use std::sync::Mutex;

  fn capture(name: &str) -> std::path::PathBuf {
    unsafe {
      let hwnd = FindWindowW(w!("CueRiderOutput"), None).expect("window");
      let mut r = RECT::default();
      let _ = GetClientRect(hwnd, &mut r);
      let mut p = POINT::default();
      let _ = ClientToScreen(hwnd, &mut p);
      let (w, h) = (r.right, r.bottom);
      let screen = GetDC(None);
      let mem = CreateCompatibleDC(Some(screen));
      let bmp = CreateCompatibleBitmap(screen, w, h);
      let old = SelectObject(mem, bmp.into());
      let _ = BitBlt(mem, 0, 0, w, h, Some(screen), p.x, p.y, SRCCOPY);
      let mut info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
      let mut px = vec![0u8; (w * h * 4) as usize];
      GetDIBits(mem, bmp, 0, h as u32, Some(px.as_mut_ptr() as _), &mut info, DIB_RGB_COLORS);
      SelectObject(mem, old);
      let _ = DeleteObject(bmp.into());
      let _ = DeleteDC(mem);
      ReleaseDC(None, screen);
      let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
      for c in px.chunks(4) {
        out.extend_from_slice(&[c[2], c[1], c[0]]);
      }
      let path = std::env::temp_dir().join(format!("cuerider-output-{name}.ppm"));
      std::fs::write(&path, out).unwrap();
      path
    }
  }

  #[test]
  #[ignore]
  fn shows_a_video_and_a_title() {
    let file = std::env::temp_dir().join("cuerider-player-test.mp4");
    let made = std::process::Command::new("ffmpeg")
      .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc=s=640x360:r=30:d=3", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
      .arg(&file)
      .status()
      .is_ok_and(|s| s.success());
    assert!(made, "ffmpeg");
    let events: Arc<Mutex<Vec<FromOutput>>> = Arc::default();
    let ev = events.clone();
    let tx = start(Kind::Window, "window".into(), "Test".into(), Box::new(move |m| ev.lock().unwrap().push(m)), Box::new(|_| None)).expect("window");
    tx.send(Msg::Show(String::new())).unwrap();
    let play = format!(
      r#"{{"t":"play","target":"window","iid":"v1","file":{},"opts":{{"startAt":0,"endAt":0,"fadeIn":0,"fadeOut":0,"playCount":1}},"fit":"contain","holdLastFrame":true,"opacity":1}}"#,
      serde_json::to_string(&file.to_string_lossy()).unwrap()
    );
    tx.send(Msg::Post(serde_json::from_str(&play).unwrap())).unwrap();
    let text = r##"{"t":"text","target":"window","iid":"t1","text":"CueRider native\nsecond line","style":{"font":"system-ui, sans-serif","size":72,"bold":true,"italic":false,"color":"#ffffff","background":"rgba(0,0,0,0.6)","align":"left","position":"lowerThird","offsetX":0,"offsetY":0},"fadeIn":0.3,"opacity":1}"##;
    tx.send(Msg::Post(serde_json::from_str(text).unwrap())).unwrap();
    thread::sleep(Duration::from_millis(1500));
    eprintln!("window: {}", capture("window").display());
    // full screen on the primary monitor
    let primary = screens().into_iter().find(|s| s.primary).map(|s| s.id).unwrap_or_default();
    tx.send(Msg::Screen(primary)).unwrap();
    thread::sleep(Duration::from_millis(700));
    eprintln!("full screen: {}", capture("fullscreen").display());
    tx.send(Msg::Screen(String::new())).unwrap();
    thread::sleep(Duration::from_millis(2000));
    eprintln!("held: {}", capture("held").display());
    let ev = events.lock().unwrap();
    let kinds: Vec<String> = ev.iter().map(|e| serde_json::to_value(e).unwrap()["t"].as_str().unwrap().to_string()).collect();
    eprintln!("{kinds:?}");
    assert_eq!(kinds.first().map(String::as_str), Some("ready"));
    assert!(kinds.iter().filter(|k| *k == "status").count() >= 10);
    assert!(kinds.iter().any(|k| k == "ended"), "{kinds:?}");
    assert!(!kinds.iter().any(|k| k == "error"), "{ev:?}");
  }

  /// the picture follows a sound voice's clock: held while it waits, moved when it jumps
  #[test]
  #[ignore]
  fn follows_the_sound_clock() {
    use std::sync::atomic::{AtomicU32, AtomicU64, AtomicU8};
    let file = std::env::temp_dir().join("cuerider-player-clock.mp4");
    let made = std::process::Command::new("ffmpeg")
      .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc=s=320x180:r=25:d=4", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
      .arg(&file)
      .status()
      .is_ok_and(|s| s.success());
    assert!(made, "ffmpeg");
    let voice = Arc::new(VoiceShared {
      state: AtomicU8::new(ST_PLAYING),
      elapsed: AtomicU64::new(1.0f64.to_bits()),
      level_db: AtomicU32::new(0),
      start_latency_us: AtomicU64::new(0),
      splices: AtomicU32::new(0),
      swaps: AtomicU32::new(0),
      seeks: AtomicU32::new(0),
      left: AtomicU64::new((-1.0f64).to_bits()),
    });
    let v = voice.clone();
    let events: Arc<Mutex<Vec<FromOutput>>> = Arc::default();
    let ev = events.clone();
    let tx = start(Kind::Window, "window".into(), "Test".into(), Box::new(move |m| ev.lock().unwrap().push(m)), Box::new(move |id| (id == 7).then(|| v.clone()))).expect("window");
    tx.send(Msg::Show(String::new())).unwrap();
    let play = format!(
      r#"{{"t":"play","target":"window","iid":"v1","file":{},"opts":{{"startAt":0,"endAt":0,"fadeIn":0,"fadeOut":0,"playCount":1,"offset":1}},"fit":"contain","holdLastFrame":false,"opacity":1,"clock":{{"id":7,"offset":0}}}}"#,
      serde_json::to_string(&file.to_string_lossy()).unwrap()
    );
    tx.send(Msg::Post(serde_json::from_str(&play).unwrap())).unwrap();
    let last_status = || {
      events.lock().unwrap().iter().rev().find_map(|e| match e {
        FromOutput::Status { elapsed, .. } => Some(*elapsed),
        _ => None,
      })
    };
    // the sound stands still at 1 s (a block-sized step every few ms is extrapolated ≤ 60 ms)
    voice.state.store(crate::audio::mixer::ST_PAUSED, Ordering::Relaxed);
    thread::sleep(Duration::from_millis(800));
    let e = last_status().expect("status");
    assert!((e - 1.0).abs() < 0.01, "{e}");
    // the sound jumps to 3 s: so does the picture
    voice.elapsed.store(3.0f64.to_bits(), Ordering::Relaxed);
    thread::sleep(Duration::from_millis(600));
    let e = last_status().unwrap();
    assert!((e - 3.0).abs() < 0.01, "{e}");
    // the sound plays to the end: the picture ends with it
    voice.state.store(ST_PLAYING, Ordering::Relaxed);
    for i in 0..60 {
      voice.elapsed.store((3.0 + i as f64 * 0.05).to_bits(), Ordering::Relaxed);
      thread::sleep(Duration::from_millis(50));
    }
    let ev = events.lock().unwrap();
    assert!(ev.iter().any(|e| matches!(e, FromOutput::Ended { .. })), "{ev:?}");
    assert!(!ev.iter().any(|e| matches!(e, FromOutput::Error { .. })), "{ev:?}");
  }
}

#[cfg(test)]
mod ndi_tests {
  use super::*;
  use std::sync::Mutex;

  /// an NDI bus is on the network: black-transparent when idle, the video when playing.
  /// Needs the NDI runtime and ffmpeg: `cargo test -- --ignored sends_ndi`
  #[test]
  #[ignore]
  fn sends_ndi() {
    let file = std::env::temp_dir().join("cuerider-ndi-test.mp4");
    let made = std::process::Command::new("ffmpeg")
      .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=red:s=320x180:r=25:d=6", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
      .arg(&file)
      .status()
      .is_ok_and(|s| s.success());
    assert!(made, "ffmpeg");
    let events: Arc<Mutex<Vec<FromOutput>>> = Arc::default();
    let ev = events.clone();
    let name = format!("Test {}", std::process::id());
    let tx = start(Kind::Ndi { width: 640, height: 360, fps: 25 }, "n1".into(), name.clone(), Box::new(move |m| ev.lock().unwrap().push(m)), Box::new(|_| None)).expect("ndi bus");
    let (w, h, idle) = ndi::receiver::grab(&name, Duration::from_secs(10)).expect("source on the network");
    assert_eq!((w, h), (640, 360));
    assert!(idle.chunks(4).all(|p| p[3] == 0), "idle frame not transparent");
    let play = format!(
      r#"{{"t":"play","target":"n1","iid":"v1","file":{},"opts":{{"startAt":0,"endAt":0,"fadeIn":0,"fadeOut":0,"playCount":1}},"fit":"fill","holdLastFrame":false,"opacity":1}}"#,
      serde_json::to_string(&file.to_string_lossy()).unwrap()
    );
    tx.send(Msg::Post(serde_json::from_str(&play).unwrap())).unwrap();
    thread::sleep(Duration::from_millis(1500));
    let (_, _, px) = ndi::receiver::grab(&name, Duration::from_secs(5)).expect("frame");
    let mid = ((180 * 640 + 320) * 4) as usize;
    let (b, g, r, a) = (px[mid], px[mid + 1], px[mid + 2], px[mid + 3]);
    assert!(r > 200 && g < 60 && b < 60 && a == 255, "centre pixel {:?}", (b, g, r, a));
    let ev = events.lock().unwrap();
    assert!(ev.iter().any(|e| matches!(e, FromOutput::Ready { target, .. } if target == "n1")));
    assert!(ev.iter().any(|e| matches!(e, FromOutput::Ndi { error: None, .. })), "{ev:?}");
    assert!(ev.iter().any(|e| matches!(e, FromOutput::Status { .. })));
  }
}

#[cfg(test)]
mod obs_tests {
  use super::*;
  use std::sync::Mutex;
  use windows::core::{Interface, HSTRING};
  use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
  use windows::Win32::Graphics::Direct3D11::*;
  use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
  use windows::Win32::System::Memory::{MapViewOfFile, OpenFileMappingW, FILE_MAP_READ};

  /// what the OBS plugin does: open the bus's shared memory and its texture on another
  /// Direct3D device (another process in real life), read the latest frame
  fn read_like_obs(id: &str) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
      let map = OpenFileMappingW(FILE_MAP_READ.0, false, &HSTRING::from(obs_share::frames_name(id))).ok()?;
      let view = MapViewOfFile(map, FILE_MAP_READ, 0, 0, 0);
      let h = &*(view.Value as *const obs_share::Header);
      assert_eq!(h.magic, obs_share::MAGIC);
      let (w, hh) = (h.width, h.height);
      let handle = h.handles[h.current.load(Ordering::Acquire) as usize];
      let mut device = None;
      let mut ctx = None;
      D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, Default::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut ctx)).ok()?;
      let (device, ctx): (ID3D11Device, ID3D11DeviceContext) = (device?, ctx?);
      let mut tex: Option<ID3D11Texture2D> = None;
      device.OpenSharedResource(windows::Win32::Foundation::HANDLE(handle as usize as *mut _), &mut tex).ok()?;
      let tex = tex?;
      let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: hh,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_STAGING,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        ..Default::default()
      };
      let mut staging = None;
      device.CreateTexture2D(&desc, None, Some(&mut staging)).ok()?;
      let staging = staging?;
      ctx.CopyResource(&staging, &tex.cast::<ID3D11Resource>().ok()?);
      let mut m = D3D11_MAPPED_SUBRESOURCE::default();
      ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut m)).ok()?;
      let mut px = Vec::new();
      for y in 0..hh as usize {
        px.extend_from_slice(std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), w as usize * 4));
      }
      ctx.Unmap(&staging, 0);
      Some((w, hh, px))
    }
  }

  /// an OBS bus: the plugin finds it in the index and gets transparent frames, then the video
  #[test]
  #[ignore]
  fn shares_frames_with_obs() {
    let file = std::env::temp_dir().join("cuerider-obs-test.mp4");
    let made = std::process::Command::new("ffmpeg")
      .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=blue:s=320x180:r=25:d=6", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
      .arg(&file)
      .status()
      .is_ok_and(|s| s.success());
    assert!(made, "ffmpeg");
    let id = format!("obs-test-{}", std::process::id());
    obs_share::publish_index(&[(id.clone(), "Test".into())]);
    let events: Arc<Mutex<Vec<FromOutput>>> = Arc::default();
    let ev = events.clone();
    let tx = start(Kind::Obs { width: 640, height: 360, fps: 30 }, id.clone(), "Test".into(), Box::new(move |m| ev.lock().unwrap().push(m)), Box::new(|_| None)).expect("obs bus");
    thread::sleep(Duration::from_millis(300));
    let (w, h, idle) = read_like_obs(&id).expect("shared frames");
    assert_eq!((w, h), (640, 360));
    assert!(idle.chunks(4).all(|p| p[3] == 0), "idle frame not transparent");
    let play = format!(
      r#"{{"t":"play","target":"{id}","iid":"v1","file":{},"opts":{{"startAt":0,"endAt":0,"fadeIn":0,"fadeOut":0,"playCount":1}},"fit":"fill","holdLastFrame":false,"opacity":1}}"#,
      serde_json::to_string(&file.to_string_lossy()).unwrap()
    );
    tx.send(Msg::Post(serde_json::from_str(&play).unwrap())).unwrap();
    thread::sleep(Duration::from_millis(1500));
    let (_, _, px) = read_like_obs(&id).expect("frame");
    let mid = ((180 * 640 + 320) * 4) as usize;
    let (b, g, r, a) = (px[mid], px[mid + 1], px[mid + 2], px[mid + 3]);
    assert!(b > 200 && g < 60 && r < 60 && a == 255, "centre pixel {:?}", (b, g, r, a));
    assert!(events.lock().unwrap().iter().any(|e| matches!(e, FromOutput::Ready { .. })));
  }

  /// a still picture on a real output (OBS shared frames: no window needed), and a file
  /// that is no picture reported as an error
  #[test]
  #[ignore]
  fn shows_a_still_picture() {
    // 2 × 2 pixels, 24-bit BMP, all red (rows padded to 4 bytes)
    let mut bmp = Vec::new();
    let pixels: Vec<u8> = [0u8, 0, 255, 0, 0, 255, 0, 0].repeat(2);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&(54 + pixels.len() as u32).to_le_bytes());
    bmp.extend_from_slice(&[0, 0, 0, 0]);
    bmp.extend_from_slice(&54u32.to_le_bytes());
    bmp.extend_from_slice(&40u32.to_le_bytes());
    bmp.extend_from_slice(&2i32.to_le_bytes());
    bmp.extend_from_slice(&2i32.to_le_bytes());
    bmp.extend_from_slice(&1u16.to_le_bytes());
    bmp.extend_from_slice(&24u16.to_le_bytes());
    bmp.extend_from_slice(&[0u8; 24]);
    bmp.extend_from_slice(&pixels);
    let file = std::env::temp_dir().join("cuerider-still.bmp");
    std::fs::write(&file, &bmp).unwrap();
    let bad = std::env::temp_dir().join("cuerider-not-a-picture.png");
    std::fs::write(&bad, b"nothing").unwrap();

    let id = format!("still-test-{}", std::process::id());
    obs_share::publish_index(&[(id.clone(), "Test".into())]);
    let events: Arc<Mutex<Vec<FromOutput>>> = Arc::default();
    let ev = events.clone();
    let tx = start(Kind::Obs { width: 640, height: 360, fps: 30 }, id.clone(), "Test".into(), Box::new(move |m| ev.lock().unwrap().push(m)), Box::new(|_| None)).expect("obs bus");
    thread::sleep(Duration::from_millis(300));
    let msg = |iid: &str, f: &std::path::Path| format!(r#"{{"t":"image","target":"{id}","iid":"{iid}","file":{},"fit":"fill","fadeIn":0,"opacity":1}}"#, serde_json::to_string(&f.to_string_lossy()).unwrap());
    tx.send(Msg::Post(serde_json::from_str(&msg("p1", &file)).unwrap())).unwrap();
    tx.send(Msg::Post(serde_json::from_str(&msg("p2", &bad)).unwrap())).unwrap();
    thread::sleep(Duration::from_millis(800));
    let (_, _, px) = read_like_obs(&id).expect("frame");
    let mid = ((180 * 640 + 320) * 4) as usize;
    let (b, g, r, a) = (px[mid], px[mid + 1], px[mid + 2], px[mid + 3]);
    assert!(r > 200 && g < 60 && b < 60 && a == 255, "centre pixel {:?}", (b, g, r, a));
    let ev = events.lock().unwrap();
    assert!(ev.iter().any(|e| matches!(e, FromOutput::Error { iid, .. } if iid == "p2")), "{ev:?}");
    assert!(!ev.iter().any(|e| matches!(e, FromOutput::Error { iid, .. } if iid == "p1")), "{ev:?}");
  }
}
