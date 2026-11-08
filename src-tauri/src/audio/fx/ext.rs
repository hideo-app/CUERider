//! CLAP plugins, run in another process (`cuerider-fxhost.exe`, the `fx-host` crate): a
//! plugin that crashes takes the host down, not CueRider.
//!
//! - a run of consecutive plugins in a chain is one `Segment`: a shared memory with a ring
//!   of input and a ring of output; the audio thread writes a block, wakes the host (an
//!   event: never waits) and reads the output a fixed delay behind — one device block plus
//!   a margin. Whatever the host has not done in time (late, crashed, starting) is played
//!   dry from the input ring, delayed the same: the effect drops out, the sound never does
//! - control: JSON lines on the host's stdin / stdout. Every segment's creation message is
//!   kept (with the plugins' latest state and values) so a host that died is started again
//!   and given its segments back
//! - events for the UI (plugin ready with its parameters, values moved in its window, state
//!   to save, crash) go out through `set_emitter`

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};

use super::FxSpec;
use crate::audio::matrix::MAXC;

pub const SEG_MAGIC: u32 = 0x4352_4658; // "CRFX"
/// frames in each ring
pub const SEG_CAPACITY: usize = 16384;
/// the longest delay the output is read behind (device blocks larger than this play dry)
const MAX_DELAY: usize = 8192;
/// scheduling margin beyond one device block (seconds)
const MARGIN_S: f64 = 0.004;

/// the head of a segment's shared memory; the two rings follow it
/// (layout shared with fx-host/src/shm.rs)
#[repr(C)]
pub struct SegHeader {
  pub magic: u32,
  pub channels: u32,
  pub rate: u32,
  pub capacity: u32,
  /// frames written into the input ring (by CueRider)
  pub in_written: AtomicU64,
  /// frames of output done (by the host)
  pub out_written: AtomicU64,
  /// the host has its plugins running
  pub ready: AtomicU32,
  /// the plugins' own latency, frames (written by the host)
  pub latency: AtomicU32,
  /// parameters faded from CueRider's audio thread: the host turns each changed one into a
  /// parameter event before processing
  pub auto: [AutoSlot; AUTO_SLOTS],
}

pub const AUTO_SLOTS: usize = 32;

#[repr(C)]
pub struct AutoSlot {
  /// plugin of the run, parameter id
  pub sub: AtomicU32,
  pub id: AtomicU32,
  /// f64 bits
  pub value: AtomicU64,
  /// bumped after each new value
  pub seq: AtomicU32,
  pub _pad: u32,
}

pub fn seg_bytes(channels: usize) -> usize {
  std::mem::size_of::<SegHeader>() + 2 * SEG_CAPACITY * channels * 4
}

// ---------------------------------------------------------------- shared memory

#[cfg(windows)]
struct SegMem {
  handle: windows::Win32::Foundation::HANDLE,
  view: windows::Win32::System::Memory::MEMORY_MAPPED_VIEW_ADDRESS,
}

#[cfg(windows)]
unsafe impl Send for SegMem {}
#[cfg(windows)]
unsafe impl Sync for SegMem {}

#[cfg(windows)]
impl SegMem {
  fn create(name: &str, bytes: usize) -> Option<SegMem> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, FILE_MAP_ALL_ACCESS, PAGE_READWRITE};
    unsafe {
      let handle = CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, bytes as u32, &HSTRING::from(name)).ok()?;
      let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, bytes);
      if view.Value.is_null() {
        let _ = CloseHandle(handle);
        return None;
      }
      // a fresh page-file mapping is zeroed
      Some(SegMem { handle, view })
    }
  }
  fn ptr(&self) -> *mut u8 {
    self.view.Value as *mut u8
  }
}

#[cfg(windows)]
impl Drop for SegMem {
  fn drop(&mut self) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Memory::UnmapViewOfFile;
    unsafe {
      let _ = UnmapViewOfFile(self.view);
      let _ = CloseHandle(self.handle);
    }
  }
}

/// the event that wakes the host's audio thread
#[cfg(windows)]
struct Wake(windows::Win32::Foundation::HANDLE);
#[cfg(windows)]
unsafe impl Send for Wake {}
#[cfg(windows)]
unsafe impl Sync for Wake {}

#[cfg(windows)]
impl Wake {
  fn create(name: &str) -> Option<Wake> {
    use windows::core::HSTRING;
    use windows::Win32::System::Threading::CreateEventW;
    unsafe { CreateEventW(None, false, false, &HSTRING::from(name)).ok().map(Wake) }
  }
  fn set(&self) {
    unsafe {
      let _ = windows::Win32::System::Threading::SetEvent(self.0);
    }
  }
}

#[cfg(windows)]
impl Drop for Wake {
  fn drop(&mut self) {
    unsafe {
      let _ = windows::Win32::Foundation::CloseHandle(self.0);
    }
  }
}

// ---------------------------------------------------------------- segment (audio side)

/// a run of plugins in the host, as the audio thread sees it
pub struct Segment {
  pub id: u64,
  #[cfg(windows)]
  mem: SegMem,
  #[cfg(windows)]
  wake: Arc<Wake>,
  ch: usize,
  written: u64,
  delay: usize,
  margin: usize,
  /// the delay was set from the device's block: it stays (the look-ahead counts on it)
  fixed: bool,
  /// automation slots in use: (plugin, parameter)
  autos: [(u32, u32); AUTO_SLOTS],
  n_autos: usize,
  /// frames played from the host's output (not the dry fallback)
  pub wet: Arc<AtomicU64>,
  /// told to the host when dropped (off the audio thread: chains go to the trash)
  host: Weak<Inner>,
}

impl Segment {
  #[cfg(windows)]
  fn header(&self) -> &SegHeader {
    unsafe { &*(self.mem.ptr() as *const SegHeader) }
  }

  #[cfg(windows)]
  fn ring(&self, out: bool) -> *mut f32 {
    let off = std::mem::size_of::<SegHeader>() + if out { SEG_CAPACITY * self.ch * 4 } else { 0 };
    unsafe { self.mem.ptr().add(off) as *mut f32 }
  }

