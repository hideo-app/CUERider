//! Native audio engine: audio cues play here instead of in the WebView.
//!
//! - one cpal output stream per device in use; every bus renders into the stream of its
//!   device through its audio patch (cue outputs → device channels, see `matrix`)
//! - voices stream from disk (see `source`) and are mixed in the device callback
//!   (see `mixer`); the standby / cart cues are prepared ahead so GO only adds a voice
//! - a control thread owns the cpal streams; a state thread reports positions, levels and
//!   meters to the UI ~30 times a second (`audio-state` event)

mod curves;
pub(crate) mod fx;
pub(crate) mod inputs;
pub(crate) mod live;
pub(crate) mod ltc;
pub(crate) mod matrix;
pub(crate) mod mixer;
pub(crate) mod plan;
pub mod perf;
mod source;

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use matrix::{MatrixSpec, Route, Routing};
use mixer::{new_peaks, BusMixer, Cmd, FadeSpec, Peaks, Trash, Voice, VoiceInit, VoiceShared, ST_ENDED, ST_PAUSED, ST_PLAYING};
use fx::ext::FxHost;
use fx::{Chain, FxSpec, Parts};
use mixer::BUS_ID;
use plan::PlanSpec;
use source::{Source, SourceShared, Start};

/// buses the engine can hold: the show's buses (any number, by id) plus the preview one
pub const MAX_BUSES: usize = 32;
const DEFAULT_RATE: u32 = 48000;
/// prepared (preloaded) sources kept at most
const MAX_PREPARED: usize = 64;


// ------------------------------------------------------------------ shared state

struct BusSlot {
  /// locked only by device callbacks (try_lock): a bus renders on one device at a time
  mixer: Mutex<BusMixer>,
  cmds: Mutex<rtrb::Producer<Cmd>>,
  trash: Mutex<rtrb::Consumer<Trash>>,
  peaks: Peaks,
  /// serial of the stream rendering this bus (0 = none)
  stream: AtomicU32,
  /// outputs of its patch (meters)
  outputs: AtomicU32,
  /// sample rate of its device
  rate: AtomicU32,
  /// frames per callback of its device (0 = not known yet)
  block: AtomicU32,
  /// latency of its effects (frames, from the mixer) and the alignment last asked for
  fx_latency: Arc<AtomicU32>,
  align_sent: AtomicU32,
  has_line: AtomicBool,
}

impl BusSlot {
  fn new() -> Self {
    let (ctx, crx) = rtrb::RingBuffer::new(1024);
    let (ttx, trx) = rtrb::RingBuffer::new(1024);
    let peaks = new_peaks();
    let mixer = BusMixer::new(crx, ttx, peaks.clone());
    let fx_latency = mixer.fx_latency.clone();
    BusSlot {
      mixer: Mutex::new(mixer),
      cmds: Mutex::new(ctx),
      trash: Mutex::new(trx),
      peaks,
      stream: AtomicU32::new(0),
      outputs: AtomicU32::new(2),
      rate: AtomicU32::new(DEFAULT_RATE),
      block: AtomicU32::new(0),
      fx_latency,
      align_sent: AtomicU32::new(0),
      has_line: AtomicBool::new(false),
    }
  }

  fn send(&self, cmd: Cmd) -> Result<(), String> {
    self.cmds.lock().unwrap().push(cmd).map_err(|_| "audio engine busy".to_string())
  }

  fn rate(&self) -> u32 {
    self.rate.load(Ordering::Relaxed)
  }

  fn block(&self) -> usize {
    self.block.load(Ordering::Relaxed) as usize
  }
}

struct Shared {
  /// a fixed table, so the audio callback never sees it change shape; buses take a slot by id
  buses: [BusSlot; MAX_BUSES],
  /// slot → bus id (None = free); written by the control thread when the config changes
  names: Mutex<Vec<Option<String>>>,
  /// buses on one device are delayed to the slowest one's effects (EngineConfig.alignBuses)
  align: AtomicBool,
}

impl Shared {
  fn slot(&self, bus: &str) -> Result<usize, String> {
    self.names.lock().unwrap().iter().position(|n| n.as_deref() == Some(bus)).ok_or_else(|| format!("unknown bus {bus}"))
  }

  fn name_of(&self, slot: usize) -> Option<String> {
    self.names.lock().unwrap().get(slot).cloned().flatten()
  }

  /// gives every configured bus a slot (kept across configs); a bus removed from the
  /// config frees its slot and its voices stop
  fn assign(&self, wanted: &[String]) -> Vec<String> {
    let mut names = self.names.lock().unwrap();
    for (i, n) in names.iter_mut().enumerate() {
      if n.as_ref().is_some_and(|n| !wanted.contains(n)) {
        self.buses[i].stream.store(0, Ordering::Relaxed);
        let _ = self.buses[i].send(Cmd::Clear);
        *n = None;
      }
    }
    let mut refused = Vec::new();
    for w in wanted {
      if names.iter().any(|n| n.as_ref() == Some(w)) {
        continue;
      }
      match names.iter().position(|n| n.is_none()) {
        Some(free) => names[free] = Some(w.clone()),
        None => refused.push(w.clone()),
      }
    }
    refused
  }
}

// ------------------------------------------------------------------ config / status

#[derive(Deserialize, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BusConfig {
  pub bus: String,
  /// cpal device id ('' = system default)
  pub device: String,
  /// outputs of the cues on this bus (its audio patch)
  #[serde(default = "two")]
  pub outputs: u32,
  /// cue output → device channel crosspoints of the patch
  #[serde(default = "stereo_routes")]
  pub routes: Vec<Route>,
  pub volume_db: f32,
}

fn two() -> u32 {
  2
}

fn stereo_routes() -> Vec<Route> {
  vec![Route { out: 0, ch: 0, db: 0.0 }, Route { out: 1, ch: 1, db: 0.0 }]
}

impl BusConfig {
  /// two outputs on a channel pair from `start` (tests)
  #[cfg(test)]
  fn stereo(bus: &str, device: &str, start: usize) -> BusConfig {
    BusConfig {
      bus: bus.into(),
      device: device.into(),
      outputs: 2,
      routes: vec![Route { out: 0, ch: start, db: 0.0 }, Route { out: 1, ch: start + 1, db: 0.0 }],
      volume_db: 0.0,
    }
  }
}

#[derive(Deserialize, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EngineConfig {
  pub enabled: bool,
  /// frames per callback for each ASIO device id (missing / 0 = driver default).
  /// WASAPI shared mode has no say: Windows sets the period
  #[serde(default)]
  pub buffers: HashMap<String, u32>,
  /// sample rate for each ASIO device id (missing / 0 = driver default)
  #[serde(default)]
  pub rates: HashMap<String, u32>,
  pub buses: Vec<BusConfig>,
  /// audio inputs (Mic cues play them)
  #[serde(default)]
  pub inputs: Vec<inputs::InputConfig>,
  /// buses on one device wait for the slowest one's effects (they stay on time together)
  #[serde(default = "yes")]
  pub align_buses: bool,
}

