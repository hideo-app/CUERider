//! Native video output window: CueRider's own projector / second-screen output.
//!
//! - decoding with Media Foundation (Windows' own, hardware-friendly decoders), one thread
//!   per video (`decode`)
//! - compositing with Direct3D 11, vsync-paced (`gpu`); text cues with DirectWrite (`text`)
//! - a video whose sound plays on a native bus follows that voice's clock: picture and
//!   sound cannot drift apart
//! - window or borderless full screen on any monitor (`player`)
//!
//! It speaks the same messages as the web output page (src/output/main.ts): the UI's
//! VideoProxy drives both the same way. Web outputs (OBS, other PCs) stay web pages.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::audio::plan::{PlanSpec, Slice};
use crate::audio::AudioEngine;

#[cfg(windows)]
mod decode;
#[cfg(windows)]
mod gpu;
/// still pictures (WIC)
mod image;
pub(crate) mod geometry;
#[cfg(windows)]
mod mp4;
#[cfg(windows)]
mod ndi;
#[cfg(windows)]
pub mod obs_plugin;
#[cfg(windows)]
pub mod obs_share;
#[cfg(windows)]
mod player;
#[cfg(windows)]
mod text;
mod timeline;

fn one_i() -> i32 {
  1
}
fn one_f() -> f64 {
  1.0
}

/// a video cue's options (VoiceOptions of the UI, without the URL)
#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Opts {
  #[serde(default)]
  pub start_at: f64,
  #[serde(default)]
  pub end_at: f64,
  #[serde(default)]
  pub fade_in: f64,
  #[serde(default)]
  pub fade_out: f64,
  #[serde(default = "one_i")]
  pub play_count: i32,
  #[serde(default)]
  pub slices: Option<Vec<Slice>>,
  #[serde(default)]
  pub first_slice_play_count: Option<i32>,
  #[serde(default)]
  pub rate: Option<f64>,
  #[serde(default)]
  pub offset: Option<f64>,
  #[serde(default)]
  pub fade_picture: Option<bool>,
}