  /// the host has its plugins running
  pub fn ready(&self) -> bool {
    #[cfg(windows)]
    return self.header().ready.load(Ordering::Acquire) != 0;
    #[cfg(not(windows))]
    false
  }

  /// in place: the block goes to the host, the output comes from `delay` frames back
  pub fn process(&mut self, buf: &mut [f32], frames: usize, stride: usize) {
    #[cfg(windows)]
    {
      let ch = self.ch;
      let cap = SEG_CAPACITY as u64;
      if frames > MAX_DELAY {
        return;
      }
      if self.delay < frames + if self.fixed { 0 } else { self.margin } {
        self.delay = (frames + self.margin).min(MAX_DELAY);
      }
      let w = self.written;
      let (inr, outr) = (self.ring(false), self.ring(true));
      // in
      for f in 0..frames {
        let at = ((w + f as u64) % cap) as usize * ch;
        for c in 0..ch {
          let s = if c < stride { buf[f * stride + c] } else { 0.0 };
          unsafe { *inr.add(at + c) = s };
        }
      }
      self.written = w + frames as u64;
      self.header().in_written.store(self.written, Ordering::Release);
      self.wake.set();
      // out: positions w - delay … ; done by the host, or the dry input
      let done = self.header().out_written.load(Ordering::Acquire);
      let d = self.delay as u64;
      // counted here, stored once per block (an atomic per frame is wasted on the audio thread)
      let mut wet_frames = 0u64;
      for f in 0..frames {
        let pos = w + f as u64;
        let frame = &mut buf[f * stride..f * stride + stride.min(ch)];
        if pos < d {
          frame.fill(0.0);
          continue;
        }
        let p = pos - d;
        let wet = p < done && done - p <= cap - frames as u64;
        wet_frames += wet as u64;
        let ring = if wet { outr } else { inr };
        let at = (p % cap) as usize * ch;
        for (c, s) in frame.iter_mut().enumerate() {
          *s = unsafe { *ring.add(at + c) };
        }
      }
      if wet_frames > 0 {
        self.wet.fetch_add(wet_frames, Ordering::Relaxed);
      }
    }
    #[cfg(not(windows))]
    {
      let _ = (buf, frames, stride);
    }
  }
}

impl Segment {
  /// frames the run delays its sound by: the read-behind plus the plugins' own latency
  pub fn latency(&self) -> usize {
    #[cfg(windows)]
    return self.delay + self.header().latency.load(Ordering::Relaxed) as usize;
    #[cfg(not(windows))]
    self.delay
  }

  /// how far behind the output is read (0 = not set yet)
  pub fn delay(&self) -> usize {
    self.delay
  }

  /// everything written has been processed by the host
  pub fn caught_up(&self) -> bool {
    #[cfg(windows)]
    return self.header().out_written.load(Ordering::Acquire) >= self.written;
    #[cfg(not(windows))]
    true
  }

  /// a faded parameter's value now (audio thread: atomics only)
  pub fn automate(&mut self, sub: u32, id: u32, value: f64) {
    #[cfg(windows)]
    {
      let i = match self.autos[..self.n_autos].iter().position(|a| *a == (sub, id)) {
        Some(i) => i,
        None if self.n_autos < AUTO_SLOTS => {
          self.autos[self.n_autos] = (sub, id);
          self.n_autos += 1;
          self.n_autos - 1
        }
        None => return,
      };
      let a = &self.header().auto[i];
      a.sub.store(sub, Ordering::Relaxed);
      a.id.store(id, Ordering::Relaxed);
      a.value.store(value.to_bits(), Ordering::Relaxed);
      a.seq.fetch_add(1, Ordering::Release);
    }
    #[cfg(not(windows))]
    let _ = (sub, id, value);
  }
}

impl Drop for Segment {
  fn drop(&mut self) {
    if let Some(h) = self.host.upgrade() {
      h.forget(self.id);
    }
  }
}

// ---------------------------------------------------------------- host (control side)

/// what goes to the UI
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FxEvent {
  /// "bus:<id>", "input:<id>", "cue:<id>"
  pub owner: String,
  /// the slot's id in the chain
  pub slot: String,
  /// "ready", "param", "state", "closed", "error", "crashed"
  pub kind: String,
  pub data: Value,
}

struct SegReg {
  owner: String,
  /// the run's slots as last given (state and values kept up to date)
  specs: Vec<FxSpec>,
  ch: usize,
  rate: u32,
  shm: String,
  /// opened only to edit a cue's plugins (no audio goes through it)
  editor: bool,
  /// keeps the shared memory of an editor alive
  _hold: Option<Box<Segment>>,
}

struct Proc {
  child: Child,
  stdin: ChildStdin,
}

/// where the host's events for the UI go
pub type Emitter = Box<dyn Fn(FxEvent) + Send>;

struct Inner {
  segs: Mutex<HashMap<u64, SegReg>>,
  /// plugin info from "ready" (by segment, plugin)
  info: Mutex<HashMap<(u64, usize), Value>>,
  proc: Mutex<Option<Proc>>,
  /// the host exited by itself: started again on the next need
  dead: AtomicBool,
  restarts: AtomicU32,
  #[cfg(windows)]
  wake: Arc<Wake>,
  wake_name: String,
  emit: Mutex<Option<Emitter>>,
  me: Mutex<Weak<Inner>>,
}

/// segment numbers, for the whole process
static NEXT_SEG: AtomicU64 = AtomicU64::new(1);

/// the plugin host: one process, started at the first plugin
#[derive(Clone)]
pub struct FxHost(Arc<Inner>);

/// the host executable, shipped inside the app (built by build.rs)
static HOST_EXE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cuerider-fxhost.exe"));

pub fn host_included() -> bool {
  !HOST_EXE.is_empty()
}

fn local_dir() -> PathBuf {
  std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("CueRider")
}