fn yes() -> bool {
  true
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DeviceStatus {
  /// requested id ('' = default)
  pub device: String,
  pub name: String,
  /// driver type: "WASAPI", "ASIO"
  pub host: String,
  pub ok: bool,
  pub error: String,
  pub rate: u32,
  pub channels: u16,
  /// frames per callback in use, and the size asked for (0 = driver default)
  pub buffer_frames: u32,
  pub asked_frames: u32,
  /// sample rate asked for (0 = driver default)
  pub asked_rate: u32,
  /// callback → speaker, as reported by the driver
  pub latency_ms: f64,
  pub buses: Vec<String>,
  /// the open stream (load figures: see perf), 0 = none
  #[serde(skip)]
  pub serial: u32,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
  pub id: String,
  pub name: String,
  pub channels: u16,
  pub rate: u32,
  pub is_default: bool,
  pub host: String,
  /// a capture device (audio inputs); ASIO drivers are listed both ways
  #[serde(default)]
  pub input: bool,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DeviceList {
  pub devices: Vec<DeviceInfo>,
  /// this build can use ASIO drivers
  pub asio_available: bool,
}

/// installed ASIO drivers, by name, read from the registry: no driver is loaded
/// (loading one is slow and some show a window)
#[cfg(all(windows, feature = "asio"))]
fn asio_driver_names() -> Vec<String> {
  asio_sys::Asio::new().driver_names()
}

#[cfg(not(all(windows, feature = "asio")))]
fn asio_driver_names() -> Vec<String> {
  Vec::new()
}

/// ASIO drivers are loaded to be listed or looked up, and some show a window when they
/// load: they are only touched when the user asks (scan) or when a bus uses one
fn is_asio(id: cpal::HostId) -> bool {
  id.name().eq_ignore_ascii_case("asio")
}

fn is_asio_device(id: &str) -> bool {
  cpal::DeviceId::from_str(id).is_ok_and(|d| is_asio(d.0))
}

/// "WASAPI" / "ASIO" for a device id ('' = the system host)
fn host_label(id: &str) -> String {
  if is_virtual(id) {
    return "CUERIDER".into();
  }
  let host = cpal::DeviceId::from_str(id).map(|d| d.0).unwrap_or_else(|_| cpal::default_host().id());
  host.name().to_uppercase()
}

// ------------------------------------------------------------------ control thread

enum Ctl {
  Configure(EngineConfig, mpsc::Sender<()>),
  Failed(u32),
  /// an input device stopped (unplugged, driver reset)
  InputFailed(String),
  /// lists the output devices of every audio host (WASAPI, and ASIO when built with it)
  Devices(mpsc::Sender<DeviceList>),
}

struct OpenStream {
  serial: u32,
  /// requested id ('' = default) and the resolved one
  requested: String,
  resolved: String,
  name: String,
  rate: u32,
  channels: u16,
  /// block size asked for when it was opened (0 = driver default)
  asked: u32,
  /// sample rate asked for when it was opened (0 = driver default)
  asked_rate: u32,
  buffer: Arc<AtomicU32>,
  latency_us: Arc<AtomicU64>,
  _stream: StreamHandle,
}

// ------------------------------------------------------------------ virtual devices

/// where a virtual device's sound goes: interleaved stereo f32 at 48 kHz, 10 ms at a time
pub type VirtualSink = Box<dyn FnMut(&[f32]) + Send>;
/// makes the sink of a virtual device id ("virtual:obs:<bus>", "virtual:web:<output>")
pub type VirtualFactory = Box<dyn Fn(&str) -> Option<VirtualSink> + Send + Sync>;

static VIRTUAL: std::sync::OnceLock<VirtualFactory> = std::sync::OnceLock::new();

/// the app's virtual devices: the OBS plugin's sources, the web outputs
pub fn set_virtual_devices(f: VirtualFactory) {
  let _ = VIRTUAL.set(f);
}

pub const VIRTUAL_PREFIX: &str = "virtual:";

fn is_virtual(id: &str) -> bool {
  id.starts_with(VIRTUAL_PREFIX)
}

const VIRTUAL_RATE: u32 = 48_000;
const VIRTUAL_BLOCK: usize = 480;

/// a virtual device: a thread with its own clock mixing its buses into a sink
struct VirtualStream {
  stop: Arc<AtomicBool>,
  thread: Option<thread::JoinHandle<()>>,
}

impl Drop for VirtualStream {
  fn drop(&mut self) {
    self.stop.store(true, Ordering::Relaxed);
    if let Some(t) = self.thread.take() {
      let _ = t.join();
    }
  }
}

enum StreamHandle {
  #[allow(dead_code)]
  Cpal(cpal::Stream),
  #[allow(dead_code)]
  Virtual(VirtualStream),
}

fn start_virtual(serial: u32, shared: Arc<Shared>, mut sink: VirtualSink, buffer: Arc<AtomicU32>) -> VirtualStream {
  let stop = Arc::new(AtomicBool::new(false));
  let s = stop.clone();
  let thread = thread::Builder::new()
    .name(format!("cuerider-audio-virtual-{serial}"))
    .spawn(move || {
      let mut mix = vec![0f32; VIRTUAL_BLOCK * 2];
      let stats = perf::stream(serial);
      let start = Instant::now();
      let mut produced: u64 = 0;
      buffer.store(VIRTUAL_BLOCK as u32, Ordering::Relaxed);
      while !s.load(Ordering::Relaxed) {
        let due = (start.elapsed().as_secs_f64() * VIRTUAL_RATE as f64) as u64;
        // a stall (sleep, debugger) does not make it race to catch up
        if due > produced + VIRTUAL_RATE as u64 / 4 {
          produced = due - VIRTUAL_BLOCK as u64;
        }
        while produced + VIRTUAL_BLOCK as u64 <= due {
          let t0 = Instant::now();
          mix.fill(0.0);
          mix_buses(&shared, serial, &mut mix, 2, VIRTUAL_RATE, 0);
          for v in mix.iter_mut() {
            *v = v.clamp(-1.0, 1.0);
          }
          sink(&mix);
          stats.record(t0.elapsed(), VIRTUAL_BLOCK, VIRTUAL_RATE);
          produced += VIRTUAL_BLOCK as u64;
        }
        // asleep until the next block is due (a late wake-up is caught up above)
        let next = Duration::from_secs_f64((produced + VIRTUAL_BLOCK as u64) as f64 / VIRTUAL_RATE as f64);
        if let Some(wait) = next.checked_sub(start.elapsed()) {
          thread::sleep(wait);
        }
      }
    })
    .expect("virtual audio thread");
  VirtualStream { stop, thread: Some(thread) }
}

/// every bus playing on stream `serial`, mixed into `mix`
fn mix_buses(shared: &Shared, serial: u32, mix: &mut [f32], channels: usize, rate: u32, lat: u64) {
  for b in shared.buses.iter() {
    if b.stream.load(Ordering::Relaxed) != serial {
      continue;
    }
    if let Ok(mut m) = b.mixer.try_lock() {
      m.render(mix, channels, rate, lat);
    }
  }
}


fn device_name(d: &cpal::Device) -> String {
  d.description().map(|x| x.name().to_string()).unwrap_or_else(|_| "?".into())
}

fn build_stream<T>(
  device: &cpal::Device,
  config: &cpal::StreamConfig,
  serial: u32,
  shared: Arc<Shared>,
  buffer: Arc<AtomicU32>,
  latency_us: Arc<AtomicU64>,
  ctl: mpsc::Sender<Ctl>,
) -> Result<cpal::Stream, String>
where
  T: SizedSample + FromSample<f32>,
{
  let channels = config.channels as usize;
  let rate = config.sample_rate;
  let mut scratch = vec![0f32; 8192 * channels];
  let stats = perf::stream(serial);
  let data = move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
    let t0 = Instant::now();
    let ts = info.timestamp();
    let lat = ts.playback.duration_since(&ts.callback).map_or(0, |d| d.as_micros() as u64);
    latency_us.store(lat, Ordering::Relaxed);
    buffer.store((data.len() / channels) as u32, Ordering::Relaxed);
    if scratch.len() < data.len() {
      scratch.resize(data.len(), 0.0);
    }
    let mix = &mut scratch[..data.len()];
    mix.fill(0.0);
    mix_buses(&shared, serial, mix, channels, rate, lat);
    for (o, s) in data.iter_mut().zip(mix.iter()) {
      *o = T::from_sample(s.clamp(-1.0, 1.0));
    }
    stats.record(t0.elapsed(), data.len() / channels, rate);
  };
  let err = move |e: cpal::StreamError| {
    log::warn!("audio stream {serial}: {e}");
    let _ = ctl.send(Ctl::Failed(serial));
  };
  device.build_output_stream::<T, _, _>(config, data, err, None).map_err(|e| e.to_string())
}

struct Control {
  shared: Arc<Shared>,
  /// audio hosts opened so far (an ASIO host loads its drivers: kept on this thread, once)
  hosts: Vec<(cpal::HostId, cpal::Host)>,
  streams: Vec<OpenStream>,
  config: EngineConfig,
  errors: HashMap<String, String>,
  /// the ASIO device last opened: kept (its driver stays loaded) so reopening it, e.g. for a
  /// new block size, does not look it up again
  asio_device: Option<(String, cpal::Device)>,
  /// the rate each device ran at when first opened: "driver default" goes back to it
  /// (an ASIO driver keeps the last rate it was set to)
  driver_rates: HashMap<String, u32>,
  next_serial: u32,
  tx: mpsc::Sender<Ctl>,
  status: Arc<Mutex<Vec<DeviceStatus>>>,
  /// the audio inputs' taps, shared with the engine
  inputs: inputs::Inputs,
  /// capture streams open
  in_streams: Vec<inputs::InStream>,
}

impl Control {
  fn host(&mut self, id: cpal::HostId) -> Option<&cpal::Host> {
    if !self.hosts.iter().any(|(h, _)| *h == id) {
      let host = cpal::host_from_id(id).ok()?;
      self.hosts.push((id, host));
    }
    self.hosts.iter().find(|(h, _)| *h == id).map(|(_, h)| h)
  }

  /// '' = the default output of the system host; otherwise a device id, which names its host
  fn find_device(&mut self, id: &str) -> Option<cpal::Device> {
    if id.is_empty() {
      return self.host(cpal::default_host().id())?.default_output_device();
    }
    let did = cpal::DeviceId::from_str(id).ok()?;
    if is_asio(did.0) {
      if let Some((kept, dev)) = &self.asio_device {
        if kept == id {
          return Some(dev.clone());
        }
      }
      // ASIO loads one driver at a time: let the previous one go first
      self.asio_device = None;
      let dev = self.host(did.0)?.device_by_id(&did)?;
      self.asio_device = Some((id.to_string(), dev.clone()));
      return Some(dev);
    }
    self.host(did.0)?.device_by_id(&did)
  }

  fn devices(&mut self) -> DeviceList {
    let default_host = cpal::default_host().id();
    let mut out = Vec::new();
    let mut asio_available = false;
    for hid in cpal::available_hosts() {
      if is_asio(hid) {
        asio_available = true;
        // names only; channels and rate are known for the driver in use (from its stream)
        for name in asio_driver_names() {
          let id = format!("{hid}:{name}");
          let open = self.streams.iter().find(|s| s.resolved == id);
          let (channels, rate) = open.map_or((0, 0), |s| (s.channels, s.rate));
          out.push(DeviceInfo { id: id.clone(), name: name.clone(), channels, rate, is_default: false, host: hid.name().to_string(), input: false });
          out.push(DeviceInfo { id, name, channels: 0, rate, is_default: false, host: hid.name().to_string(), input: true });
        }
        continue;
      }
      out.extend(self.list_host(hid, default_host));
      out.extend(self.list_inputs(hid, default_host));
    }
    DeviceList { devices: out, asio_available }
  }

  fn list_host(&mut self, hid: cpal::HostId, default_host: cpal::HostId) -> Vec<DeviceInfo> {
    let mut out = Vec::new();
    {
      let Some(host) = self.host(hid) else { return out };
      let def = if hid == default_host { host.default_output_device().and_then(|d| d.id().ok()).map(|i| i.to_string()) } else { None };
      let Ok(devices) = host.output_devices() else { return out };
      for d in devices {
        let Ok(id) = d.id().map(|i| i.to_string()) else { continue };
        let (channels, rate) = d.default_output_config().map(|c| (c.channels(), c.sample_rate())).unwrap_or((0, 0));
        out.push(DeviceInfo { is_default: def.as_deref() == Some(id.as_str()), id, name: device_name(&d), channels, rate, host: hid.name().to_string(), input: false });
      }
    }
    out
  }

  /// block size wanted for a device: only ASIO drivers take one
  /// sample rate wanted for a device: only ASIO drivers take one (WASAPI: the Windows mix rate)
  fn wanted_rate(&self, requested: &str) -> u32 {
    if is_asio_device(requested) {
      self.config.rates.get(requested).copied().unwrap_or(0)
    } else {
      0
    }
  }

  fn wanted_buffer(&self, requested: &str) -> u32 {
    if is_asio_device(requested) {
      self.config.buffers.get(requested).copied().unwrap_or(0)
    } else {
      0
    }
  }

  /// closes the streams whose block size no longer matches the config (reopened by `apply`)
  fn drop_resized(&mut self) {
    let stale: Vec<u32> = self
      .streams
      .iter()
      .filter(|s| s.asked != self.wanted_buffer(&s.requested) || s.asked_rate != self.wanted_rate(&s.requested))
      .map(|s| s.serial)
      .collect();
    if stale.is_empty() {
      return;
    }
    // an ASIO driver keeps the buffers it was prepared with: it is let go and loaded again
    if self.streams.iter().any(|s| stale.contains(&s.serial) && is_asio_device(&s.resolved)) {
      self.asio_device = None;
    }
    for b in self.shared.buses.iter() {
      if stale.contains(&b.stream.load(Ordering::Relaxed)) {
        b.stream.store(0, Ordering::Relaxed);
      }
    }
    self.streams.retain(|s| !stale.contains(&s.serial));
  }

  fn open(&mut self, requested: &str) -> Result<usize, String> {
    // a device already open is reused without looking it up again (an ASIO lookup loads drivers)
    if let Some(i) = self.streams.iter().position(|s| s.requested == requested || (!requested.is_empty() && s.resolved == requested)) {
      return Ok(i);
    }
    if is_virtual(requested) {
      return self.open_virtual(requested);
    }
    if is_asio_device(requested) {
      // another ASIO driver still open would keep this one from loading
      let other: Vec<u32> = self.streams.iter().filter(|s| is_asio_device(&s.resolved) && s.resolved != requested).map(|s| s.serial).collect();
      for b in self.shared.buses.iter() {
        if other.contains(&b.stream.load(Ordering::Relaxed)) {
          b.stream.store(0, Ordering::Relaxed);
        }
      }
      self.streams.retain(|s| !other.contains(&s.serial));
    }
    let device = self.find_device(requested).ok_or_else(|| "device not found".to_string())?;
    let resolved = device.id().map(|i| i.to_string()).unwrap_or_default();
    if let Some(i) = self.streams.iter().position(|s| s.resolved == resolved && !resolved.is_empty()) {
      return Ok(i);
    }
    let def = device.default_output_config().map_err(|e| e.to_string())?;
    let mut config = def.config();
    let asked = self.wanted_buffer(requested);
    if asked > 0 {
      config.buffer_size = cpal::BufferSize::Fixed(asked);
    }
    let asked_rate = self.wanted_rate(requested);
    let own_rate = *self.driver_rates.entry(requested.to_string()).or_insert(def.sample_rate());
    config.sample_rate = if asked_rate > 0 { asked_rate } else { own_rate };
    self.next_serial += 1;
    let serial = self.next_serial;
    let buffer = Arc::new(AtomicU32::new(0));
    let latency = Arc::new(AtomicU64::new(0));
    let build = |config: &cpal::StreamConfig| {
      let (s, b, l, t) = (self.shared.clone(), buffer.clone(), latency.clone(), self.tx.clone());
      match def.sample_format() {
        cpal::SampleFormat::F32 => build_stream::<f32>(&device, config, serial, s, b, l, t),
        cpal::SampleFormat::F64 => build_stream::<f64>(&device, config, serial, s, b, l, t),
        cpal::SampleFormat::I16 => build_stream::<i16>(&device, config, serial, s, b, l, t),
        cpal::SampleFormat::I32 => build_stream::<i32>(&device, config, serial, s, b, l, t),
        cpal::SampleFormat::U16 => build_stream::<u16>(&device, config, serial, s, b, l, t),
        // ASIO drivers often use 24-bit samples
        cpal::SampleFormat::I24 => build_stream::<cpal::I24>(&device, config, serial, s, b, l, t),
        f => Err(format!("unsupported sample format {f}")),
      }
    };
    // a block size, then a sample rate, the driver refuses falls back to its default
    let stream = match build(&config) {
      Ok(s) => s,
      Err(e) if config.buffer_size != cpal::BufferSize::Default || config.sample_rate != def.sample_rate() => {
        log::warn!("buffer {asked} / rate {asked_rate}: {e}, trying the driver defaults");
        config.buffer_size = cpal::BufferSize::Default;
        match build(&config) {
          Ok(s) => s,
          Err(e) if config.sample_rate != def.sample_rate() => {
            log::warn!("rate {asked_rate}: {e}, using {}", def.sample_rate());
            config.sample_rate = def.sample_rate();
            build(&config)?
          }
          Err(e) => return Err(e),
        }
      }
      Err(e) => return Err(e),
    };
    stream.play().map_err(|e| e.to_string())?;
    self.streams.push(OpenStream {
      serial,
      requested: requested.to_string(),
      resolved,
      name: device_name(&device),
      rate: config.sample_rate,
      channels: config.channels,
      asked,
      asked_rate,
      buffer,
      latency_us: latency,
      _stream: StreamHandle::Cpal(stream),
    });
    Ok(self.streams.len() - 1)
  }

  /// a virtual device (OBS source, web output): stereo, 48 kHz, its own clock
  fn open_virtual(&mut self, requested: &str) -> Result<usize, String> {
    let factory = VIRTUAL.get().ok_or("virtual devices not available")?;
    let sink = factory(&requested[VIRTUAL_PREFIX.len()..]).ok_or("virtual device not available")?;
    self.next_serial += 1;
    let serial = self.next_serial;
    let buffer = Arc::new(AtomicU32::new(0));
    let stream = start_virtual(serial, self.shared.clone(), sink, buffer.clone());
    self.streams.push(OpenStream {
      serial,
      requested: requested.to_string(),
      resolved: requested.to_string(),
      name: requested[VIRTUAL_PREFIX.len()..].to_string(),
      rate: VIRTUAL_RATE,
      channels: 2,
      asked: 0,
      asked_rate: 0,
      buffer,
      latency_us: Arc::new(AtomicU64::new(10_000)),
      _stream: StreamHandle::Virtual(stream),
    });
    Ok(self.streams.len() - 1)
  }

  /// opens / closes streams and routes the buses to match the config
  fn apply(&mut self) {
    self.errors.clear();
    let mut used = Vec::new();
    let shared = self.shared.clone();
    let wanted: Vec<String> = self.config.buses.iter().map(|b| b.bus.clone()).collect();
    for bus in shared.assign(&wanted) {
      log::warn!("audio: too many buses, {bus} is not played");
    }
    for cfg in self.config.buses.clone() {
      let Ok(i) = shared.slot(&cfg.bus) else { continue };
      let slot = &shared.buses[i];
      let routing = Routing::new(cfg.outputs as usize, &cfg.routes);
      slot.outputs.store(routing.outputs as u32, Ordering::Relaxed);
      let _ = slot.send(Cmd::Routing(routing));
      let _ = slot.send(Cmd::Volume(cfg.volume_db));
      if !self.config.enabled {
        slot.stream.store(0, Ordering::Relaxed);
        continue;
      }
      match self.open(&cfg.device) {
        Ok(si) => {
          let s = &self.streams[si];
          slot.rate.store(s.rate, Ordering::Relaxed);
          // the block asked for (ASIO), else what the callbacks have been
          let b = s.buffer.load(Ordering::Relaxed).max(s.asked);
          slot.block.store(b, Ordering::Relaxed);
          slot.stream.store(s.serial, Ordering::Relaxed);
          used.push(s.serial);
        }
        Err(e) => {
          slot.stream.store(0, Ordering::Relaxed);
          self.errors.insert(cfg.device.clone(), e);
        }
      }
    }
    // streams nobody renders on are closed (after the buses left them)
    self.streams.retain(|s| used.contains(&s.serial));
    perf::forget_except(&self.streams.iter().map(|s| s.serial).collect::<Vec<_>>());
    // no bus on ASIO any more: let the driver go (other programs can use the card)
    if !self.streams.iter().any(|s| is_asio_device(&s.resolved)) {
      self.asio_device = None;
    }
    for s in &self.streams {
      log::info!("audio: {} open, {} Hz, {} ch", s.name, s.rate, s.channels);
    }
    for (dev, e) in &self.errors {
      log::warn!("audio: device {dev:?}: {e}");
    }
    self.apply_inputs();
    self.publish();
  }

  fn publish(&self) {
    let mut out: Vec<DeviceStatus> = self
      .streams
      .iter()
      .map(|s| DeviceStatus {
        device: s.requested.clone(),
        name: s.name.clone(),
        host: host_label(&s.resolved),
        ok: true,
        error: String::new(),
        rate: s.rate,
        channels: s.channels,
        buffer_frames: s.buffer.load(Ordering::Relaxed),
        asked_frames: s.asked,
        asked_rate: s.asked_rate,
        latency_ms: s.latency_us.load(Ordering::Relaxed) as f64 / 1000.0,
        buses: self
          .shared
          .buses
          .iter()
          .enumerate()
          .filter(|(_, b)| b.stream.load(Ordering::Relaxed) == s.serial)
          .filter_map(|(i, _)| self.shared.name_of(i))
          .collect(),
        serial: s.serial,
      })
      .collect();
    for (dev, e) in &self.errors {
      out.push(DeviceStatus {
        device: dev.clone(),
        name: dev.clone(),
        host: host_label(dev),
        ok: false,
        error: e.clone(),
        rate: 0,
        channels: 0,
        buffer_frames: 0,
        asked_frames: self.wanted_buffer(dev),
        asked_rate: self.wanted_rate(dev),
        latency_ms: 0.0,
        buses: self.config.buses.iter().filter(|b| &b.device == dev).map(|b| b.bus.clone()).collect(),
        serial: 0,
      });
    }
    *self.status.lock().unwrap() = out;
  }

  /// when to try failed devices again: soon, but rarely for ASIO (a lookup loads every driver)
  fn retry_time(&self, soon: u64) -> Option<Instant> {
    if self.errors.is_empty() {
      return None;
    }
    let only_asio = self.errors.keys().all(|d| is_asio_device(d));
    Some(Instant::now() + Duration::from_secs(if only_asio { 15 } else { soon }))
  }

  fn run(mut self, rx: mpsc::Receiver<Ctl>) {
    let mut retry_at: Option<Instant> = None;
    loop {
      match rx.recv_timeout(Duration::from_millis(500)) {
        Ok(Ctl::Configure(cfg, done)) => {
          // a device given a new block size is reopened (the others keep playing)
          self.config = cfg;
          self.drop_resized();
          self.apply();
          retry_at = self.retry_time(2);
          let _ = done.send(());
        }
        Ok(Ctl::Failed(serial)) => {
          // device lost (unplugged, driver reset): drop it and try again shortly
          for b in self.shared.buses.iter() {
            let _ = b.stream.compare_exchange(serial, 0, Ordering::Relaxed, Ordering::Relaxed);
          }
          if let Some(s) = self.streams.iter().find(|s| s.serial == serial) {
            self.errors.insert(s.requested.clone(), "device lost".into());
          }
          self.streams.retain(|s| s.serial != serial);
          self.publish();
          retry_at = self.retry_time(1);
        }
        Ok(Ctl::InputFailed(dev)) => {
          self.input_failed(&dev);
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
          if retry_at.is_some_and(|t| Instant::now() >= t) && self.config.enabled {
            self.apply();
            retry_at = self.retry_time(2);
          } else {
            // a DAW plugin that came along, an input device back
            if self.config.enabled && self.inputs_missing() {
              self.apply_inputs();
            }
            self.publish();
          }
        }
        Ok(Ctl::Devices(reply)) => {
          let _ = reply.send(self.devices());
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => return,
      }
    }
  }
}

// ------------------------------------------------------------------ engine

/// a chain's channels for a file's (not known yet: stereo)
fn fx_channels(channels: u32) -> usize {
  if channels == 0 { 2 } else { (channels as usize).min(matrix::MAXC) }
}

#[derive(Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PrepItem {
  pub bus: String,
  pub path: String,
  pub plan: PlanSpec,
  /// the file's channels if known (0 = not known)
  #[serde(default)]
  pub channels: u32,
  /// the cue's effects: with plugins, their instances are started ahead too
  #[serde(default)]
  pub effects: Vec<FxSpec>,
  #[serde(default)]
  pub fx_owner: String,
}

#[derive(Hash, PartialEq, Eq, Clone)]
struct PrepKey {
  path: String,
  plan: String,
  rate: u32,
}

struct VoiceEntry {
  bus: usize,
  shared: Arc<VoiceShared>,
  path: String,
  spec: PlanSpec,
  speed: f64,
  /// the source being heard, and the one waiting to take over (a devamp, a replan)
  current: Arc<SourceShared>,
  pending: Option<Pending>,
  /// source switches already followed (VoiceShared::swaps)
  seen_swaps: u32,
  /// state already reported as ended
  gone: bool,
  /// what the UI said the voice is (its instance): a reloaded page finds its voices by it
  tag: String,
  /// its effects, by owner (a Mic cue: its input's, then its own)
  fx: Option<Parts>,
}

/// a source waiting for its frame to take over from the one heard (Cmd::Splice)
struct Pending {
  source: Arc<SourceShared>,
  /// a devamp, and whether of the whole cue; None = a replan
  whole: Option<bool>,
  /// how a source under the plan in force starts there, before any devamp; the frame of the
  /// source heard it takes over at; its base (see Cmd::Splice)
  start: Start,
  at: u64,
  base: Option<f64>,
}

impl VoiceEntry {
  /// a new source from `start` (seek, replan), replacing the one heard and any splice waiting
  fn reopen(&mut self, start: Start, rate: u32) -> Box<Source> {
    let src = Box::new(Source::open(&self.path, &self.spec, start, rate, self.current.channels()));
    self.current = src.shared.clone();
    self.pending = None;
    src
  }

  /// the source waiting has taken over (the mixer counts the switches)
  fn follow(&mut self) {
    let swaps = self.shared.swaps.load(Ordering::Relaxed);
    if swaps != self.seen_swaps {
      self.seen_swaps = swaps;
      if let Some(p) = self.pending.take() {
        self.current = p.source;
      }
    }
  }
}

/// seconds a replan's source has to open and fill before it takes over (else: reopened)
const SPLICE_LEAD: f64 = 0.25;

/// a replan taken without a gap: the pass heard plays on in its source up to frame `at`, where
/// a source under the new plan, started with `start`, takes over (Cmd::Splice, `base`)
struct Seamless {
  start: Start,
  at: u64,
  base: f64,
}

/// whether a replan can go on without opening the source again from where it is (which leaves
/// a short gap while the new one fills): only when the position does not move (`resumed` is
/// the heard `time`) and the switch is far enough ahead. The pass heard (`mark`, of the plan
/// `old`) plays on to its end, or to the new end of its segment if that comes first; with a
/// later end, the new source starts where the pass ends. `fresh`: the new plan as built,
/// `plan`: it restarted at `time` with the devamp carried; `read`: frames of the source heard
/// read so far
#[allow(clippy::too_many_arguments)]
fn seamless(fresh: &plan::SegmentPlan, plan: &plan::SegmentPlan, old: &plan::SegmentPlan, mark: &source::PassMark, time: f64, resumed: f64, read: u64, rate: u32) -> Option<Seamless> {
  if (resumed - time).abs() > 1e-6 {
    return None;
  }
  // a pass to the end of the file: its last frame is not known before it is decoded
  let to = mark.to?;
  let old_end = mark.plan_after.pass()?.end;
  let seg = plan.pass()?;
  let frame_of = |t: f64| mark.from + ((t - mark.begin_time) * rate as f64).round().max(0.0) as u64;
  let s = if (seg.end - old_end).abs() < 1e-6 {
    // same end: the new plan from the end of the pass on
    Seamless { start: Start::Continue(plan.clone()), at: to, base: seg.end - seg.start }
  } else if seg.end > old_end {
    // a later end: the rest of the segment from where the pass ends, then the new plan
    let mut p = fresh.clone();
    p.restart_at(old_end);
    p.carry_devamp(old);
    Seamless { start: Start::Resume(p, old_end), at: to, base: old_end - seg.start }
  } else {
    // an earlier end (still ahead): the pass is cut there, the new plan goes on
    Seamless { start: Start::Continue(plan.clone()), at: frame_of(seg.end).min(to), base: seg.end - seg.start }
  };
  (s.at >= read + (SPLICE_LEAD * rate as f64) as u64).then_some(s)
}

/// a start with a devamp applied to its plan
fn devamped(start: Start, whole: bool) -> Start {
  match start {
    Start::Continue(mut p) => {
      p.devamp(whole);
      Start::Continue(p)
    }
    Start::Resume(mut p, t) => {
      p.devamp(whole);
      Start::Resume(p, t)
    }
    s => s,
  }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayReq {
  pub id: u32,
  pub bus: String,
  pub path: String,
  pub plan: PlanSpec,
  /// file seconds after the start point (load to time)
  #[serde(default)]
  pub offset: f64,
  pub volume_db: f32,
  pub trim_db: f32,
  pub pan: f32,
  pub fade_in: f64,
  pub fade_out: f64,
  /// playback rate (changes pitch)
  #[serde(default = "one")]
  pub speed: f64,
  /// level envelope (cue seconds, dB), sorted
  #[serde(default)]
  pub envelope: Vec<mixer::EnvPoint>,
  /// crosspoints file channel → cue output (linear); none = the default matrix
  #[serde(default)]
  pub matrix: Option<MatrixSpec>,
  /// the file's channels if known (0 = not known)
  #[serde(default)]
  pub channels: u32,
  /// opaque, for the UI (see `audio_voices`)
  #[serde(default)]
  pub tag: String,
  /// the cue's effects, and who they belong to ("cue:<id>")
  #[serde(default)]
  pub effects: Vec<FxSpec>,
  #[serde(default)]
  pub fx_owner: String,
}

fn one() -> f64 {
  1.0
}

/// a Timecode cue's LTC: endless, at a fixed level, on the first output of the bus
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LtcReq {
  pub id: u32,
  pub bus: String,
  /// 24, 25, 29.97 (drop-frame), 30
  pub fps: f64,
  /// timecode label number it starts on
  pub start_frame: u64,
  pub level_db: f32,
  /// opaque, for the UI (see `audio_voices`)
  #[serde(default)]
  pub tag: String,
}

/// a Mic cue's voice: an audio input on a bus
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputReq {
  pub id: u32,
  pub bus: String,
  /// the input's id (settings)
  pub input: String,
  pub volume_db: f32,
  #[serde(default)]
  pub pan: f32,
  #[serde(default)]
  pub fade_in: f64,
  #[serde(default)]
  pub matrix: Option<MatrixSpec>,
  #[serde(default)]
  pub tag: String,
  /// the cue's effects (after its input's)
  #[serde(default)]
  pub effects: Vec<FxSpec>,
  #[serde(default)]
  pub fx_owner: String,
}

/// a voice still in the engine, for a reloaded page

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoice {
  pub id: u32,
  pub tag: String,
  pub bus: String,
  pub path: String,
  pub state: &'static str,
  pub elapsed: f64,
  pub duration: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoices {
  pub voices: Vec<LiveVoice>,
  /// highest voice id the engine has seen: new ids start above it
  pub max_id: u32,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Op {
  Stop { fade: f64 },
  Pause,
  Resume,
  Seek { time: f64 },
  Fade {
    spec: FadeSpec,
    /// crosspoints to fade to
    #[serde(default)]
    matrix: Option<MatrixSpec>,
    /// effect parameters to fade
    #[serde(default)]
    fx: Vec<FxFadeReq>,
  },
  Duck { gain: f32, seconds: f64 },
  /// leave the current loop: `whole` = ignore every loop from now on
  Devamp { whole: bool },
  /// the cue's range or loops were edited while it plays: it carries on under the new plan
  Replan { spec: PlanSpec },
}

/// an effect chain's meters for the UI
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FxMeter {
  /// gain reduction per slot, dB
  pub gr: Vec<f32>,
  pub latency_ms: f32,
  /// its latency is made up for (a file read ahead): heard on time
  pub compensated: bool,
}

/// one effect parameter of a Fade cue: the slot (by id), the parameter (built-in key or
/// CLAP id), where from (a plugin's: the UI knows it), where to
#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FxFadeReq {
  pub slot: String,
  pub key: String,
  #[serde(default)]
  pub from: Option<f32>,
  pub to: f32,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct VoiceState {
  id: u32,
  state: &'static str,
  /// cue seconds
  elapsed: f64,
  level_db: f32,
  /// cue seconds, 0 = not known yet or endless
  duration: f64,
  /// loops forever (until a devamp)
  infinite: bool,
  splices: u32,
  /// seeks taken in by the mixer (the UI ignores reports from before its latest seek)
  seeks: u32,
  start_latency_ms: f64,
  error: Option<String>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct StatePayload {
  voices: Vec<VoiceState>,
  /// per bus, one peak per cue output
  peaks: HashMap<String, Vec<f32>>,
  /// per audio input, its peak (meters)
  inputs: HashMap<String, f32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DevicePerf {
  pub device: String,
  pub name: String,
  pub host: String,
  pub rate: u32,
  pub buffer_frames: u32,
  pub buses: Vec<String>,
  pub calls: u64,
  pub busy_ns: u64,
  pub budget_ns: u64,
  /// heaviest callback since the last read, as a share of its block
  pub peak: f64,
  pub late: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioPerf {
  pub devices: Vec<DevicePerf>,
  pub voices: usize,
  pub prepared: usize,
  pub underruns: u64,
  pub decoders: u32,
}

/// the prep list asked for, and the sources opened ahead for it
type Prepared = (Vec<PrepItem>, HashMap<PrepKey, Box<Source>>);
/// a chain started ahead: its effects (all of them, in order), their parts, the chain
type ReadyFx = (Vec<FxSpec>, Parts, Box<Chain>);
/// a Mic cue's chain started ahead, with the cue it is for
type ReadyMic = (MicPrep, Vec<FxSpec>, Parts, Box<Chain>);

pub struct AudioEngine {
  shared: Arc<Shared>,
  ctl: Mutex<mpsc::Sender<Ctl>>,
  voices: Mutex<HashMap<u32, VoiceEntry>>,
  prepared: Mutex<Prepared>,
  status: Arc<Mutex<Vec<DeviceStatus>>>,
  /// highest voice id played: a reloaded page starts its ids above it
  max_id: AtomicU32,
  /// the audio inputs' taps (written by the control thread)
  inputs: inputs::Inputs,
  /// CLAP plugins (another process)
  pub fx_host: FxHost,
  /// the buses' effects (their chains are in their mixers)
  bus_fx: Mutex<HashMap<String, Parts>>,
  /// the inputs' effects (put before a Mic cue's own)
  input_fx: Mutex<HashMap<String, Vec<FxSpec>>>,
  /// effects started ahead for prepared sources (with plugins).
  /// Lock order: always `prepared` first, then `prepared_fx` (never the other way)
  prepared_fx: Mutex<HashMap<PrepKey, ReadyFx>>,
  /// Mic cues in standby / on carts with plugins: their chains started ahead, by
  /// (bus, input, owner); kept while asked for
  prepared_mic: Mutex<(Vec<MicPrep>, Vec<ReadyMic>)>,
}

/// a Mic cue whose plugins are started ahead
#[derive(Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MicPrep {
  pub bus: String,
  pub input: String,
  pub fx_owner: String,
  pub effects: Vec<FxSpec>,
}

impl AudioEngine {
  pub fn start(app: AppHandle) -> Arc<AudioEngine> {
    let a2 = app.clone();
    let e = Self::start_with(Box::new(move |p| {
      let _ = app.emit_to("main", "audio-state", p);
    }));
    e.fx_host.set_emitter(Box::new(move |ev| {
      let _ = a2.emit_to("main", "fx-event", ev);
    }));
    e
  }

  fn start_with(emit: Box<dyn Fn(StatePayload) + Send>) -> Arc<AudioEngine> {
    let shared = Arc::new(Shared { buses: std::array::from_fn(|_| BusSlot::new()), names: Mutex::new(vec![None; MAX_BUSES]), align: AtomicBool::new(true) });
    let (tx, rx) = mpsc::channel();
    let status = Arc::new(Mutex::new(Vec::new()));
    let ins: inputs::Inputs = Arc::new(Mutex::new(inputs::InputTable::default()));
    let (sh, ctl_tx, st, ins2) = (shared.clone(), tx.clone(), status.clone(), ins.clone());
    // cpal objects stay on this thread (streams are not Send on every platform)
    thread::Builder::new()
      .name("cuerider-audio-ctl".into())
      .spawn(move || {
        let control = Control {
          shared: sh,
          hosts: Vec::new(),
          streams: Vec::new(),
          config: EngineConfig::default(),
          errors: HashMap::new(),
          asio_device: None,
          driver_rates: HashMap::new(),
          next_serial: 0,
          tx: ctl_tx,
          status: st,
          inputs: ins2,
          in_streams: Vec::new(),
        };
        control.run(rx)
      })
      .expect("audio control thread");
    let engine = Arc::new(AudioEngine {
      shared,
      ctl: Mutex::new(tx),
      voices: Mutex::new(HashMap::new()),
      prepared: Mutex::new((Vec::new(), HashMap::new())),
      status,
      max_id: AtomicU32::new(0),
      inputs: ins,
      fx_host: FxHost::new(),
      bus_fx: Mutex::new(HashMap::new()),
      input_fx: Mutex::new(HashMap::new()),
      prepared_fx: Mutex::new(HashMap::new()),
      prepared_mic: Mutex::new((Vec::new(), Vec::new())),
    });
    let e = engine.clone();
    thread::Builder::new().name("cuerider-audio-state".into()).spawn(move || e.report_loop(emit)).expect("audio state thread");
    engine
  }

  /// devices are listed on the control thread, which owns the audio hosts
  fn devices(&self) -> Result<DeviceList, String> {
    let (tx, rx) = mpsc::channel();
    self.ctl.lock().unwrap().send(Ctl::Devices(tx)).map_err(|e| e.to_string())?;
    rx.recv_timeout(Duration::from_secs(15)).map_err(|e| e.to_string())
  }

  fn configure(&self, cfg: EngineConfig) -> Vec<DeviceStatus> {
    let (done_tx, done_rx) = mpsc::channel();
    let enabled = cfg.enabled;
    self.shared.align.store(cfg.align_buses, Ordering::Relaxed);
    if self.ctl.lock().unwrap().send(Ctl::Configure(cfg, done_tx)).is_ok() {
      let _ = done_rx.recv_timeout(Duration::from_secs(10));
    }
    // a bus's effects follow its rate and outputs
    {
      let mut bf = self.bus_fx.lock().unwrap();
      for (bus, parts) in bf.iter_mut() {
        let Ok(i) = self.shared.slot(bus) else { continue };
        let slot = &self.shared.buses[i];
        let (rate, outs, block) = (slot.rate(), slot.outputs.load(Ordering::Relaxed) as usize, slot.block());
        if parts.rate != rate || parts.ch != outs || parts.block != block {
          parts.rate = rate;
          parts.ch = outs;
          parts.block = block;
          let chain = parts.build(Some(&self.fx_host));
          let _ = slot.send(Cmd::FxChain { id: BUS_ID, chain });
        }
      }
    }
    if enabled {
      // device rates may have changed: prepared sources are re-made at the new rates
      let items = self.prepared.lock().unwrap().0.clone();
      self.prepare(items);
    } else {
      let mut p = self.prepared.lock().unwrap();
      p.1.clear();
    }
    self.status.lock().unwrap().clone()
  }

  fn key(&self, bus: &str, path: &str, plan: &PlanSpec) -> Option<PrepKey> {
    let bus = self.shared.slot(bus).ok()?;
    Some(PrepKey { path: path.to_string(), plan: plan.key(), rate: self.shared.buses[bus].rate() })
  }

  fn prepare(&self, items: Vec<PrepItem>) {
    let mut p = self.prepared.lock().unwrap();
    let wanted: Vec<(PrepKey, &PrepItem)> = items.iter().filter_map(|i| Some((self.key(&i.bus, &i.path, &i.plan)?, i))).take(MAX_PREPARED).collect();
    p.1.retain(|k, _| wanted.iter().any(|(w, _)| w == k));
    let mut pf = self.prepared_fx.lock().unwrap();
    pf.retain(|k, (specs, _, _)| wanted.iter().any(|(w, it)| w == k && &it.effects == specs));
    for (k, it) in wanted {
      if !p.1.contains_key(&k) {
        let src = Box::new(Source::open(&it.path, &it.plan, Start::Fresh, k.rate, it.channels as usize));
        p.1.insert(k.clone(), src);
      }
      // plugins take a moment to start in their host: done now, not at GO
      if it.effects.iter().any(|e| e.kind == fx::FxKind::Clap) && !pf.contains_key(&k) {
        if let Some(entry) = self.prepared_chain(it, k.rate) {
          pf.insert(k, entry);
        }
      }
    }
    p.0 = items;
  }

  fn prepared_chain(&self, it: &PrepItem, rate: u32) -> Option<ReadyFx> {
    let block = self.shared.slot(&it.bus).map_or(0, |i| self.shared.buses[i].block());
    let mut parts = Parts::new(vec![(it.fx_owner.clone(), it.effects.clone())], fx_channels(it.channels), rate, block);
    let chain = parts.build(Some(&self.fx_host))?;
    Some((it.effects.clone(), parts, chain))
  }

  /// a cue's effects for a voice: those started ahead when they match, else made now
  fn voice_chain(&self, key: Option<&PrepKey>, effects: &[FxSpec], owner: &str, channels: u32, rate: u32, block: usize) -> (Option<Parts>, Option<Box<Chain>>) {
    if effects.is_empty() {
      // no chain to run, but the owner is kept: effects added while it plays reach it
      return (if owner.is_empty() { None } else { Some(Parts::new(vec![(owner.to_string(), Vec::new())], fx_channels(channels), rate, block)) }, None);
    }
    if let Some(k) = key {
      // same lock order as `prepare`: `prepared`, then `prepared_fx`
      let p = self.prepared.lock().unwrap();
      let mut pf = self.prepared_fx.lock().unwrap();
      if pf.get(k).is_some_and(|(s, p, _)| s == effects && p.ch == fx_channels(channels)) {
        let (_, parts, chain) = pf.remove(k).unwrap();
        // the next start of the same cue (carts) gets its own
        if let Some(it) = p.0.iter().find(|i| self.key(&i.bus, &i.path, &i.plan).as_ref() == Some(k)) {
          if let Some(e) = self.prepared_chain(it, rate) {
            pf.insert(k.clone(), e);
          }
        }
        return (Some(parts), Some(chain));
      }
    }
    let mut parts = Parts::new(vec![(owner.to_string(), effects.to_vec())], fx_channels(channels), rate, block);
    let chain = parts.build(Some(&self.fx_host));
    (Some(parts), chain)
  }

  /// `owner`'s effects changed (a bus's, an input's, a cue's): every chain that has them
  /// follows: values as parameters, a changed list by a new chain
  fn fx_set(&self, owner: &str, specs: Vec<FxSpec>) {
    if let Some(bus) = owner.strip_prefix("bus:") {
      if let Ok(i) = self.shared.slot(bus) {
        let slot = &self.shared.buses[i];
        let mut bf = self.bus_fx.lock().unwrap();
        let parts = bf.entry(bus.to_string()).or_insert_with(|| Parts::new(vec![(owner.to_string(), Vec::new())], slot.outputs.load(Ordering::Relaxed) as usize, slot.rate(), slot.block()));
        match parts.update(owner, &specs) {
          Some(changes) => {
            for (s, p, v) in changes {
              let _ = slot.send(Cmd::FxParam { id: BUS_ID, slot: s as u16, param: p, value: v });
            }
          }
          None => {
            let chain = parts.build(Some(&self.fx_host));
            let _ = slot.send(Cmd::FxChain { id: BUS_ID, chain });
          }
        }
      }
    }
    if let Some(input) = owner.strip_prefix("input:") {
      self.input_fx.lock().unwrap().insert(input.to_string(), specs.clone());
    }
    {
      let mut voices = self.voices.lock().unwrap();
      for (id, v) in voices.iter_mut().filter(|(_, v)| !v.gone) {
        let Some(parts) = v.fx.as_mut().filter(|p| p.has(owner)) else { continue };
        let slot = &self.shared.buses[v.bus];
        match parts.update(owner, &specs) {
          Some(changes) => {
            for (s, p, val) in changes {
              let _ = slot.send(Cmd::FxParam { id: *id, slot: s as u16, param: p, value: val });
            }
          }
          None => {
            let chain = parts.build(Some(&self.fx_host));
            let _ = slot.send(Cmd::FxChain { id: *id, chain });
          }
        }
      }
    }
    self.fx_host.update(owner, &specs);
  }

  /// a Fade cue on the effects of a bus or an input (every Mic cue of it playing now)
  fn fx_fade(&self, owner: &str, fx: &[FxFadeReq], duration: f64, curve: curves::Curve, intensity: f32) {
    let make = |parts: &Parts, rate: u32| -> Vec<mixer::FxFadeRt> {
      fx.iter()
        .filter_map(|f| {
          let i = parts.find(&f.slot)?;
          let param = fx::param_number(parts.kind_of(i)?, &f.key)?;
          Some(mixer::FxFadeRt { slot: i as u16, param, from: f.from.unwrap_or(f32::NAN), to: f.to, frames: (duration.max(0.0) * rate as f64) as u64, curve, intensity })
        })
        .collect()
    };
    if let Some(bus) = owner.strip_prefix("bus:") {
      let Ok(i) = self.shared.slot(bus) else { return };
      let slot = &self.shared.buses[i];
      let fades = self.bus_fx.lock().unwrap().get(bus).map(|p| make(p, slot.rate())).unwrap_or_default();
      if !fades.is_empty() {
        let _ = slot.send(Cmd::FxFade { id: BUS_ID, fades: fades.into_boxed_slice() });
      }
      return;
    }
    let voices = self.voices.lock().unwrap();
    for (id, v) in voices.iter().filter(|(_, v)| !v.gone) {
      let Some(parts) = v.fx.as_ref().filter(|p| p.has(owner)) else { continue };
      let slot = &self.shared.buses[v.bus];
      let fades = make(parts, slot.rate());
      if !fades.is_empty() {
        let _ = slot.send(Cmd::FxFade { id: *id, fades: fades.into_boxed_slice() });
      }
    }
  }

  /// gain reduction per slot of each owner's chain since the last read (its newest voice),
  /// and the chain's latency
  fn fx_meters(&self, owners: &[String]) -> HashMap<String, FxMeter> {
    let mut out = HashMap::new();
    for o in owners {
      if let Some(bus) = o.strip_prefix("bus:") {
        if let Some(p) = self.bus_fx.lock().unwrap().get(bus) {
          if let Some(gr) = p.meters_of(o) {
            out.insert(o.clone(), FxMeter { gr, latency_ms: p.latency_ms(), compensated: false });
          }
        }
        continue;
      }
      let voices = self.voices.lock().unwrap();
      let newest = voices.iter().filter(|(_, v)| !v.gone && v.fx.as_ref().is_some_and(|p| p.has(o))).max_by_key(|(id, _)| **id);
      if let Some((_, v)) = newest {
        let p = v.fx.as_ref().unwrap();
        if let Some(gr) = p.meters_of(o) {
          // a file is read ahead by the latency (heard on time); an input is live
          out.insert(o.clone(), FxMeter { gr, latency_ms: p.latency_ms(), compensated: !v.path.is_empty() });
        }
      }
    }
    out
  }

  /// buses sharing a device wait for the slowest one's effects: each is delayed by the
  /// difference (only when some bus there has effects that delay)
  fn align_buses(&self) {
    let on = self.shared.align.load(Ordering::Relaxed);
    let mut by_stream: HashMap<u32, u32> = HashMap::new();
    for b in self.shared.buses.iter() {
      let st = b.stream.load(Ordering::Relaxed);
      if st != 0 {
        let e = by_stream.entry(st).or_insert(0);
        *e = (*e).max(b.fx_latency.load(Ordering::Relaxed));
      }
    }
    for b in self.shared.buses.iter() {
      let st = b.stream.load(Ordering::Relaxed);
      let want = if on && st != 0 { by_stream.get(&st).copied().unwrap_or(0).saturating_sub(b.fx_latency.load(Ordering::Relaxed)) } else { 0 };
      let want = want.min(mixer::ALIGN_MAX as u32 - 1);
      if want == b.align_sent.load(Ordering::Relaxed) {
        continue;
      }
      // the delay memory is made here, once (never on the audio thread)
      let line = if want > 0 && !b.has_line.load(Ordering::Relaxed) { Some(vec![0f32; mixer::ALIGN_MAX * matrix::MAXC].into_boxed_slice()) } else { None };
      let had_line = line.is_some();
      if b.send(Cmd::Align { frames: want, line }).is_ok() {
        b.align_sent.store(want, Ordering::Relaxed);
        if had_line {
          b.has_line.store(true, Ordering::Relaxed);
        }
      }
    }
  }

  /// a prepared source for this start, re-prepared at once for the next start (carts)
  fn take_prepared(&self, key: &PrepKey, spec: &PlanSpec) -> Option<Box<Source>> {
    let mut p = self.prepared.lock().unwrap();
    let src = p.1.remove(key)?;
    // a source whose decoder already failed is not reused
    if src.shared.error.lock().unwrap().is_some() {
      return None;
    }
    let again = p.0.iter().any(|i| self.key(&i.bus, &i.path, &i.plan).as_ref() == Some(key));
    if again {
      let ch = src.shared.channels();
      p.1.insert(key.clone(), Box::new(Source::open(&key.path, spec, Start::Fresh, key.rate, ch)));
    }
    Some(src)
  }

  fn play(&self, r: PlayReq) -> Result<(), String> {
    let bus = self.shared.slot(&r.bus)?;
    let slot = &self.shared.buses[bus];
    let rate = slot.rate();
    let key = self.key(&r.bus, &r.path, &r.plan);
    let prepared = if r.offset <= 0.0 { key.as_ref().and_then(|k| self.take_prepared(k, &r.plan)) } else { None };
    let (fx, chain) = self.voice_chain(if r.offset <= 0.0 { key.as_ref() } else { None }, &r.effects, &r.fx_owner, r.channels, rate, slot.block());
    let start = if r.offset > 0.0 { Start::At(r.plan.start_at + r.offset) } else { Start::Fresh };
    let source = prepared.unwrap_or_else(|| Box::new(Source::open(&r.path, &r.plan, start, rate, r.channels as usize)));
    let current = source.shared.clone();
    let speed = if r.speed > 0.0 { r.speed } else { 1.0 };
    let init = VoiceInit {
      id: r.id,
      volume_db: r.volume_db,
      trim_db: r.trim_db,
      pan: r.pan,
      fade_in: r.fade_in,
      fade_out: r.fade_out,
      speed,
      matrix: r.matrix.as_ref().map(|m| m.to_mat()),
      no_duck: false,
      fx: chain,
      envelope: {
        let mut e = r.envelope.clone();
        e.retain(|p| p.t.is_finite() && p.db.is_finite());
        e.sort_by(|a, b| a.t.total_cmp(&b.t));
        e.into_boxed_slice()
      },
    };
    let (voice, shared) = Voice::new(init, source, rate);
    self.max_id.fetch_max(r.id, Ordering::Relaxed);
    let entry = VoiceEntry { bus, shared, path: r.path, spec: r.plan, speed, current, pending: None, seen_swaps: 0, gone: false, tag: r.tag, fx };
    self.voices.lock().unwrap().insert(r.id, entry);
    slot.send(Cmd::Add(voice))
  }

  /// the chain of a Mic cue (its input's effects, then its own) on `bus`
  fn mic_chain(&self, m: &MicPrep, channels: usize) -> Option<ReadyFx> {
    let i = self.shared.slot(&m.bus).ok()?;
    let slot = &self.shared.buses[i];
    let input_fx = self.input_fx.lock().unwrap().get(&m.input).cloned().unwrap_or_default();
    let all: Vec<FxSpec> = input_fx.iter().chain(m.effects.iter()).cloned().collect();
    let mut parts = Parts::new(vec![(format!("input:{}", m.input), input_fx), (m.fx_owner.clone(), m.effects.clone())], channels.max(1), slot.rate(), slot.block());
    let chain = parts.build(Some(&self.fx_host))?;
    Some((all, parts, chain))
  }

  /// Mic cues with plugins in standby / on carts: their plugins start now, not at GO
  fn prepare_mics(&self, items: Vec<MicPrep>) {
    let mut p = self.prepared_mic.lock().unwrap();
    p.1.retain(|(m, _, _, _)| items.contains(m));
    for m in &items {
      if p.1.iter().any(|(x, _, _, _)| x == m) {
        continue;
      }
      let Some((_, pick)) = self.inputs.lock().unwrap().get(&m.input) else { continue };
      if let Some((all, parts, chain)) = self.mic_chain(m, pick.len()) {
        p.1.push((m.clone(), all, parts, chain));
      }
    }
    p.0 = items;
  }

  /// a Mic cue: an audio input on a bus, until stopped
  fn play_input(&self, r: InputReq) -> Result<(), String> {
    let (tap, pick) = self.inputs.lock().unwrap().get(&r.input).ok_or_else(|| "input not available".to_string())?;
    let bus = self.shared.slot(&r.bus)?;
    let slot = &self.shared.buses[bus];
    let rate = slot.rate();
    let source = Box::new(Source::live(tap, &pick, rate));
    let current = source.shared.clone();
    // the input's effects, then the cue's (started ahead when it was prepared)
    let input_fx = self.input_fx.lock().unwrap().get(&r.input).cloned().unwrap_or_default();
    let want = MicPrep { bus: r.bus.clone(), input: r.input.clone(), fx_owner: r.fx_owner.clone(), effects: r.effects.clone() };
    let all: Vec<FxSpec> = input_fx.iter().chain(r.effects.iter()).cloned().collect();
    let ready = {
      let mut p = self.prepared_mic.lock().unwrap();
      let at = p.1.iter().position(|(m, specs, parts, _)| *m == want && *specs == all && parts.ch == pick.len().max(1) && parts.rate == rate);
      let ready = at.map(|i| p.1.swap_remove(i));
      // the next start of the same cue (carts) gets its own (built under the lock, as in
      // prepare_mics)
      if ready.is_some() && p.0.contains(&want) {
        if let Some((a, b, c)) = self.mic_chain(&want, pick.len()) {
          p.1.push((want.clone(), a, b, c));
        }
      }
      ready
    };
    let (fx, chain) = if let Some((_, _, parts, chain)) = ready {
      (Some(parts), Some(chain))
    } else if input_fx.is_empty() && r.effects.is_empty() {
      (None, None)
    } else {
      let mut parts = Parts::new(vec![(format!("input:{}", r.input), input_fx), (r.fx_owner.clone(), r.effects.clone())], pick.len().max(1), rate, slot.block());
      let chain = parts.build(Some(&self.fx_host));
      (Some(parts), chain)
    };
    let init = VoiceInit {
      id: r.id,
      volume_db: r.volume_db,
      trim_db: 0.0,
      pan: r.pan,
      fade_in: r.fade_in,
      fade_out: 0.0,
      speed: 1.0,
      matrix: r.matrix.as_ref().map(|m| m.to_mat()),
      no_duck: false,
      fx: chain,
      envelope: Box::new([]),
    };
    let (voice, shared) = Voice::new(init, source, rate);
    self.max_id.fetch_max(r.id, Ordering::Relaxed);
    let entry = VoiceEntry { bus, shared, path: String::new(), spec: PlanSpec::plain(0.0, 0.0), speed: 1.0, current, pending: None, seen_swaps: 0, gone: false, tag: r.tag, fx };
    self.voices.lock().unwrap().insert(r.id, entry);
    slot.send(Cmd::Add(voice))
  }

  /// the audio inputs: open, sound arriving, errors
  fn inputs_status(&self) -> Vec<inputs::InputStatus> {
    self.inputs.lock().unwrap().status()
  }

  fn play_ltc(&self, r: LtcReq) -> Result<(), String> {
    let bus = self.shared.slot(&r.bus)?;
    let slot = &self.shared.buses[bus];
    let rate = slot.rate();
    let source = Box::new(Source::ltc(r.fps, r.start_frame, rate));
    let current = source.shared.clone();
    // one row, every column off but the first: output 1 of the bus's patch
    let first_only = matrix::MatrixSpec { rows: 1, cols: 1, gains: vec![1.0] };
    let init = VoiceInit {
      id: r.id,
      volume_db: r.level_db,
      trim_db: 0.0,
      pan: 0.0,
      fade_in: 0.0,
      fade_out: 0.0,
      speed: 1.0,
      matrix: Some(first_only.to_mat()),
      no_duck: true,
      fx: None,
      envelope: Box::new([]),
    };
    let (voice, shared) = Voice::new(init, source, rate);
    self.max_id.fetch_max(r.id, Ordering::Relaxed);
    let entry = VoiceEntry { bus, shared, path: String::new(), spec: PlanSpec::plain(0.0, 0.0), speed: 1.0, current, pending: None, seen_swaps: 0, gone: false, tag: r.tag, fx: None };
    self.voices.lock().unwrap().insert(r.id, entry);
    slot.send(Cmd::Add(voice))
  }

  /// stops every voice (a new page: the voices of the old one have no owner any more)
  /// stops every voice but those in `keep` (a reloaded page took those over)
  fn reset(&self, keep: &[u32]) -> usize {
    let mut voices = self.voices.lock().unwrap();
    let mut n = 0;
    for (id, v) in voices.iter() {
      if keep.contains(id) {
        continue;
      }
      if !v.gone {
        n += 1;
      }
      let _ = self.shared.buses[v.bus].send(Cmd::Stop { id: *id, fade: 0.0 });
    }
    voices.retain(|id, _| keep.contains(id));
    n
  }

  /// the voices playing now, with what the UI tagged them with
  fn live_voices(&self) -> LiveVoices {
    let names = self.shared.names.lock().unwrap().clone();
    let voices = self
      .voices
      .lock()
      .unwrap()
      .iter()
      .filter(|(_, e)| !e.gone && e.shared.state.load(Ordering::Acquire) != ST_ENDED)
      .map(|(id, e)| {
        let total = e.pending.as_ref().map_or(&e.current, |p| &p.source).total();
        LiveVoice {
          id: *id,
          tag: e.tag.clone(),
          bus: names.get(e.bus).cloned().flatten().unwrap_or_default(),
          path: e.path.clone(),
          state: if e.shared.state.load(Ordering::Acquire) == ST_PAUSED { "paused" } else { "playing" },
          elapsed: e.shared.elapsed(),
          duration: e.shared.left().map_or_else(|| total.map_or(0.0, |t| t / e.speed), |l| e.shared.elapsed() + l),
        }
      })
      .collect();
    LiveVoices { voices, max_id: self.max_id.load(Ordering::Relaxed) }
  }

  fn volume(&self, bus: &str, db: f32) -> Result<(), String> {
    let slot = self.shared.slot(bus)?;
    self.shared.buses[slot].send(Cmd::Volume(db))
  }

  /// load figures: each open stream, voices, gaps, decoders (Performance panel)
  pub fn perf(&self) -> AudioPerf {
    let devices = self
      .status
      .lock()
      .unwrap()
      .iter()
      .filter(|d| d.ok && d.serial > 0)
      .filter_map(|d| {
        let s = perf::get(d.serial)?;
        Some(DevicePerf {
          device: d.device.clone(),
          name: d.name.clone(),
          host: d.host.clone(),
          rate: d.rate,
          buffer_frames: d.buffer_frames,
          buses: d.buses.clone(),
          calls: s.calls.load(Ordering::Relaxed),
          busy_ns: s.busy_ns.load(Ordering::Relaxed),
          budget_ns: s.budget_ns.load(Ordering::Relaxed),
          peak: s.peak_permille.swap(0, Ordering::Relaxed) as f64 / 1000.0,
          late: s.late.load(Ordering::Relaxed),
        })
      })
      .collect();
    let voices = self.voices.lock().unwrap().values().filter(|v| !v.gone).count();
    AudioPerf {
      devices,
      voices,
      prepared: self.prepared.lock().unwrap().1.len(),
      underruns: perf::UNDERRUNS.load(Ordering::Relaxed),
      decoders: perf::DECODERS.load(Ordering::Relaxed),
    }
  }

  /// position and state of a playing voice: the clock a video picture follows
  pub fn clock(&self, id: u32) -> Option<Arc<VoiceShared>> {
    self.voices.lock().unwrap().get(&id).map(|v| v.shared.clone())
  }

  fn control(&self, id: u32, op: Op) -> Result<(), String> {
    let mut voices = self.voices.lock().unwrap();
    let Some(v) = voices.get_mut(&id) else { return Ok(()) };
    // a splice taken by the mixer since the last report: the source heard is the new one
    v.follow();
    let slot = &self.shared.buses[v.bus];
    let cmd = match op {
      Op::Stop { fade } => Cmd::Stop { id, fade },
      Op::Pause => Cmd::Pause(id),
      Op::Resume => Cmd::Resume(id),
      Op::Fade { spec, matrix, fx } => {
        // a new speed: seeks and lengths work with it from now on
        if let Some(r) = spec.rate.filter(|r| *r > 0.0) {
          v.speed = r.clamp(0.03, 33.0);
        }
        // the effect parameters travel apart, as numbers the chain knows
        let rate = slot.rate();
        let fades: Vec<mixer::FxFadeRt> = v
          .fx
          .as_ref()
          .map(|parts| {
            fx.iter()
              .filter_map(|f| {
                let i = parts.find(&f.slot)?;
                let param = fx::param_number(parts.kind_of(i)?, &f.key)?;
                Some(mixer::FxFadeRt {
                  slot: i as u16,
                  param,
                  from: f.from.unwrap_or(f32::NAN),
                  to: f.to,
                  frames: (spec.duration.max(0.0) * rate as f64) as u64,
                  curve: spec.curve,
                  intensity: spec.intensity,
                })
              })
              .collect()
          })
          .unwrap_or_default();
        if !fades.is_empty() {
          let _ = slot.send(Cmd::FxFade { id, fades: fades.into_boxed_slice() });
        }
        Cmd::Fade { id, spec, matrix: matrix.map(|m| m.to_mat()) }
      }
      Op::Duck { gain, seconds } => Cmd::Duck { id, gain, seconds },
      Op::Seek { time } => {
        let mut file_time = v.spec.start_at + time.max(0.0) * v.speed;
        let end = v.spec.end(v.current.duration());
        if end > 0.0 {
          file_time = file_time.min(end - 0.05).max(v.spec.start_at);
        }
        let source = v.reopen(Start::At(file_time), slot.rate());
        let elapsed = (file_time - v.spec.start_at) / v.speed;
        Cmd::Replace { id, source, elapsed, file_base: elapsed * v.speed }
      }
      Op::Replan { spec } => {
        // the plan it plays already: the source is not opened again (a gap in the sound)
        if spec == v.spec {
          return Ok(());
        }
        let rate = slot.rate();
        // the pass heard and where in it (the plan as it stands there, with a devamp taken, one
        // still waiting for its frame too: the new plan keeps it)
        let read = v.current.read.load(Ordering::Relaxed);
        let mark = v.current.current_mark();
        v.spec = spec;
        // nothing heard yet: the voice plays its first pass under the old plan, then ends as planned
        let Some(mark) = mark else { return Ok(()) };
        let (index, heard) = (mark.index, mark.begin_time + read.saturating_sub(mark.from) as f64 / rate.max(1) as f64);
        let mut old = mark.plan_after.clone();
        let devamp = v.pending.as_ref().and_then(|p| p.whole);
        if let Some(whole) = devamp {
          old.devamp(whole);
        }
        let d = v.current.duration();
        let fresh = v.spec.build(if d > 0.0 { d } else { f64::MAX / 4.0 });
        let mut plan = fresh.clone();
        let time = plan.resume_point(&old, index, heard);
        // the new source starts this far into its pass (its lead)
        let lead = plan.restart_at(time).map_or(0.0, |p| (time - p.start).max(0.0));
        plan.carry_devamp(&old);
        // the position stays: the source heard plays on, one under the new plan takes over
        // later without a gap (not over a devamp waiting: then it is opened again)
        if let Some(s) = seamless(&fresh, &plan, &old, &mark, heard, time, read, rate).filter(|_| devamp.is_none()) {
          let source = Box::new(Source::open(&v.path, &v.spec, s.start.clone(), rate, v.current.channels()));
          v.pending = Some(Pending { source: source.shared.clone(), whole: None, start: s.start, at: s.at, base: Some(s.base) });
          return slot.send(Cmd::Splice { id, source, at: s.at, devamp: false, base: Some(s.base) });
        }
        let source = v.reopen(Start::Resume(plan, time), rate);
        // the play time goes on from where it is (it does not jump back with the file position)
        Cmd::Replace { id, source, elapsed: v.shared.elapsed(), file_base: lead }
      }
      Op::Devamp { whole } => {
        // the pass being heard ends as planned; what follows is planned again without the loop
        // (a source already waiting to take over: from its plan, at its frame)
        let (start, at, base, whole) = match v.pending.take() {
          Some(p) => (p.start, p.at, p.base, whole || p.whole == Some(true)),
          None => {
            let Some(mark) = v.current.current_mark() else { return Ok(()) };
            (Start::Continue(mark.plan_after), mark.to.unwrap_or(u64::MAX), None, whole)
          }
        };
        let src = Box::new(Source::open(&v.path, &v.spec, devamped(start.clone(), whole), slot.rate(), v.current.channels()));
        v.pending = Some(Pending { source: src.shared.clone(), whole: Some(whole), start, at, base });
        Cmd::Splice { id, source: src, at, devamp: true, base }
      }
    };
    slot.send(cmd)
  }

  fn report_loop(&self, emit: Box<dyn Fn(StatePayload) + Send>) {
    let mut quiet_ticks = 0u32;
    loop {
      thread::sleep(Duration::from_millis(33));
      for b in self.shared.buses.iter() {
        let mut t = b.trash.lock().unwrap();
        while let Ok(x) = t.pop() {
          drop(x);
        }
      }
      self.align_buses();
      let mut voices = Vec::new();
      {
        let mut map = self.voices.lock().unwrap();
        for (id, e) in map.iter_mut() {
          let st = e.shared.state.load(Ordering::Acquire);
          let splices = e.shared.splices.load(Ordering::Relaxed);
          e.follow();
          // the length shown already counts a devamp that is waiting for its frame
          let plan_src = e.pending.as_ref().map_or(&e.current, |p| &p.source);
          let total = plan_src.total();
          let opened = plan_src.duration() > 0.0 || plan_src.eof.load(Ordering::Relaxed);
          let error = e.current.error.lock().unwrap().clone().or_else(|| e.pending.as_ref().and_then(|p| p.source.error.lock().unwrap().clone()));
          voices.push(VoiceState {
            id: *id,
            state: match st {
              ST_PLAYING => "playing",
              ST_PAUSED => "paused",
              ST_ENDED => "ended",
              _ => "waiting",
            },
            elapsed: e.shared.elapsed(),
            level_db: e.shared.level_db(),
            duration: e.shared.left().map_or_else(|| total.map_or(0.0, |t| t / e.speed), |l| e.shared.elapsed() + l),
            infinite: opened && total.is_none(),
            splices,
            seeks: e.shared.seeks.load(Ordering::Acquire),
            start_latency_ms: e.shared.start_latency_us.load(Ordering::Relaxed) as f64 / 1000.0,
            error,
          });
          if st == ST_ENDED {
            e.gone = true;
          }
        }
        map.retain(|_, e| !e.gone);
      }
      let mut peaks = HashMap::new();
      let mut loud = false;
      let names = self.shared.names.lock().unwrap().clone();
      for (i, b) in self.shared.buses.iter().enumerate() {
        let outs = (b.outputs.load(Ordering::Relaxed) as usize).clamp(1, matrix::MAXC);
        let p: Vec<f32> = b.peaks[..outs].iter().map(|x| f32::from_bits(x.swap(0, Ordering::Relaxed))).collect();
        loud |= p.iter().any(|v| *v > 0.0);
        if let Some(name) = &names[i] {
          peaks.insert(name.clone(), p);
        }
      }
      let inputs = self.inputs.lock().unwrap().peaks();
      loud |= inputs.values().any(|p| *p > 0.0);
      if voices.is_empty() && !loud {
        // idle: an occasional frame so the meters fall back to zero
        quiet_ticks += 1;
        if quiet_ticks > 3 {
          continue;
        }
      } else {
        quiet_ticks = 0;
      }
      emit(StatePayload { voices, peaks, inputs });
    }
  }
}

// ------------------------------------------------------------------ commands

type EngineState<'a> = tauri::State<'a, Arc<AudioEngine>>;

#[tauri::command]
pub async fn audio_devices(engine: EngineState<'_>) -> Result<DeviceList, String> {
  let e = engine.inner().clone();
  tauri::async_runtime::spawn_blocking(move || e.devices()).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn audio_configure(config: EngineConfig, engine: EngineState<'_>) -> Result<Vec<DeviceStatus>, String> {
  let e = engine.inner().clone();
  tauri::async_runtime::spawn_blocking(move || e.configure(config)).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub fn audio_status(engine: EngineState<'_>) -> Vec<DeviceStatus> {
  engine.status.lock().unwrap().clone()
}

#[tauri::command]
pub fn audio_prepare(items: Vec<PrepItem>, engine: EngineState<'_>) {
  engine.prepare(items);
}

#[tauri::command]
pub fn audio_play(req: PlayReq, engine: EngineState<'_>) -> Result<(), String> {
  engine.play(req)
}

#[tauri::command]
pub fn audio_control(id: u32, op: Op, engine: EngineState<'_>) -> Result<(), String> {
  engine.control(id, op)
}

/// Timecode cue: LTC on a bus (stopped / paused like any voice, with audio_control)
#[tauri::command]
pub fn audio_play_ltc(req: LtcReq, engine: EngineState<'_>) -> Result<(), String> {
  engine.play_ltc(req)
}

/// the UI (re)loaded: stops what an earlier page left playing, but the voices it took
/// over (`keep`); returns how many voices were stopped
#[tauri::command]
pub fn audio_reset(keep: Option<Vec<u32>>, engine: EngineState<'_>) -> usize {
  let n = engine.reset(&keep.unwrap_or_default());
  if n > 0 {
    log::info!("audio: {n} voices of an earlier page stopped");
  }
  n
}

/// the voices playing now (a reloaded page takes them over)
#[tauri::command]
pub fn audio_voices(engine: EngineState<'_>) -> LiveVoices {
  engine.live_voices()
}

/// a Mic cue: an audio input on a bus (stopped / paused / faded with audio_control)
#[tauri::command]
pub fn audio_play_input(req: InputReq, engine: EngineState<'_>) -> Result<(), String> {
  engine.play_input(req)
}

/// the audio inputs: open, sound arriving, errors, DAW track names
#[tauri::command]
pub fn audio_inputs_status(engine: EngineState<'_>) -> Vec<inputs::InputStatus> {
  engine.inputs_status()
}

/// LTC in: the reader running now (one at a time), stopped by setting its flag
static LTC_IN: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

/// LTC in: reads channel `channel` (of those the input takes) of an audio input for
/// timecode and sends each frame to the UI as `ltc-in`; an empty `input` stops it
#[tauri::command]
pub fn ltc_listen(input: String, channel: u32, app: AppHandle, engine: EngineState<'_>) {
  if let Some(old) = LTC_IN.lock().unwrap().take() {
    old.store(true, Ordering::Release);
  }
  if input.is_empty() {
    return;
  }
  let stop = Arc::new(AtomicBool::new(false));
  *LTC_IN.lock().unwrap() = Some(stop.clone());
  let inputs = engine.inputs.clone();
  let _ = thread::Builder::new().name("cuerider-ltc-in".into()).spawn(move || {
    let mut decoder: Option<(u32, ltc::LtcDecoder)> = None;
    let mut pos = 0u64;
    let mut buf = Vec::new();
    let mut frames = Vec::new();
    while !stop.load(Ordering::Acquire) {
      thread::sleep(Duration::from_millis(10));
      let Some((tap, ch)) = inputs.lock().unwrap().channel(&input, channel as usize) else {
        decoder = None;
        continue;
      };
      let Some(ch) = ch else { continue };
      if !tap.live() {
        continue;
      }
      let rate = tap.header().rate;
      if decoder.as_ref().is_none_or(|(r, _)| *r != rate) {
        // a new device (or rate): from what arrives from now on
        decoder = Some((rate, ltc::LtcDecoder::new(rate)));
        pos = tap.written();
        continue;
      }
      buf.clear();
      pos = tap.read_channel(pos, ch, &mut buf);
      frames.clear();
      decoder.as_mut().unwrap().1.push(&buf, &mut frames);
      for f in &frames {
        let _ = app.emit("ltc-in", f);
      }
    }
  });
}

/// Mic cues whose plugins are started ahead (standby, carts)
#[tauri::command]
pub fn audio_prepare_inputs(items: Vec<MicPrep>, engine: EngineState<'_>) {
  engine.prepare_mics(items);
}

/// a bus's, an input's or a cue's effects ("bus:<id>", "input:<id>", "cue:<id>")
#[tauri::command]
pub fn audio_fx_set(owner: String, effects: Vec<FxSpec>, engine: EngineState<'_>) {
  engine.fx_set(&owner, effects);
}

/// a Fade cue on a bus's or an input's effects
#[tauri::command]
pub fn audio_fx_fade(owner: String, fx: Vec<FxFadeReq>, duration: f64, curve: curves::Curve, intensity: f32, engine: EngineState<'_>) {
  engine.fx_fade(&owner, &fx, duration, curve, intensity);
}

/// gain reduction per effect of each owner's chain (meters)
#[tauri::command]
pub fn audio_fx_meters(owners: Vec<String>, engine: EngineState<'_>) -> HashMap<String, FxMeter> {
  engine.fx_meters(&owners)
}

/// the CLAP plugins installed (each file looked at in a host process of its own)
#[tauri::command]
pub async fn fx_scan(extra: Vec<String>, force: bool) -> Result<serde_json::Value, String> {
  tauri::async_runtime::spawn_blocking(move || FxHost::scan(&extra, force)).await.map_err(|e| e.to_string())?
}

/// opens a plugin's window (`run`: the owner's run of plugins that slot is in, for a cue
/// with nothing playing)
#[tauri::command]
pub fn fx_gui(owner: String, slot: String, run: Vec<FxSpec>, engine: EngineState<'_>) -> Result<(), String> {
  engine.fx_host.gui(&owner, &slot, &run)
}

/// the plugin's own presets (CLAP preset discovery)
#[tauri::command]
pub async fn fx_plugin_presets(path: String, plugin_id: String) -> Result<serde_json::Value, String> {
  tauri::async_runtime::spawn_blocking(move || FxHost::plugin_presets(&path, &plugin_id)).await.map_err(|e| e.to_string())?
}

/// loads one of the plugin's own presets into `owner`'s slot `slot`
#[tauri::command]
pub fn fx_load_preset(owner: String, slot: String, run: Vec<FxSpec>, preset: serde_json::Value, engine: EngineState<'_>) -> Result<(), String> {
  engine.fx_host.load_preset(&owner, &slot, &run, &preset)
}

/// the plugins an editor opened for `owner` are not needed any more
#[tauri::command]
pub fn fx_release(owner: String, engine: EngineState<'_>) {
  engine.fx_host.release(&owner);
}

/// the parameters of `owner`'s running plugins, by slot id
#[tauri::command]
pub fn fx_info(owner: String, engine: EngineState<'_>) -> HashMap<String, serde_json::Value> {
  engine.fx_host.info(&owner).into_iter().collect()
}

/// this build has the plugin host
#[tauri::command]
pub fn fx_host_included() -> bool {
  fx::ext::host_included()
}

/// a bus volume as the fader moves (straight to the mixer, with a short ramp)
#[tauri::command]
pub fn audio_volume(bus: String, db: f32, engine: EngineState<'_>) -> Result<(), String> {
  engine.volume(&bus, db)
}

/// tests that load the machine (plugins, real-time timing) run one at a time
#[cfg(test)]
pub(crate) static HEAVY_TESTS: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
  use super::*;

  /// which replans go on without opening the source again, and how
  #[test]
  fn a_replan_that_keeps_the_position_is_seamless() {
    use plan::Slice;
    const RATE: u32 = 1000;
    let spec = |end: f64, slices: Vec<Slice>| PlanSpec { start_at: 0.0, end_at: end, slices, first_slice_play_count: 1, play_count: 1 };
    let sl = |time: f64, play_count: i32| Slice { time, play_count };
    // playing the first pass (0..10) of a cue cut at 10 and 20, heard at 5 s
    let old_spec = spec(30.0, vec![sl(10.0, 1), sl(20.0, 1)]);
    let mut old = old_spec.build(30.0);
    old.next();
    let mark = source::PassMark { from: 0, to: Some(10 * RATE as u64), index: 0, begin_time: 0.0, plan_after: old.clone() };
    let decide = |new: &PlanSpec, read_s: f64| {
      let fresh = new.build(30.0);
      let mut plan = fresh.clone();
      let time = plan.resume_point(&old, 0, read_s);
      plan.restart_at(time);
      plan.carry_devamp(&old);
      seamless(&fresh, &plan, &old, &mark, read_s, time, (read_s * RATE as f64) as u64, RATE)
    };
    // a later slice moved: the pass plays to its end, the new plan from there
    let s = decide(&spec(30.0, vec![sl(10.0, 1), sl(25.0, 1)]), 5.0).expect("seamless");
    assert!(matches!(s.start, Start::Continue(_)) && s.at == 10_000 && s.base == 10.0);
    // the first slice moved later: the rest of the segment from 10, then the new plan
    let s = decide(&spec(30.0, vec![sl(12.0, 1), sl(20.0, 1)]), 5.0).expect("seamless");
    assert!(matches!(s.start, Start::Resume(_, t) if t == 10.0) && s.at == 10_000 && s.base == 10.0);
    // moved earlier, still ahead: the pass is cut there
    let s = decide(&spec(30.0, vec![sl(8.0, 1), sl(20.0, 1)]), 5.0).expect("seamless");
    assert!(matches!(s.start, Start::Continue(_)) && s.at == 8_000 && s.base == 8.0);
    // too close to the switch: opened again
    assert!(decide(&spec(30.0, vec![sl(8.0, 1), sl(20.0, 1)]), 7.9).is_none());
    // moved before the position: it jumps, opened again
    assert!(decide(&spec(30.0, vec![sl(4.0, 1), sl(20.0, 1)]), 5.0).is_none());
    // a pass to the end of the file: its last frame not known yet
    let open_end = source::PassMark { to: None, ..mark.clone() };
    let fresh = spec(30.0, vec![sl(10.0, 1), sl(25.0, 1)]).build(30.0);
    let mut plan = fresh.clone();
    plan.restart_at(5.0);
    assert!(seamless(&fresh, &plan, &old, &open_end, 5.0, 5.0, 5_000, RATE).is_none());
  }

  /// virtual devices for tests: what each one receives (the factory is set once per process)
  fn test_sink(id: &str) -> Arc<Mutex<Vec<f32>>> {
    type Sinks = Mutex<HashMap<String, Arc<Mutex<Vec<f32>>>>>;
    static SINKS: std::sync::OnceLock<Sinks> = std::sync::OnceLock::new();
    let sinks = SINKS.get_or_init(|| {
      set_virtual_devices(Box::new(|id: &str| -> Option<VirtualSink> {
        let got = SINKS.get()?.lock().unwrap().get(id).cloned()?;
        Some(Box::new(move |s: &[f32]| got.lock().unwrap().extend_from_slice(s)))
      }));
      Mutex::new(HashMap::new())
    });
    sinks.lock().unwrap().entry(id.to_string()).or_default().clone()
  }

  /// the JSON the UI sends (src/engine/nativeAudio.ts, transport store)
  #[test]
  fn reads_the_ui_messages() {
    let r: PlayReq = serde_json::from_str(
      r#"{"id":3,"bus":"cart","path":"C:\\a.wav","plan":{"startAt":1.5,"endAt":0,"slices":[{"time":4,"playCount":-1}],"firstSlicePlayCount":1,"playCount":2},"offset":0,"volumeDb":-3,"trimDb":0,"pan":0,"fadeIn":0.5,"fadeOut":2,"speed":1.5}"#,
    )
    .unwrap();
    assert_eq!((r.id, r.bus.as_str(), r.fade_out, r.speed), (3, "cart", 2.0, 1.5));
    assert_eq!((r.plan.start_at, r.plan.slices[0].play_count, r.plan.play_count), (1.5, -1, 2));
    for (json, ok) in [
      (r#"{"op":"stop","fade":1.5}"#, matches!(serde_json::from_str::<Op>(r#"{"op":"stop","fade":1.5}"#), Ok(Op::Stop { .. }))),
      (r#"{"op":"pause"}"#, matches!(serde_json::from_str::<Op>(r#"{"op":"pause"}"#), Ok(Op::Pause))),
      (r#"{"op":"seek","time":3}"#, matches!(serde_json::from_str::<Op>(r#"{"op":"seek","time":3}"#), Ok(Op::Seek { .. }))),
      (r#"{"op":"duck","gain":0.25,"seconds":0.5}"#, matches!(serde_json::from_str::<Op>(r#"{"op":"duck","gain":0.25,"seconds":0.5}"#), Ok(Op::Duck { .. }))),
      (r#"{"op":"devamp","whole":true}"#, matches!(serde_json::from_str::<Op>(r#"{"op":"devamp","whole":true}"#), Ok(Op::Devamp { whole: true }))),
    ] {
      assert!(ok, "{json}");
    }
    assert!(r.matrix.is_none() && r.channels == 0);
    let r: PlayReq = serde_json::from_str(
      r#"{"id":4,"bus":"queue","path":"b.wav","plan":{"startAt":0,"endAt":0,"slices":[],"firstSlicePlayCount":1,"playCount":1},"volumeDb":0,"trimDb":0,"pan":0,"fadeIn":0,"fadeOut":0,"channels":6,"matrix":{"rows":6,"cols":2,"gains":[1,0,0,1,0,0,0,0,0,0,0,0]}}"#,
    )
    .unwrap();
    assert_eq!((r.channels, r.matrix.as_ref().map(|m| m.rows)), (6, Some(6)));
    let f: Op = serde_json::from_str(
      r#"{"op":"fade","spec":{"duration":2,"curve":"scurve","intensity":0.5,"relative":true,"level":-10,"pan":null,"stopWhenDone":false}}"#,
    )
    .unwrap();
    assert!(matches!(f, Op::Fade { spec, matrix: None, .. } if spec.level == Some(-10.0) && spec.pan.is_none() && spec.relative));
    let f: Op = serde_json::from_str(
      r#"{"op":"fade","spec":{"duration":1,"curve":"linear","intensity":0.5,"relative":false,"level":null,"pan":null,"stopWhenDone":false},"matrix":{"rows":1,"cols":2,"gains":[0,1]}}"#,
    )
    .unwrap();
    assert!(matches!(f, Op::Fade { matrix: Some(m), .. } if m.cols == 2));
    let c: EngineConfig = serde_json::from_str(
      r#"{"enabled":true,"buffers":{"asio:Studio USB ASIO Driver":128},"buses":[{"bus":"queue","device":"","outputs":4,"routes":[{"out":0,"ch":2,"db":0},{"out":3,"ch":7,"db":-3}],"volumeDb":0}]}"#,
    )
    .unwrap();
    assert_eq!((c.buffers["asio:Studio USB ASIO Driver"], c.buses[0].outputs, c.buses[0].routes[1].ch), (128, 4, 7));
    let p: Vec<PrepItem> =
      serde_json::from_str(r#"[{"bus":"queue","path":"x.mp3","plan":{"startAt":0,"endAt":12.5,"slices":[],"firstSlicePlayCount":1,"playCount":1}}]"#).unwrap();
    assert_eq!(p[0].plan.end_at, 12.5);
  }

  /// plays short files on the default output device through the whole engine
  /// (silent: the voices are at -60 dB). Needs a sound card: `cargo test -- --ignored`
  /// a bus on a virtual device (OBS source, web output) is mixed by its own clock into the sink
  #[test]
  fn plays_into_a_virtual_device() {
    let _heavy = crate::audio::HEAVY_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let path = source::tests::write_wav(48000, 0.5);
    let got = test_sink("test:sink");
    let engine = AudioEngine::start_with(Box::new(|_| {}));
    let device = format!("{VIRTUAL_PREFIX}test:sink");
    let status = engine.configure(EngineConfig {
      enabled: true,
      buffers: HashMap::new(),
      rates: HashMap::new(),
      buses: vec![BusConfig::stereo("queue", &device, 0)],
      inputs: vec![],
      align_buses: true,
    });
    let d = status.iter().find(|d| d.device == device).expect("virtual device listed");
    assert!(d.ok && d.rate == 48000 && d.channels == 2, "{:?}", d.error);
    engine
      .play(PlayReq {
        id: 1,
        bus: "queue".into(),
        path,
        plan: PlanSpec::plain(0.0, 0.0),
        offset: 0.0,
        volume_db: 0.0,
        trim_db: 0.0,
        pan: 0.0,
        fade_in: 0.0,
        fade_out: 0.0,
        speed: 1.0,
        matrix: None,
        channels: 0,
        tag: "i1".into(),
        effects: vec![],
        fx_owner: String::new(),
        envelope: vec![],
      })
      .unwrap();
    thread::sleep(Duration::from_millis(800));
    // a reloaded page sees the voice by its tag, and keeps it
    let live = engine.live_voices();
    assert!(live.max_id >= 1);
    if let Some(v) = live.voices.iter().find(|v| v.id == 1) {
      assert_eq!((v.tag.as_str(), v.bus.as_str()), ("i1", "queue"));
    }
    assert_eq!(engine.reset(&[1]), 0);
    let s = got.lock().unwrap();
    // ~0.8 s at 48 kHz stereo, the 0.5 s sine in it
    assert!(s.len() > 48000 * 2 / 2, "{} samples", s.len());
    let loud = s.iter().filter(|v| v.abs() > 0.2).count();
    assert!(loud > 10_000, "{loud} loud samples");
    drop(s);
    // the Performance panel's figures for that stream
    let p = engine.perf();
    let d = p.devices.iter().find(|d| d.device == device).expect("stream figures");
    assert!(d.calls >= 70, "{} callbacks", d.calls);
    let load = d.busy_ns as f64 / d.budget_ns as f64;
    assert!(load > 0.0 && load < 0.5, "load {load}");
    assert!(d.late == 0, "{} late callbacks", d.late);
  }

  /// a Mic cue: an input's channel 2 (a writer thread, its own clock) heard on the bus
  #[test]
  fn plays_an_input_on_a_bus() {
    let got = test_sink("test:mic");
    let engine = AudioEngine::start_with(Box::new(|_| {}));
    let device = format!("{VIRTUAL_PREFIX}test:mic");
    engine.configure(EngineConfig { enabled: true, buffers: HashMap::new(), rates: HashMap::new(), buses: vec![BusConfig::stereo("queue", &device, 0)], inputs: vec![], align_buses: true });
    let tap = live::Tap::local(44100, 2);
    engine.inputs.lock().unwrap().insert("mic", tap.clone(), vec![1]);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (t, s) = (tap.clone(), stop.clone());
    let writer = thread::spawn(move || {
      let block = [0.0f32, 0.25].repeat(441);
      while !s.load(Ordering::Relaxed) {
        t.write(&block);
        thread::sleep(Duration::from_millis(10));
      }
    });
    let req: InputReq = serde_json::from_str(r#"{"id":9,"bus":"queue","input":"mic","volumeDb":0,"tag":"m1"}"#).unwrap();
    engine.play_input(req).unwrap();
    thread::sleep(Duration::from_millis(600));
    stop.store(true, Ordering::Relaxed);
    writer.join().unwrap();
    let s = got.lock().unwrap();
    // the mono channel on both outputs, at its level
    let tail = &s[s.len() / 2..s.len() * 3 / 4];
    let near = tail.iter().filter(|v| (**v - 0.25).abs() < 0.01).count();
    assert!(near * 10 > tail.len() * 9, "{near} of {} near 0.25", tail.len());
    assert!(engine.play_input(serde_json::from_str(r#"{"id":10,"bus":"queue","input":"none","volumeDb":0}"#).unwrap()).is_err());
  }

  #[test]
  fn effects_on_an_input_a_cue_and_a_bus() {
    let got = test_sink("test:fx");
    let engine = AudioEngine::start_with(Box::new(|_| {}));
    let device = format!("{VIRTUAL_PREFIX}test:fx");
    engine.configure(EngineConfig { enabled: true, buffers: HashMap::new(), rates: HashMap::new(), buses: vec![BusConfig::stereo("queue", &device, 0)], inputs: vec![], align_buses: true });
    let tap = live::Tap::local(48000, 1);
    engine.inputs.lock().unwrap().insert("mic", tap.clone(), vec![0]);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (t, s) = (tap.clone(), stop.clone());
    let writer = thread::spawn(move || {
      let block = [0.25f32].repeat(480);
      while !s.load(Ordering::Relaxed) {
        t.write(&block);
        thread::sleep(Duration::from_millis(10));
      }
    });
    let spec = |id: &str, kind: &str, params: &str| -> FxSpec { serde_json::from_str(&format!(r#"{{"id":"{id}","kind":"{kind}","params":{params}}}"#)).unwrap() };
    // the input +6 dB, the cue +6 dB: 0.25 → 1.0
    engine.fx_set("input:mic", vec![spec("a", "eq", r#"{"gain":6}"#)]);
    let req: InputReq = serde_json::from_str(r#"{"id":9,"bus":"queue","input":"mic","volumeDb":0,"fxOwner":"cue:c1","effects":[{"id":"b","kind":"eq","params":{"gain":6}}]}"#).unwrap();
    engine.play_input(req).unwrap();
    let level = |from: f32| -> f32 {
      thread::sleep(Duration::from_millis(400));
      let s = got.lock().unwrap();
      let tail = &s[(s.len() as f32 * from) as usize..];
      tail.iter().fold(0f32, |m, v| m.max(v.abs()))
    };
    let l = level(0.8);
    assert!((l - 1.0).abs() < 0.02, "input and cue gains: {l}");
    // the cue's gain changed while playing (a parameter, the chain stays)
    engine.fx_set("cue:c1", vec![spec("b", "eq", r#"{"gain":0}"#)]);
    got.lock().unwrap().clear();
    let l = level(0.5);
    assert!((l - 0.5).abs() < 0.02, "cue gain back to 0: {l}");
    // a limiter on the bus at -12 dB
    engine.fx_set("bus:queue", vec![spec("l", "limiter", r#"{"ceiling":-12}"#)]);
    got.lock().unwrap().clear();
    let l = level(0.5);
    assert!(l <= 0.2512 && l > 0.2, "bus limiter: {l}");
    let m = engine.fx_meters(&["bus:queue".into()]);
    assert!(m["bus:queue"].gr[0] > 5.0);
    assert!(m["bus:queue"].latency_ms > 1.0);
    // a Fade cue on the bus's limiter: its ceiling down to -20 dB
    engine.fx_fade("bus:queue", &[serde_json::from_str(r#"{"slot":"l","key":"ceiling","to":-20}"#).unwrap()], 0.05, curves::Curve::Linear, 0.5);
    got.lock().unwrap().clear();
    let l = level(0.5);
    assert!(l <= 0.1001, "faded ceiling: {l}");
    stop.store(true, Ordering::Relaxed);
    writer.join().unwrap();
  }

  #[test]
  #[ignore]
  fn plays_on_the_default_device() {
    let path = source::tests::write_wav(44100, 0.6);
    let last = Arc::new(Mutex::new(Vec::<(u32, String, f64, f64, u32)>::new()));
    let l2 = last.clone();
    let engine = AudioEngine::start_with(Box::new(move |p| {
      let mut l = l2.lock().unwrap();
      for v in p.voices {
        l.push((v.id, v.state.to_string(), v.elapsed, v.start_latency_ms, v.splices));
      }
    }));
    let devices = engine.devices().unwrap().devices;
    for d in &devices {
      println!("{} · {} · {} ch · {} Hz{}", d.host, d.name, d.channels, d.rate, if d.is_default { " (default)" } else { "" });
    }
    assert!(devices.iter().any(|d| d.is_default));
    // CUERIDER_TEST_DEVICE = part of a device name (e.g. an ASIO driver), CUERIDER_TEST_BUFFER = block size,
    // CUERIDER_TEST_OUT = first output channel (0-based)
    let device = std::env::var("CUERIDER_TEST_DEVICE")
      .ok()
      .map(|n| devices.iter().find(|d| d.name.contains(&n)).unwrap_or_else(|| panic!("no device matching {n}")).id.clone())
      .unwrap_or_default();
    let buffer_frames: u32 = std::env::var("CUERIDER_TEST_BUFFER").ok().and_then(|b| b.parse().ok()).unwrap_or(0);
    let out_start = std::env::var("CUERIDER_TEST_OUT").ok().and_then(|b| b.parse().ok()).unwrap_or(0);
    // CUERIDER_TEST_RATE: a rate for the whole test (also puts a driver back to a rate)
    let test_rate: u32 = std::env::var("CUERIDER_TEST_RATE").ok().and_then(|b| b.parse().ok()).unwrap_or(0);
    let config = |frames: u32| EngineConfig {
      enabled: true,
      buffers: HashMap::from([(device.clone(), frames)]),
      rates: if test_rate > 0 { HashMap::from([(device.clone(), test_rate)]) } else { HashMap::new() },
      buses: vec![BusConfig::stereo("queue", &device, out_start)],
      inputs: vec![],
      align_buses: true,
    };
    let status = engine.configure(config(buffer_frames));
    assert!(status.iter().any(|d| d.ok && d.buses.contains(&"queue".to_string())), "no device opened");
    let plain = PlanSpec::plain(0.0, 0.0);
    // prepared start: the ring is full before GO
    engine.prepare(vec![PrepItem { bus: "queue".into(), path: path.clone(), plan: plain.clone(), channels: 0, effects: vec![], fx_owner: String::new() }]);

    thread::sleep(Duration::from_millis(300));
    let req = |id, plan: PlanSpec| PlayReq {
      id,
      bus: "queue".into(),
      path: path.clone(),
      plan,
      offset: 0.0,
      volume_db: -60.0,
      trim_db: 0.0,
      pan: 0.0,
      fade_in: 0.0,
      fade_out: 0.0,
      speed: 1.0,
      matrix: None,
      channels: 0,
      tag: String::new(),
      effects: vec![],
      fx_owner: String::new(),
      envelope: vec![],
    };
    engine.play(req(1, plain)).unwrap();

    // an endless 0.2 s loop, devamped after a while: it plays its pass to the end and stops
    engine.play(req(2, PlanSpec { play_count: 0, ..PlanSpec::plain(0.0, 0.2) })).unwrap();
    thread::sleep(Duration::from_millis(700));
    engine.control(2, Op::Devamp { whole: false }).unwrap();
    // an endless loop edited to play once while it plays: it carries on and ends
    engine.play(req(3, PlanSpec { play_count: 0, ..PlanSpec::plain(0.0, 0.2) })).unwrap();
    thread::sleep(Duration::from_millis(300));
    engine.control(3, Op::Replan { spec: PlanSpec::plain(0.0, 0.2) }).unwrap();
    thread::sleep(Duration::from_millis(900));
    // the bus under test (the other buses, not configured, open the system default)
    let ours = |st: &[DeviceStatus]| st.iter().find(|d| d.ok && d.buses.contains(&"queue".to_string())).cloned().expect("queue device open");
    let st = engine.status.lock().unwrap().clone();
    let d = ours(&st);
    println!("device {} ({}) · {} Hz · {} ch · block {} (asked {}) · output latency {:.1} ms", d.name, d.host, d.rate, d.channels, d.buffer_frames, d.asked_frames, d.latency_ms);
    let l = last.lock().unwrap();
    let ended = l.iter().find(|v| v.0 == 1 && v.1 == "ended").expect("voice 1 did not end");
    println!("played {:.3} s · GO → output {:.2} ms", ended.2, ended.3);
    assert!((ended.2 - 0.6).abs() < 0.02);
    assert!(ended.3 > 0.0);
    let looped = l.iter().find(|v| v.0 == 2 && v.1 == "ended").expect("devamped loop did not end");
    println!("loop devamped after {:.3} s ({} splice)", looped.2, looped.4);
    // left at the end of a pass: a whole number of 0.2 s passes
    let passes = looped.2 / 0.2;
    assert!((passes - passes.round()).abs() < 0.03 && passes >= 3.0, "{}", looped.2);
    assert_eq!(looped.4, 1);
    let replanned = l.iter().find(|v| v.0 == 3 && v.1 == "ended").expect("loop edited to play once did not end");
    println!("edited loop ended after {:.3} s", replanned.2);
    // its play time went on (0.3 s before the edit, then the rest of its pass)
    assert!(replanned.2 > 0.3 && replanned.2 < 0.8, "{}", replanned.2);
    drop(l);

    // a new block size reopens the device (ASIO only: WASAPI keeps the Windows period)
    let initial_rate = d.rate;
    if buffer_frames > 0 && d.host == "ASIO" && test_rate == 0 {
      let d = ours(&engine.configure(config(buffer_frames * 2)));
      assert_eq!(d.asked_frames, buffer_frames * 2);
      engine.play(req(3, PlanSpec::plain(0.0, 0.0))).unwrap();
      thread::sleep(Duration::from_millis(1100));
      let d = ours(&engine.status.lock().unwrap());
      println!("reopened: block {} (asked {}) · output latency {:.1} ms", d.buffer_frames, d.asked_frames, d.latency_ms);
      assert_eq!(d.buffer_frames, buffer_frames * 2);
      assert!(last.lock().unwrap().iter().any(|v| v.0 == 3 && v.1 == "ended"), "voice 3 did not play");

      // a sample rate override (44.1 kHz), then back to the driver default
      let mut cfg = config(buffer_frames);
      cfg.rates.insert(device.clone(), 44100);
      let d = ours(&engine.configure(cfg));
      println!("rate override: {} Hz (asked {})", d.rate, d.asked_rate);
      assert_eq!((d.asked_rate, d.rate), (44100, 44100));
      engine.play(req(4, PlanSpec::plain(0.0, 0.0))).unwrap();
      thread::sleep(Duration::from_millis(1100));
      assert!(last.lock().unwrap().iter().any(|v| v.0 == 4 && v.1 == "ended" && (v.2 - 0.6).abs() < 0.02), "voice 4 did not play at 44.1 kHz");
      let d = ours(&engine.configure(config(buffer_frames)));
      println!("rate back to default: {} Hz", d.rate);
      assert_eq!((d.asked_rate, d.rate), (0, initial_rate), "the driver goes back to the rate it had");
    }
  }
}