impl Opts {
  pub fn plan(&self) -> PlanSpec {
    PlanSpec {
      start_at: self.start_at.max(0.0),
      end_at: self.end_at.max(0.0),
      slices: self.slices.clone().unwrap_or_default(),
      first_slice_play_count: self.first_slice_play_count.unwrap_or(1),
      play_count: self.play_count,
    }
  }
  pub fn rate(&self) -> f64 {
    self.rate.filter(|r| *r > 0.0).unwrap_or(1.0)
  }
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Fit {
  Contain,
  Cover,
  Fill,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Fade {
  pub duration: f64,
  pub relative: bool,
  pub opacity: Option<f64>,
  pub rate: Option<f64>,
  /// position, scale, rotation, crop
  pub geometry: Option<geometry::GeoFade>,
  /// the Fade cue's curve: "scurve", "linear", "parametric" (none: the usual shape)
  pub curve: Option<String>,
  pub intensity: Option<f64>,
  pub stop_when_done: bool,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TextStyle {
  pub font: String,
  pub size: f64,
  pub bold: bool,
  pub italic: bool,
  pub color: String,
  pub background: String,
  pub align: String,
  pub position: String,
  pub offset_x: f64,
  pub offset_y: f64,
}

/// the sound voice a picture follows, and the cue seconds between the two
#[derive(Deserialize, Clone, Copy, Debug)]
pub struct ClockRef {
  pub id: u32,
  #[serde(default)]
  pub offset: f64,
}

/// from the UI (VideoProxy / TextProxy / settings), as for the web output page
#[derive(Deserialize, Clone, Debug)]
#[serde(tag = "t", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ToOutput {
  Play {
    iid: String,
    file: String,
    opts: Opts,
    fit: Fit,
    #[serde(default)]
    hold_last_frame: bool,
    #[serde(default = "one_f")]
    opacity: f64,
    #[serde(default)]
    clock: Option<ClockRef>,
    #[serde(default)]
    geometry: geometry::Geometry,
  },
  FadeSpec {
    iid: String,
    spec: Fade,
  },
  Devamp {
    iid: String,
    mode: String,
  },
  Text {
    iid: String,
    text: String,
    style: TextStyle,
    #[serde(default)]
    fade_in: f64,
    #[serde(default = "one_f")]
    opacity: f64,
    #[serde(default)]
    geometry: geometry::Geometry,
  },
  /// a still picture (a Video cue on an image file): shown until stopped
  Image {
    iid: String,
    file: String,
    fit: Fit,
    #[serde(default)]
    fade_in: f64,
    #[serde(default = "one_f")]
    opacity: f64,
    #[serde(default)]
    geometry: geometry::Geometry,
  },
  Stop {
    iid: String,
    #[serde(default)]
    fade: f64,
  },
  Pause {
    iid: String,
  },
  Resume {
    iid: String,
  },
  Seek {
    iid: String,
    time: f64,
  },
  /// the cue's range or loops were edited while it plays
  Replan {
    iid: String,
    spec: PlanSpec,
  },
  Clear,
  Ping,
  Identify {
    text: String,
    #[serde(default)]
    names: HashMap<String, String>,
  },
  /// duck, buses: the window plays no sound
  #[serde(other)]
  Other,
}

/// to the UI, as the web output page sends them (`target` = the bus id)
#[derive(Serialize, Clone, Debug)]
#[serde(tag = "t", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum FromOutput {
  Ready { target: String, playing: Vec<String> },
  Closed { target: String },
  Key { hotkey: String },
  Status { target: String, iid: String, elapsed: f64, duration: f64 },
  Ended { target: String, iid: String },
  SliceEnd { target: String, iid: String },
  /// an output window is now a window ('') or fills that screen
  Screen { target: String, screen: String },
  Error { target: String, iid: String, message: String },
  /// an NDI bus: receivers watching it, or why it cannot send
  Ndi { target: String, receivers: i32, error: Option<String> },
}

pub enum Msg {
  /// boxed: by far the largest message
  Post(Box<ToOutput>),
  /// show the window: "" = a window, else full screen on that screen
  Show(String),
  /// window / full screen choice (applied now if shown, else at the next show). The UI
  /// passes the screen with Show; this one is kept for the player's tests
  #[cfg_attr(not(test), allow(dead_code))]
  Screen(String),
  /// close (hide) the window
  Hide,
  /// the bus got a new name (window title, NDI source name)
  Rename(String),
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Screen {
  /// Windows' display name ("\\.\DISPLAY2"): stable while the monitor stays connected
  pub id: String,
  pub name: String,
  pub number: u32,
  pub width: i32,
  pub height: i32,
  pub primary: bool,
}

/// a video bus drawn here (web outputs are pages: see obs.rs)
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BusConfig {
  pub id: String,
  #[serde(default)]
  pub name: String,
  #[serde(flatten)]
  pub kind: BusKind,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum BusKind {
  Window,
  Ndi { width: u32, height: u32, fps: u32 },
  /// the CueRider OBS plugin's source
  Obs { width: u32, height: u32, fps: u32 },
}

// ------------------------------------------------------------------ load figures

/// what one video bus did since it started (the Performance panel reads deltas)
#[derive(Default)]
pub struct BusStats {
  pub frames: std::sync::atomic::AtomicU64,
  pub draw_ns: std::sync::atomic::AtomicU64,
  /// the slowest frame since the last read (µs)
  pub peak_us: std::sync::atomic::AtomicU64,
  /// frames that came much later than the usual pace
  pub late: std::sync::atomic::AtomicU64,
  pub layers: std::sync::atomic::AtomicU32,
}

static BUS_STATS: Mutex<Option<HashMap<String, Arc<BusStats>>>> = Mutex::new(None);

pub fn bus_stats(id: &str) -> Arc<BusStats> {
  BUS_STATS.lock().unwrap().get_or_insert_with(HashMap::new).entry(id.to_string()).or_default().clone()
}

/// a bus gone: its figures and its last thumbnail with it
pub fn drop_bus_stats(id: &str) {
  if let Some(m) = BUS_STATS.lock().unwrap().as_mut() {
    m.remove(id);
  }
  THUMBS.lock().unwrap().remove(id);
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BusPerf {
  pub id: String,
  pub kind: &'static str,
  pub frames: u64,
  pub draw_ns: u64,
  pub peak_us: u64,
  pub late: u64,
  pub layers: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoPerf {
  pub buses: Vec<BusPerf>,
  pub decoders: u32,
  pub hardware_decoders: u32,
}

impl VideoOutput {
  pub fn perf(&self) -> VideoPerf {
    use std::sync::atomic::Ordering;
    let buses = self.buses.lock().unwrap();
    let stats = BUS_STATS.lock().unwrap();
    let list = buses
      .values()
      .filter_map(|b| {
        let s = stats.as_ref()?.get(&b.config.id)?;
        Some(BusPerf {
          id: b.config.id.clone(),
          kind: match b.config.kind {
            BusKind::Window => "window",
            BusKind::Ndi { .. } => "ndi",
            BusKind::Obs { .. } => "obs",
          },
          frames: s.frames.load(Ordering::Relaxed),
          draw_ns: s.draw_ns.load(Ordering::Relaxed),
          peak_us: s.peak_us.swap(0, Ordering::Relaxed),
          late: s.late.load(Ordering::Relaxed),
          layers: s.layers.load(Ordering::Relaxed),
        })
      })
      .collect();
    #[cfg(windows)]
    let (decoders, hardware_decoders) = (decode::DECODERS.load(Ordering::Relaxed), decode::HW_DECODERS.load(Ordering::Relaxed));
    #[cfg(not(windows))]
    let (decoders, hardware_decoders) = (0, 0);
    VideoPerf { buses: list, decoders, hardware_decoders }
  }
}

/// the first output window, there before the UI says otherwise
pub const FIRST_WINDOW: &str = "window";

struct Bus {
  config: BusConfig,
  tx: mpsc::Sender<Msg>,
}

type SharedEmit = Arc<dyn Fn(FromOutput) + Send + Sync>;
type SharedClock = Arc<dyn Fn(u32) -> Option<Arc<crate::audio::mixer::VoiceShared>> + Send + Sync>;

/// the video buses drawn natively: output windows and NDI sources, one thread each
pub struct VideoOutput {
  buses: Mutex<HashMap<String, Bus>>,
  emit: SharedEmit,
  clock: SharedClock,
}

impl VideoOutput {
  pub fn start(app: AppHandle, audio: Arc<AudioEngine>) -> VideoOutput {
    let emit: SharedEmit = Arc::new(move |m: FromOutput| {
      let _ = app.emit_to("main", "video-output", m);
    });
    let clock: SharedClock = Arc::new(move |id: u32| audio.clock(id));
    let out = VideoOutput { buses: Mutex::new(HashMap::new()), emit, clock };
    out.configure(vec![BusConfig { id: FIRST_WINDOW.into(), name: "Output window".into(), kind: BusKind::Window }]);
    out
  }

  #[cfg(windows)]
  fn spawn(&self, c: &BusConfig) -> Option<mpsc::Sender<Msg>> {
    let kind = match c.kind {
      BusKind::Window => player::Kind::Window,
      BusKind::Ndi { width, height, fps } => player::Kind::Ndi { width, height, fps },
      BusKind::Obs { width, height, fps } => player::Kind::Obs { width, height, fps },
    };
    let (emit, clock) = (self.emit.clone(), self.clock.clone());
    player::start(kind, c.id.clone(), c.name.clone(), Box::new(move |m| emit(m)), Box::new(move |id| clock(id)))
  }

  #[cfg(not(windows))]
  fn spawn(&self, _c: &BusConfig) -> Option<mpsc::Sender<Msg>> {
    None
  }

  /// the buses wanted now: new ones start, removed ones end, a changed NDI format restarts
  pub fn configure(&self, wanted: Vec<BusConfig>) {
    // the OBS plugin's source lists these
    #[cfg(windows)]
    obs_share::publish_index(&wanted.iter().filter(|b| matches!(b.kind, BusKind::Obs { .. })).map(|b| (b.id.clone(), b.name.clone())).collect::<Vec<_>>());
    let mut buses = self.buses.lock().unwrap();
    buses.retain(|id, b| wanted.iter().any(|w| &w.id == id && w.kind == b.config.kind));
    for w in wanted {
      match buses.get_mut(&w.id) {
        Some(b) => {
          if b.config.name != w.name {
            let _ = b.tx.send(Msg::Rename(w.name.clone()));
          }
          b.config = w;
        }
        None => {
          if let Some(tx) = self.spawn(&w) {
            buses.insert(w.id.clone(), Bus { config: w, tx });
          }
        }
      }
    }
  }

  fn send(&self, target: &str, m: Msg) -> Result<(), String> {
    let buses = self.buses.lock().unwrap();
    let b = buses.get(target).ok_or("video output not available")?;
    b.tx.send(m).map_err(|_| "video output closed".to_string())
  }

  fn is_native(&self, target: &str) -> bool {
    self.buses.lock().unwrap().contains_key(target)
  }

  fn broadcast(&self, m: serde_json::Value) {
    // parsed once, before taking the lock
    let Ok(p) = serde_json::from_value::<ToOutput>(m) else { return };
    for b in self.buses.lock().unwrap().values() {
      let _ = b.tx.send(Msg::Post(Box::new(p.clone())));
    }
  }
}

/// thumbnails of the native video buses for the Bus preview: (width, height, RGBA), by bus id
static THUMBS: Mutex<BTreeMap<String, Thumb>> = Mutex::new(BTreeMap::new());
/// width, height, RGBA rows
pub type Thumb = (u32, u32, Vec<u8>);
/// the preview is open until then (ms since the epoch): the buses draw thumbnails only while asked
static THUMBS_UNTIL: AtomicU64 = AtomicU64::new(0);
/// thumbnail width, pixels
pub const THUMB_W: u32 = 240;

/// a steady clock (a wall-clock change never keeps the thumbnails on or off)
use crate::audio::live::now_ms;

/// a bus wants to draw a thumbnail now (the preview asked lately)
pub fn thumbs_wanted() -> bool {
  THUMBS_UNTIL.load(Ordering::Relaxed) > now_ms()
}

/// a bus's latest thumbnail
pub fn put_thumb(id: &str, t: Thumb) {
  THUMBS.lock().unwrap().insert(id.to_string(), t);
}

/// a bus's thumbnail for the Bus preview: [width u32 LE, height u32 LE, RGBA…], empty when
/// it has none yet. Asking keeps the buses drawing them for another moment
#[tauri::command]
pub fn video_thumbnail(target: String) -> tauri::ipc::Response {
  THUMBS_UNTIL.store(now_ms() + 1500, Ordering::Relaxed);
  let thumbs = THUMBS.lock().unwrap();
  let Some((w, h, px)) = thumbs.get(&target) else { return tauri::ipc::Response::new(Vec::new()) };
  let mut out = Vec::with_capacity(8 + px.len());
  out.extend_from_slice(&w.to_le_bytes());
  out.extend_from_slice(&h.to_le_bytes());
  out.extend_from_slice(px);
  tauri::ipc::Response::new(out)
}

#[tauri::command]
pub fn video_configure(buses: Vec<BusConfig>, state: tauri::State<'_, VideoOutput>) {
  state.configure(buses);
}

#[tauri::command]
pub fn video_post(msg: serde_json::Value, state: tauri::State<'_, VideoOutput>) -> Result<(), String> {
  let target = msg.get("target").and_then(|t| t.as_str()).map(str::to_string);
  match target {
    // web outputs get theirs from the web server
    Some(t) if !state.is_native(&t) => Ok(()),
    Some(t) => {
      let m: ToOutput = serde_json::from_value(msg).map_err(|e| e.to_string())?;
      if matches!(m, ToOutput::Other) {
        return Ok(());
      }
      state.send(&t, Msg::Post(Box::new(m)))
    }
    // clear, ping, identify: every bus
    None => {
      state.broadcast(msg);
      Ok(())
    }
  }
}

#[tauri::command]
pub fn video_show(target: String, screen: String, state: tauri::State<'_, VideoOutput>) -> Result<(), String> {
  state.send(&target, Msg::Show(screen))
}

#[tauri::command]
pub fn video_hide(target: String, state: tauri::State<'_, VideoOutput>) -> Result<(), String> {
  state.send(&target, Msg::Hide)
}

/// the NDI runtime: '' = there, else why not
#[tauri::command]
pub fn video_ndi_runtime() -> String {
  #[cfg(windows)]
  {
    ndi::runtime().err().unwrap_or_default()
  }
  #[cfg(not(windows))]
  {
    "NDI: Windows only".into()
  }
}

/// GPU video decoding on / off (Settings → Video), for the videos started from now on
#[tauri::command]
pub fn video_options(hardware: bool) {
  #[cfg(windows)]
  decode::set_hardware(hardware);
  #[cfg(not(windows))]
  let _ = hardware;
}

/// the graphics card hardware decoding uses ('' = none found)
#[tauri::command]
pub async fn video_hardware() -> String {
  #[cfg(windows)]
  {
    decode::hardware_adapter().unwrap_or_default()
  }
  #[cfg(not(windows))]
  {
    String::new()
  }
}

#[tauri::command]
pub fn video_screens() -> Vec<Screen> {
  #[cfg(windows)]
  {
    player::screens()
  }
  #[cfg(not(windows))]
  {
    Vec::new()
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn reads_the_web_page_messages() {
    let m: ToOutput = serde_json::from_str(
      r#"{"t":"play","target":"window","iid":"a1","file":"C:\\v.mp4","opts":{"volumeDb":0,"startAt":1,"endAt":0,"fadeIn":0.5,"fadeOut":0,"playCount":1,"pan":0,"rate":1,"offset":0,"fadePicture":true,"slices":[{"time":3,"playCount":2}]},"fit":"cover","holdLastFrame":true,"opacity":0.8,"audio":"none","clock":{"id":7,"offset":0}}"#,
    )
    .unwrap();
    match m {
      ToOutput::Play { opts, fit, hold_last_frame, clock, .. } => {
        assert_eq!(fit, Fit::Cover);
        assert!(hold_last_frame);
        assert_eq!(clock.unwrap().id, 7);
        assert_eq!(opts.plan().slices.len(), 1);
        assert_eq!(opts.fade_picture, Some(true));
      }
      _ => panic!("not a play"),
    }
    let m: ToOutput = serde_json::from_str(r#"{"t":"fadeSpec","target":"window","iid":"a1","spec":{"duration":2,"curve":"linear","intensity":0.5,"relative":false,"opacity":0,"stopWhenDone":true}}"#).unwrap();
    assert!(matches!(m, ToOutput::FadeSpec { spec: Fade { stop_when_done: true, .. }, .. }));
    let m: ToOutput = serde_json::from_str(r#"{"t":"duck","target":"window","iid":"a1","gain":0.5,"seconds":1}"#).unwrap();
    assert!(matches!(m, ToOutput::Other));
    let s = serde_json::to_string(&FromOutput::SliceEnd { target: "window".into(), iid: "x".into() }).unwrap();
    let b: Vec<BusConfig> = serde_json::from_str(r#"[{"id":"window","name":"Stage","kind":"window"},{"id":"n1","name":"Control","kind":"ndi","width":1920,"height":1080,"fps":25}]"#).unwrap();
    assert_eq!(b[1].kind, BusKind::Ndi { width: 1920, height: 1080, fps: 25 });
    assert_eq!(b[0].kind, BusKind::Window);
    assert_eq!(s, r#"{"t":"sliceEnd","target":"window","iid":"x"}"#);
  }
}