/// writes the host executable out once per build (named by its size and hash)
fn host_exe() -> Result<PathBuf, String> {
  if HOST_EXE.is_empty() {
    return Err("the plugin host is not included in this build".into());
  }
  let mut h: u64 = 0xcbf2_9ce4_8422_2325;
  // every byte: two builds must never share a name (the old one would be run)
  for b in HOST_EXE.iter() {
    h = (h ^ *b as u64).wrapping_mul(0x100_0000_01b3);
  }
  let dir = local_dir().join("fxhost");
  let path = dir.join(format!("cuerider-fxhost-{}-{h:016x}.exe", HOST_EXE.len()));
  if !path.exists() {
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // earlier versions (an update): removed, unless one is still running
    if let Ok(rd) = std::fs::read_dir(&dir) {
      for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if n.starts_with("cuerider-fxhost-") && n.ends_with(".exe") {
          let _ = std::fs::remove_file(e.path());
        }
      }
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, HOST_EXE).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
  }
  Ok(path)
}

fn no_window(cmd: &mut Command) {
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000);
  }
  #[cfg(not(windows))]
  let _ = cmd;
}

impl FxHost {
  pub fn new() -> FxHost {
    let pid = std::process::id();
    let wake_name = format!(r"Local\CueRider-fx-{pid}-wake");
    let inner = Arc::new(Inner {
      segs: Mutex::new(HashMap::new()),
      info: Mutex::new(HashMap::new()),
      proc: Mutex::new(None),
      dead: AtomicBool::new(false),
      restarts: AtomicU32::new(0),
      #[cfg(windows)]
      wake: Arc::new(Wake::create(&wake_name).expect("plugin host wake event")),
      wake_name,
      emit: Mutex::new(None),
      me: Mutex::new(Weak::new()),
    });
    *inner.me.lock().unwrap() = Arc::downgrade(&inner);
    FxHost(inner)
  }

  pub fn set_emitter(&self, f: Emitter) {
    *self.0.emit.lock().unwrap() = Some(f);
  }

  /// the plugins of `run` (consecutive CLAP slots starting at the chain's slot `start`) as
  /// one segment for `ch` channels at `rate`
  pub fn segment(&self, run: &[FxSpec], ch: usize, rate: u32, block: usize, owner: &str) -> Option<Segment> {
    self.make(run, ch, rate, block, owner, false)
  }

  fn make(&self, run: &[FxSpec], ch: usize, rate: u32, block: usize, owner: &str, editor: bool) -> Option<Segment> {
    #[cfg(windows)]
    {
      let ch = ch.clamp(1, MAXC);
      // unique in the process (its shared memory is named by it)
      let id = NEXT_SEG.fetch_add(1, Ordering::Relaxed);
      let shm = format!(r"Local\CueRider-fx-{}-{id}", std::process::id());
      let mem = SegMem::create(&shm, seg_bytes(ch))?;
      unsafe {
        let h = &mut *(mem.ptr() as *mut SegHeader);
        h.magic = SEG_MAGIC;
        h.channels = ch as u32;
        h.rate = rate;
        h.capacity = SEG_CAPACITY as u32;
      }
      let margin = (MARGIN_S * rate as f64) as usize;
      // the read-behind is fixed from the start (a voice looks ahead by it): the device's
      // block, or the mixer's largest when it is not known yet
      let block = if block > 0 { block } else { crate::audio::mixer::BLOCK };
      let delay = (block + margin).min(MAX_DELAY);
      let seg = Segment { id, mem, wake: self.0.wake.clone(), ch, written: 0, delay, margin, fixed: true, autos: [(0, 0); AUTO_SLOTS], n_autos: 0, wet: Arc::new(AtomicU64::new(0)), host: Arc::downgrade(&self.0) };
      let reg = SegReg { owner: owner.to_string(), specs: run.to_vec(), ch, rate, shm, editor, _hold: None };
      let msg = create_msg(id, &reg);
      self.0.segs.lock().unwrap().insert(id, reg);
      // a host started now gets every segment there is, this one included: not twice
      if let Err(e) = self.0.send_create(&msg) {
        log::warn!("plugin host: {e}");
        self.0.emit_all(owner, run, "error", json!(e));
      }
      Some(seg)
    }
    #[cfg(not(windows))]
    {
      let _ = (run, ch, rate, block, owner, editor);
      None
    }
  }

  /// the chains of `owner` changed values: plugins' parameters, bypasses and states
  /// (a state only when it is not the one the plugin itself reported)
  pub fn update(&self, owner: &str, specs: &[FxSpec]) {
    let by_id: HashMap<&str, &FxSpec> = specs.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut msgs = Vec::new();
    {
      let mut segs = self.0.segs.lock().unwrap();
      for (id, reg) in segs.iter_mut().filter(|(_, r)| r.owner == owner) {
        for (k, old) in reg.specs.iter_mut().enumerate() {
          let Some(new) = by_id.get(old.id.as_str()) else { continue };
          if old.bypass != new.bypass {
            msgs.push(json!({"op": "bypass", "seg": id, "sub": k, "on": new.bypass}));
          }
          for (pk, v) in &new.params {
            if old.params.get(pk) != Some(v) {
              if let Ok(pid) = pk.parse::<u32>() {
                msgs.push(json!({"op": "param", "seg": id, "sub": k, "id": pid, "value": v}));
              }
            }
          }
          let (os, ns) = (old.clap.as_ref().and_then(|c| c.state.clone()), new.clap.as_ref().and_then(|c| c.state.clone()));
          if ns.is_some() && os != ns {
            msgs.push(json!({"op": "setState", "seg": id, "sub": k, "data": ns}));
          }
          *old = (*new).clone();
        }
      }
    }
    for m in msgs {
      let _ = self.0.send(&m);
    }
  }

  /// opens the window of `owner`'s plugin in slot `slot`; a cue with nothing playing gets an
  /// editor instance made from `run` (its run of plugins), kept until `release`
  pub fn gui(&self, owner: &str, slot: &str, run: &[FxSpec]) -> Result<(), String> {
    let (seg, sub) = self.instance(owner, slot, run)?;
    self.0.send(&json!({"op": "gui", "seg": seg, "sub": sub}))
  }

  /// loads one of the plugin's own presets into `owner`'s plugin in slot `slot` (its state
  /// comes back as an event and is kept in the show)
  pub fn load_preset(&self, owner: &str, slot: &str, run: &[FxSpec], preset: &Value) -> Result<(), String> {
    let (seg, sub) = self.instance(owner, slot, run)?;
    // a VST3 preset file says whose it is: the host checks it against the class
    let plugin_id = run.iter().find(|s| s.id == slot).and_then(|s| s.clap.as_ref()).map(|c| c.plugin_id.clone()).unwrap_or_default();
    self.0.send(&json!({"op": "loadPreset", "seg": seg, "sub": sub, "kind": preset["kind"], "location": preset["location"], "loadKey": preset["loadKey"], "pluginId": plugin_id}))
  }

  /// the plugin's own presets (each library asked in a host process of its own)
  pub fn plugin_presets(path: &str, plugin_id: &str) -> Result<Value, String> {
    let exe = host_exe()?;
    let mut cmd = Command::new(&exe);
    cmd.arg("--presets").arg(path).arg(plugin_id).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    no_window(&mut cmd);
    let text = run_with_timeout(cmd, Duration::from_secs(60)).ok_or("the plugin crashed or hung while listing its presets")?;
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    Ok(v["presets"].clone())
  }

  /// the newest instance of `owner`'s plugin in slot `slot`; none (a cue not playing): an
  /// editor instance made from `run`, kept until `release`
  fn instance(&self, owner: &str, slot: &str, run: &[FxSpec]) -> Result<(u64, usize), String> {
    let found = {
      let segs = self.0.segs.lock().unwrap();
      // the newest segment of the owner that has the slot
      segs.iter().filter(|(_, r)| r.owner == owner).filter_map(|(id, r)| r.specs.iter().position(|s| s.id == slot).map(|k| (*id, k))).max_by_key(|(id, _)| *id)
    };
    let (seg, sub) = match found {
      Some(x) => x,
      None => {
        let Some(k) = run.iter().position(|s| s.id == slot) else { return Err("no such plugin".into()) };
        let seg = self.make(run, 2, 48000, 0, owner, true).ok_or("could not start the plugin")?;
        let id = seg.id;
        if let Some(r) = self.0.segs.lock().unwrap().get_mut(&id) {
          r._hold = Some(Box::new(seg));
        }
        (id, k)
      }
    };
    Ok((seg, sub))
  }

  /// the editor instances of `owner` (its inspector closed)
  pub fn release(&self, owner: &str) {
    let held: Vec<Box<Segment>> = {
      let mut segs = self.0.segs.lock().unwrap();
      segs.values_mut().filter(|r| r.owner == owner && r.editor).filter_map(|r| r._hold.take()).collect()
    };
    // dropping them tells the host
    drop(held);
  }

  /// the parameters of the plugins `owner` has running: (slot id, info from "ready")
  pub fn info(&self, owner: &str) -> Vec<(String, Value)> {
    let segs = self.0.segs.lock().unwrap();
    let info = self.0.info.lock().unwrap();
    let mut out: Vec<(u64, String, Value)> = Vec::new();
    for (id, r) in segs.iter().filter(|(_, r)| r.owner == owner) {
      for (k, s) in r.specs.iter().enumerate() {
        if let Some(v) = info.get(&(*id, k)) {
          out.push((*id, s.id.clone(), v.clone()));
        }
      }
    }
    // the newest instance of each slot
    out.sort_by_key(|(id, _, _)| std::cmp::Reverse(*id));
    let mut seen = Vec::new();
    out.into_iter().filter(|(_, s, _)| if seen.contains(s) { false } else { seen.push(s.clone()); true }).map(|(_, s, v)| (s, v)).collect()
  }

  /// the CLAP plugins installed (`extra` folders too), each file looked at in its own host
  /// process: a plugin that crashes while loading is left out
  pub fn scan(extra: &[String], force: bool) -> Result<Value, String> {
    let exe = host_exe()?;
    let cache_path = local_dir().join("clap-cache.json");
    let cache: HashMap<String, Value> = if force { HashMap::new() } else { std::fs::read(&cache_path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default() };
    let mut files = Vec::new();
    for dir in clap_dirs(extra) {
      collect_clap(&dir, &mut files, 0);
    }
    for dir in vst3_dirs(extra) {
      collect_vst3(&dir, &mut files, 0);
    }
    files.sort();
    files.dedup();
    let mut found = HashMap::new();
    let mut out = Vec::new();
    for f in files {
      let key = f.to_string_lossy().to_string();
      let stamp = std::fs::metadata(&f).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
      let entry = match cache.get(&key) {
        Some(v) if v["stamp"].as_u64() == Some(stamp) => v.clone(),
        _ => {
          let mut cmd = Command::new(&exe);
          cmd.arg("--scan").arg(&f).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
          no_window(&mut cmd);
          let res = run_with_timeout(cmd, Duration::from_secs(20));
          match res {
            Some(text) => match serde_json::from_str::<Value>(&text) {
              Ok(v) => json!({"stamp": stamp, "plugins": v["plugins"].clone(), "error": v["error"].clone()}),
              Err(_) => json!({"stamp": stamp, "plugins": [], "error": "unreadable answer"}),
            },
            None => json!({"stamp": stamp, "plugins": [], "error": "crashed or hung while loading"}),
          }
        }
      };
      for p in entry["plugins"].as_array().into_iter().flatten() {
        let mut p = p.clone();
        p["path"] = json!(key);
        out.push(p);
      }
      if let Some(e) = entry["error"].as_str() {
        if !e.is_empty() {
          out.push(json!({"path": key, "error": e}));
        }
      }
      found.insert(key, entry);
    }
    if let Ok(b) = serde_json::to_vec(&found) {
      let _ = std::fs::create_dir_all(local_dir());
      let _ = std::fs::write(&cache_path, b);
    }
    Ok(json!(out))
  }
}

/// CLAP's standard folders, then the user's
fn clap_dirs(extra: &[String]) -> Vec<PathBuf> {
  let mut v = Vec::new();
  if let Some(p) = std::env::var_os("CLAP_PATH") {
    v.extend(std::env::split_paths(&p));
  }
  if let Some(p) = std::env::var_os("COMMONPROGRAMFILES") {
    v.push(PathBuf::from(p).join("CLAP"));
  }
  if let Some(p) = std::env::var_os("LOCALAPPDATA") {
    v.push(PathBuf::from(p).join("Programs").join("Common").join("CLAP"));
  }
  v.extend(extra.iter().filter(|s| !s.is_empty()).map(PathBuf::from));
  v
}

/// VST3's standard folders, then the user's (the same extra folders as CLAP)
fn vst3_dirs(extra: &[String]) -> Vec<PathBuf> {
  let mut v = Vec::new();
  if let Some(p) = std::env::var_os("COMMONPROGRAMFILES") {
    v.push(PathBuf::from(p).join("VST3"));
  }
  if let Some(p) = std::env::var_os("LOCALAPPDATA") {
    v.push(PathBuf::from(p).join("Programs").join("Common").join("VST3"));
  }
  v.extend(extra.iter().filter(|s| !s.is_empty()).map(PathBuf::from));
  v
}

/// `.vst3` modules: a bundle folder (taken whole, not looked into) or a single file
fn collect_vst3(dir: &std::path::Path, out: &mut Vec<PathBuf>, depth: usize) {
  if depth > 6 {
    return;
  }
  let Ok(rd) = std::fs::read_dir(dir) else { return };
  for e in rd.flatten() {
    let p = e.path();
    if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("vst3")) {
      out.push(p);
    } else if p.is_dir() {
      collect_vst3(&p, out, depth + 1);
    }
  }
}

fn collect_clap(dir: &std::path::Path, out: &mut Vec<PathBuf>, depth: usize) {
  if depth > 6 {
    return;
  }
  let Ok(rd) = std::fs::read_dir(dir) else { return };
  for e in rd.flatten() {
    let p = e.path();
    let is_clap = p.extension().is_some_and(|x| x.eq_ignore_ascii_case("clap"));
    // a .clap is a file on Windows (a bundle folder elsewhere)
    if is_clap && p.is_file() {
      out.push(p);
    } else if p.is_dir() {
      collect_clap(&p, out, depth + 1);
    }
  }
}

/// a child's stdout, or None if it failed or took too long (then it is killed)
fn run_with_timeout(mut cmd: Command, limit: Duration) -> Option<String> {
  let mut child = cmd.spawn().ok()?;
  let mut stdout = child.stdout.take()?;
  let reader = std::thread::spawn(move || {
    let mut s = String::new();
    let _ = std::io::Read::read_to_string(&mut stdout, &mut s);
    s
  });
  let start = std::time::Instant::now();
  loop {
    match child.try_wait() {
      Ok(Some(st)) => {
        let text = reader.join().ok()?;
        return if st.success() { Some(text) } else { None };
      }
      Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(20)),
      _ => {
        let _ = child.kill();
        let _ = child.wait();
        return None;
      }
    }
  }
}

fn create_msg(id: u64, r: &SegReg) -> Value {
  let plugins: Vec<Value> = r
    .specs
    .iter()
    .map(|s| {
      let c = s.clap.as_ref();
      let params: HashMap<&str, f32> = s.params.iter().map(|(k, v)| (k.as_str(), *v)).collect();
      json!({
        "path": c.map(|c| c.path.clone()).unwrap_or_default(),
        "pluginId": c.map(|c| c.plugin_id.clone()).unwrap_or_default(),
        "state": c.and_then(|c| c.state.clone()),
        "params": params,
        "bypass": s.bypass,
        "title": format!("{} — {}", c.map(|c| c.name.clone()).unwrap_or_default(), r.owner),
      })
    })
    .collect();
  json!({"op": "create", "seg": id, "shm": r.shm, "channels": r.ch, "rate": r.rate, "editor": r.editor, "plugins": plugins})
}

impl Inner {
  fn emit(&self, ev: FxEvent) {
    if let Some(f) = self.emit.lock().unwrap().as_ref() {
      f(ev);
    }
  }

  fn emit_all(&self, owner: &str, run: &[FxSpec], kind: &str, data: Value) {
    for s in run {
      self.emit(FxEvent { owner: owner.to_string(), slot: s.id.clone(), kind: kind.into(), data: data.clone() });
    }
  }

  /// a segment's audio side is gone
  fn forget(&self, id: u64) {
    let gone = self.segs.lock().unwrap().remove(&id);
    self.info.lock().unwrap().retain(|(s, _), _| *s != id);
    if gone.is_some() {
      // never starts the host (this can run on the audio thread, when the mixer's trash
      // queue is full): a host started later is only given the segments still registered
      if let Some(proc) = self.proc.lock().unwrap().as_mut() {
        let _ = writeln!(proc.stdin, r#"{{"op":"destroy","seg":{id}}}"#).and_then(|_| proc.stdin.flush());
      }
    }
  }

  /// a segment's creation: sent, unless the host is started by it (it got them all then)
  fn send_create(&self, msg: &Value) -> Result<(), String> {
    {
      let mut p = self.proc.lock().unwrap();
      if p.is_none() {
        *p = Some(self.spawn()?);
        return Ok(());
      }
    }
    self.send(msg)
  }

  fn send(&self, msg: &Value) -> Result<(), String> {
    let mut p = self.proc.lock().unwrap();
    if p.is_none() {
      *p = Some(self.spawn()?);
    }
    let line = format!("{msg}\n");
    let proc = p.as_mut().unwrap();
    if proc.stdin.write_all(line.as_bytes()).and_then(|_| proc.stdin.flush()).is_err() {
      // it died: the reader thread starts it again with every segment
      return Err("the plugin host is not running".into());
    }
    Ok(())
  }

  /// starts the host; its segments (after a crash) are sent again
  fn spawn(&self) -> Result<Proc, String> {
    let exe = host_exe()?;
    let mut cmd = Command::new(exe);
    cmd.arg("--wake").arg(&self.wake_name).arg("--parent").arg(std::process::id().to_string()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    no_window(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| format!("plugin host: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("plugin host: no stdin")?;
    let stdout = child.stdout.take().ok_or("plugin host: no stdout")?;
    self.dead.store(false, Ordering::Relaxed);
    let me = self.me.lock().unwrap().clone();
    std::thread::Builder::new()
      .name("cuerider-fxhost-read".into())
      .spawn(move || {
        for line in BufReader::new(stdout).lines() {
          let Ok(line) = line else { break };
          let Some(inner) = me.upgrade() else { return };
          if let Ok(v) = serde_json::from_str::<Value>(&line) {
            inner.on_event(v);
          }
        }
        if let Some(inner) = me.upgrade() {
          inner.on_exit();
        }
      })
      .map_err(|e| e.to_string())?;
    // segments already there (a restart): given back to the new host
    let msgs: Vec<Value> = self.segs.lock().unwrap().iter().map(|(id, r)| create_msg(*id, r)).collect();
    for m in msgs {
      let _ = stdin.write_all(format!("{m}\n").as_bytes());
    }
    let _ = stdin.flush();
    Ok(Proc { child, stdin })
  }

  fn on_exit(&self) {
    let mut p = self.proc.lock().unwrap();
    if let Some(mut proc) = p.take() {
      let _ = proc.child.wait();
    }
    drop(p);
    self.dead.store(true, Ordering::Relaxed);
    self.info.lock().unwrap().clear();
    // every plugin plays dry meanwhile (their segments are not ready)
    let owners: Vec<(String, Vec<FxSpec>)> = {
      let segs = self.segs.lock().unwrap();
      segs.values().map(|r| (r.owner.clone(), r.specs.clone())).collect()
    };
    if owners.is_empty() {
      return;
    }
    #[cfg(windows)]
    {
      let segs = self.segs.lock().unwrap();
      for r in segs.values() {
        if let Some(h) = r._hold.as_ref() {
          h.header().ready.store(0, Ordering::Release);
        }
      }
    }
    for (o, run) in &owners {
      self.emit_all(o, run, "crashed", Value::Null);
    }
    let n = self.restarts.fetch_add(1, Ordering::Relaxed);
    log::warn!("plugin host exited: starting it again");
    // started again with every segment (a little later each time it keeps crashing)
    std::thread::sleep(Duration::from_millis(500 * (n as u64 + 1).min(10)));
    let mut p = self.proc.lock().unwrap();
    if p.is_none() {
      match self.spawn() {
        Ok(proc) => *p = Some(proc),
        Err(e) => log::warn!("{e}"),
      }
    }
  }

  fn on_event(&self, v: Value) {
    let ev = v["ev"].as_str().unwrap_or("");
    if ev == "log" {
      log::info!("plugin host: {}", v["msg"].as_str().unwrap_or(""));
      return;
    }
    let seg = v["seg"].as_u64().unwrap_or(0);
    let sub = v["sub"].as_u64().unwrap_or(0) as usize;
    let (owner, slot) = {
      let mut segs = self.segs.lock().unwrap();
      let Some(r) = segs.get_mut(&seg) else { return };
      let Some(spec) = r.specs.get_mut(sub) else { return };
      // what the plugin reports is kept for a restart
      match ev {
        "param" => {
          if let (Some(id), Some(val)) = (v["id"].as_u64(), v["value"].as_f64()) {
            spec.params.insert(id.to_string(), val as f32);
          }
        }
        "state" => {
          if let (Some(c), Some(d)) = (spec.clap.as_mut(), v["data"].as_str()) {
            c.state = Some(d.to_string());
          }
        }
        _ => {}
      }
      (r.owner.clone(), spec.id.clone())
    };
    if ev == "ready" {
      self.info.lock().unwrap().insert((seg, sub), v.clone());
    }
    // the values the plugin reports keep its parameter list current (a reloaded page asks)
    if ev == "param" {
      if let (Some(id), Some(val)) = (v["id"].as_u64(), v["value"].as_f64()) {
        if let Some(info) = self.info.lock().unwrap().get_mut(&(seg, sub)) {
          if let Some(p) = info["params"].as_array_mut().and_then(|ps| ps.iter_mut().find(|p| p["id"].as_u64() == Some(id))) {
            p["value"] = json!(val);
          }
        }
      }
    }
    self.emit(FxEvent { owner, slot, kind: ev.to_string(), data: v });
  }
}

impl Drop for Inner {
  fn drop(&mut self) {
    if let Some(mut p) = self.proc.lock().unwrap().take() {
      let _ = p.child.kill();
    }
  }
}

#[cfg(all(test, windows))]
mod tests {
  use super::*;

  /// a host stand-in: copies input to output × 0.5, like a plugin would
  fn fake_host(seg: &Segment, stop: Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
    let base = seg.mem.ptr() as usize;
    let ch = seg.ch;
    std::thread::spawn(move || {
      let h = unsafe { &*(base as *const SegHeader) };
      h.ready.store(1, Ordering::Release);
      let inr = (base + std::mem::size_of::<SegHeader>()) as *const f32;
      let outr = (base + std::mem::size_of::<SegHeader>() + SEG_CAPACITY * ch * 4) as *mut f32;
      while !stop.load(Ordering::Relaxed) {
        let w = h.in_written.load(Ordering::Acquire);
        let mut d = h.out_written.load(Ordering::Relaxed);
        while d < w {
          let at = (d % SEG_CAPACITY as u64) as usize * ch;
          for c in 0..ch {
            unsafe { *outr.add(at + c) = *inr.add(at + c) * 0.5 };
          }
          d += 1;
        }
        h.out_written.store(d, Ordering::Release);
        std::thread::sleep(Duration::from_micros(200));
      }
    })
  }

  #[test]
  fn a_segment_plays_the_host_output_or_dry_a_fixed_delay_behind() {
    let host = FxHost::new();
    let mem = SegMem::create(r"Local\CueRider-fx-test-seg", seg_bytes(1)).unwrap();
    let mut seg = Segment { id: 0, mem, wake: host.0.wake.clone(), ch: 1, written: 0, delay: 0, margin: 64, fixed: false, autos: [(0, 0); AUTO_SLOTS], n_autos: 0, wet: Arc::new(AtomicU64::new(0)), host: Weak::new() };
    // no host: dry, delayed
    let mut out = Vec::new();
    for b in 0..4 {
      let mut buf: Vec<f32> = (0..256).map(|i| (b * 256 + i) as f32).collect();
      seg.process(&mut buf, 256, 1);
      out.extend(buf);
    }
    assert_eq!(seg.delay, 320);
    assert_eq!(out[320], 0.0);
    assert_eq!(out[321], 1.0);
    assert_eq!(out[1023], 703.0);
    // with a host: its output, same delay (blocks a little apart, as a device's are)
    let stop = Arc::new(AtomicBool::new(false));
    let t = fake_host(&seg, stop.clone());
    let mut got = Vec::new();
    for b in 4..40 {
      let mut buf: Vec<f32> = (0..256).map(|i| (b * 256 + i) as f32).collect();
      seg.process(&mut buf, 256, 1);
      got.extend(buf);
      std::thread::sleep(Duration::from_millis(5));
    }
    stop.store(true, Ordering::Relaxed);
    t.join().unwrap();
    assert!(seg.ready());
    // the last blocks are the host's: half, 320 behind
    let last = got.len() - 1;
    let pos = 40 * 256 - 1;
    assert_eq!(got[last], (pos - 320) as f32 * 0.5);
  }

  #[test]
  fn faded_plugin_values_go_through_the_shared_memory() {
    let host = FxHost::new();
    let mem = SegMem::create(r"Local\CueRider-fx-test-auto", seg_bytes(1)).unwrap();
    let mut seg = Segment { id: 0, mem, wake: host.0.wake.clone(), ch: 1, written: 0, delay: 0, margin: 64, fixed: false, autos: [(0, 0); AUTO_SLOTS], n_autos: 0, wet: Arc::new(AtomicU64::new(0)), host: Weak::new() };
    seg.automate(1, 7, 0.25);
    seg.automate(1, 7, 0.5);
    seg.automate(0, 3, 1.0);
    let a = &seg.header().auto;
    assert_eq!((a[0].sub.load(Ordering::Relaxed), a[0].id.load(Ordering::Relaxed), a[0].seq.load(Ordering::Relaxed)), (1, 7, 2));
    assert_eq!(f64::from_bits(a[0].value.load(Ordering::Relaxed)), 0.5);
    assert_eq!(a[1].id.load(Ordering::Relaxed), 3);
    assert_eq!(std::mem::size_of::<SegHeader>(), 808);
  }

  /// Surge XT Effects, if installed (a third-party plugin): CLAP's standard folder
  fn surge_fx() -> Option<String> {
    let p = std::path::PathBuf::from(std::env::var_os("COMMONPROGRAMFILES")?).join(r"CLAP\Surge Synth Team\Surge XT Effects.clap");
    p.exists().then(|| p.to_string_lossy().into_owned())
  }

  fn clap_spec(id: &str, path: &str, plugin: &str, state: Option<String>, params: &[(&str, f32)]) -> FxSpec {
    FxSpec {
      id: id.into(),
      kind: super::super::FxKind::Clap,
      bypass: false,
      params: params.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
      clap: Some(super::super::ClapRef { path: path.into(), plugin_id: plugin.into(), name: String::new(), state }),
    }
  }

  fn wait_for(events: &Arc<Mutex<Vec<FxEvent>>>, secs: u64, f: impl Fn(&FxEvent) -> bool) -> Option<FxEvent> {
    let t = std::time::Instant::now();
    while t.elapsed() < Duration::from_secs(secs) {
      if let Some(e) = events.lock().unwrap().iter().find(|e| f(e)) {
        return Some(e.clone());
      }
      std::thread::sleep(Duration::from_millis(20));
    }
    None
  }

  /// a third-party plugin through the whole path: found by the scan, made in the host, its
  /// parameters listed, sound through it, a value set, its state saved, and a new instance
  /// made from that state having the value
  #[test]
  fn a_third_party_plugin_works_end_to_end() {
    let _heavy = crate::audio::HEAVY_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(path) = surge_fx() else { return };
    if HOST_EXE.is_empty() {
      return;
    }
    const ID: &str = "org.surge-synth-team.surge-xt-fx";
    let found = FxHost::scan(&[], true).unwrap();
    assert!(found.as_array().unwrap().iter().any(|p| p["id"] == ID), "scan: {found}");

    let host = FxHost::new();
    let events = Arc::new(Mutex::new(Vec::<FxEvent>::new()));
    let ev2 = events.clone();
    host.set_emitter(Box::new(move |e| ev2.lock().unwrap().push(e)));
    let mut seg = host.segment(&[clap_spec("s", &path, ID, None, &[])], 2, 48000, 480, "cue:surge").expect("segment");
    let ready = wait_for(&events, 20, |e| e.kind == "ready").expect("the plugin did not start");
    let params = ready.data["params"].as_array().cloned().unwrap_or_default();
    assert!(!params.is_empty(), "no parameters");
    assert!(seg.ready());
    // sound goes through (blocks a device would ask for)
    let mut energy = 0f32;
    for b in 0..80 {
      let mut buf: Vec<f32> = (0..480).flat_map(|i| { let v = 0.3 * ((b * 480 + i) as f32 * 0.05).sin(); [v, v] }).collect();
      seg.process(&mut buf, 480, 2);
      if b > 40 {
        energy += buf.iter().map(|v| v * v).sum::<f32>();
      }
      std::thread::sleep(Duration::from_millis(5));
    }
    assert!(energy > 0.1, "silence out of the plugin: {energy}");
    // a value set from CueRider (a parameter with a range), then its state saved
    // its wet/dry mix (else a continuous, automatable one)
    let p = params
      .iter()
      .find(|p| p["name"] == "Output Mix")
      .or_else(|| params.iter().find(|p| p["max"].as_f64() > p["min"].as_f64() && p["flags"].as_u64().unwrap_or(0) & (1 | 4 | 8) == 0 && p["flags"].as_u64().unwrap_or(0) & 32 != 0))
      .expect("a continuous parameter");
    let (pid, min, max) = (p["id"].as_u64().unwrap(), p["min"].as_f64().unwrap(), p["max"].as_f64().unwrap());
    let want = min + (max - min) * 0.73;
    // states saved before (a plugin may mark itself changed when it starts) do not count
    std::thread::sleep(Duration::from_millis(1200));
    events.lock().unwrap().clear();
    host.update("cue:surge", &[clap_spec("s", &path, ID, None, &[(&pid.to_string(), want as f32)])]);
    // the value reaches the plugin with the next blocks; its state is saved a moment later
    let t = std::time::Instant::now();
    let mut state = None;
    while t.elapsed() < Duration::from_secs(10) && state.is_none() {
      let mut buf = vec![0f32; 960];
      seg.process(&mut buf, 480, 2);
      std::thread::sleep(Duration::from_millis(10));
      state = events.lock().unwrap().iter().rev().find(|e| e.kind == "state").cloned();
    }
    // the running plugin has the value (asked for its parameters again)
    let segid = seg.id;
    events.lock().unwrap().clear();
    host.0.send(&json!({"op": "info", "seg": segid, "sub": 0})).unwrap();
    let now = wait_for(&events, 5, |e| e.kind == "ready").unwrap();
    let v = now.data["params"].as_array().unwrap().iter().find(|x| x["id"].as_u64() == Some(pid)).unwrap()["value"].as_f64().unwrap();
    assert!((v - want).abs() <= (max - min) * 0.01, "the value did not reach the plugin: {v}");
    let state = state.expect("no state saved after a change");
    let data = state.data["data"].as_str().unwrap().to_string();
    assert!(!data.is_empty());
    drop(seg);
    // a new instance from that state has the value
    events.lock().unwrap().clear();
    let mut seg2 = host.segment(&[clap_spec("s2", &path, ID, Some(data), &[])], 2, 48000, 480, "cue:surge2").expect("segment");
    wait_for(&events, 20, |e| e.kind == "ready" && e.owner == "cue:surge2").expect("the plugin did not start again");
    // some plugins take a state in on their audio thread: a few blocks, then what it says
    for _ in 0..30 {
      let mut buf = vec![0f32; 960];
      seg2.process(&mut buf, 480, 2);
      std::thread::sleep(Duration::from_millis(10));
    }
    let got = host.info("cue:surge2").into_iter().next().map(|(_, v)| v).unwrap();
    let got = got["params"].as_array().unwrap().iter().find(|x| x["id"].as_u64() == Some(pid)).unwrap()["value"].as_f64().unwrap();
    assert!((got - want).abs() <= (max - min) * 0.01, "state did not keep the value: {got} vs {want}");
  }

  /// a plugin's own presets: listed (preset discovery), one loaded (preset-load), its new
  /// state reported back
  #[test]
  fn a_plugins_own_presets_are_listed_and_loaded() {
    let _heavy = crate::audio::HEAVY_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(fx) = surge_fx() else { return };
    let path = fx.replace("Surge XT Effects.clap", "Surge XT.clap");
    if HOST_EXE.is_empty() || !std::path::Path::new(&path).exists() {
      return;
    }
    const ID: &str = "org.surge-synth-team.surge-xt";
    let presets = FxHost::plugin_presets(&path, ID).unwrap();
    let list = presets.as_array().unwrap();
    assert!(list.len() > 10, "{} presets", list.len());
    let host = FxHost::new();
    let events = Arc::new(Mutex::new(Vec::<FxEvent>::new()));
    let ev2 = events.clone();
    host.set_emitter(Box::new(move |e| ev2.lock().unwrap().push(e)));
    let run = [clap_spec("s", &path, ID, None, &[])];
    let mut seg = host.segment(&run, 2, 48000, 480, "cue:presets").expect("segment");
    wait_for(&events, 20, |e| e.kind == "ready").expect("the plugin did not start");
    std::thread::sleep(Duration::from_millis(1200));
    events.lock().unwrap().clear();
    host.load_preset("cue:presets", "s", &run, &list[3]).unwrap();
    let t = std::time::Instant::now();
    let mut state = None;
    while t.elapsed() < Duration::from_secs(10) && state.is_none() {
      let mut buf = vec![0f32; 960];
      seg.process(&mut buf, 480, 2);
      std::thread::sleep(Duration::from_millis(10));
      state = events.lock().unwrap().iter().find(|e| e.kind == "state").cloned();
    }
    assert!(state.is_some(), "no state after loading a preset: {:?}", events.lock().unwrap().iter().map(|e| (&e.kind, &e.data["msg"])).collect::<Vec<_>>());
    assert!(!events.lock().unwrap().iter().any(|e| e.kind == "error"));
  }

  /// the real host with a real CLAP plugin (CueRider Send, built next to the app: it
  /// passes its track through): the sound comes back through the host, delayed
  #[test]
  fn a_clap_plugin_runs_in_the_host() {
    let _heavy = crate::audio::HEAVY_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    if HOST_EXE.is_empty() {
      return;
    }
    let dll = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/daw-plugin/release/cuerider_clap.dll");
    if !dll.exists() {
      return;
    }
    let host = FxHost::new();
    let events = Arc::new(Mutex::new(Vec::<FxEvent>::new()));
    let ev2 = events.clone();
    host.set_emitter(Box::new(move |e| ev2.lock().unwrap().push(e)));
    let spec = FxSpec {
      id: "s1".into(),
      kind: super::super::FxKind::Clap,
      bypass: false,
      params: HashMap::new(),
      clap: Some(super::super::ClapRef { path: dll.to_string_lossy().into(), plugin_id: "org.cuerider.send".into(), name: "Send".into(), state: None }),
    };
    let mut seg = host.segment(&[spec], 2, 48000, 0, "cue:t").expect("segment");
    let t = std::time::Instant::now();
    while !seg.ready() && t.elapsed() < Duration::from_secs(10) {
      std::thread::sleep(Duration::from_millis(10));
    }
    assert!(seg.ready(), "the host did not start the plugin: {:?}", events.lock().unwrap());
    // a ramp, block after block as a device would ask
    let mut out = Vec::new();
    for b in 0..60u64 {
      let mut buf: Vec<f32> = (0..256u64).flat_map(|i| { let v = ((b * 256 + i) % 1000) as f32 / 1000.0; [v, -v] }).collect();
      seg.process(&mut buf, 256, 2);
      out.extend(buf);
      std::thread::sleep(Duration::from_millis(5));
    }
    let d = seg.delay as u64;
    // the last block came through the plugin (passed through), `d` frames late
    let f = 60 * 256 - 1;
    let want = ((f - d) % 1000) as f32 / 1000.0;
    assert!((out[(f * 2) as usize] - want).abs() < 1e-6, "{} vs {want}", out[(f * 2) as usize]);
    assert!((out[(f * 2 + 1) as usize] + want).abs() < 1e-6);
    assert!(events.lock().unwrap().iter().any(|e| e.kind == "ready" && e.slot == "s1"));
    drop(seg);
  }
}
