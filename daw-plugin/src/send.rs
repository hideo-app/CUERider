//! "CueRider Send": put it on a DAW track and CueRider hears that track as an audio input
//! (Settings → Audio → Inputs, "DAW n"), for Mic cues. The track's sound goes on through
//! the plugin unchanged.
//!
//! The plugin writes the track into a named shared memory ring (`TapHeader`, slot n) with
//! its own clock; CueRider reads it at its output rate, a few milliseconds behind, with a
//! tiny speed correction (src-tauri/src/audio/live.rs). The memory is made off the audio
//! thread; the audio thread only copies samples into it.

use std::cell::UnsafeCell;
use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE};

use super::shared::{now_ms, send_name, TapHeader, SLOTS, TAP_CAPACITY, TAP_MAGIC};
use super::*;

static SEND_FEATURES: Shared<[*const c_char; 4]> = Shared([c"audio-effect".as_ptr(), c"utility".as_ptr(), c"stereo".as_ptr(), std::ptr::null()]);

pub(crate) static SEND_DESCRIPTOR: Shared<Descriptor> = Shared(Descriptor {
  version: CLAP_VERSION,
  id: c"org.cuerider.send".as_ptr(),
  name: c"CueRider Send".as_ptr(),
  vendor: c"CueRider".as_ptr(),
  url: c"".as_ptr(),
  manual_url: c"".as_ptr(),
  support_url: c"".as_ptr(),
  plugin_version: c"0.1.0".as_ptr(),
  description: c"Sends this track to CueRider as an audio input (DAW 1…16)".as_ptr(),
  features: SEND_FEATURES.0.as_ptr(),
});

/// a ring this plugin writes (the shared memory stays while CueRider or the plugin holds it)
struct Ring {
  handle: HANDLE,
  view: MEMORY_MAPPED_VIEW_ADDRESS,
}

unsafe impl Send for Ring {}

impl Ring {
  fn size() -> usize {
    std::mem::size_of::<TapHeader>() + TAP_CAPACITY as usize * 2 * 4
  }

  /// slot `n`'s ring, or None if another Send is writing it
  fn claim(slot: u32, rate: u32) -> Option<Ring> {
    unsafe {
      let handle = CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, Self::size() as u32, &HSTRING::from(send_name(slot))).ok()?;
      let existed = GetLastError() == ERROR_ALREADY_EXISTS;
      let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, Self::size());
      if view.Value.is_null() {
        let _ = CloseHandle(handle);
        return None;
      }
      let r = Ring { handle, view };
      let h = r.header();
      // still written lately by someone else: that slot is taken
      if existed && h.magic == TAP_MAGIC && now_ms().saturating_sub(h.heartbeat_ms.load(Ordering::Acquire)) < 500 {
        return None;
      }
      if !(existed && h.magic == TAP_MAGIC && h.capacity == TAP_CAPACITY && h.channels == 2) {
        h.capacity = TAP_CAPACITY;
        h.channels = 2;
      }
      h.rate = rate;
      std::sync::atomic::fence(Ordering::Release);
      h.magic = TAP_MAGIC;
      Some(r)
    }
  }

  #[allow(clippy::mut_from_ref)]
  fn header(&self) -> &mut TapHeader {
    unsafe { &mut *(self.view.Value as *mut TapHeader) }
  }

  fn ptr(&self) -> *mut c_void {
    self.view.Value
  }

  fn set_name(&self, name: &str) {
    let n = &mut self.header().name;
    let mut i = 0;
    for c in name.encode_utf16().take(n.len() - 1) {
      n[i] = c;
      i += 1;
    }
    n[i..].fill(0);
  }
}

impl Drop for Ring {
  fn drop(&mut self) {
    unsafe {
      let _ = UnmapViewOfFile(self.view);
      let _ = CloseHandle(self.handle);
    }
  }
}

/// the slot: chosen on any thread, claimed by the instance's own thread
struct Slot {
  /// "Slot" parameter: 0 off, n = DAW n
  param: AtomicU32,
  /// the DAW's sample rate
  rate: AtomicU32,
  /// another Send has this slot
  taken: AtomicBool,
  /// the track's name (from the host)
  name: Mutex<String>,
  /// the claimed ring (null = none); swapped-out rings stay mapped a while
  ring: AtomicPtr<c_void>,
  stop: AtomicBool,
}

pub(crate) struct SendInstance {
  clap: Plugin,
  host: *const Host,
  slot: Arc<Slot>,
  claimer: Option<thread::JoinHandle<()>>,
  /// interleaving buffer (audio thread)
  buf: UnsafeCell<Vec<f32>>,
}

pub(crate) unsafe fn create(host: *const Host) -> *const Plugin {
  let slot = Arc::new(Slot { param: AtomicU32::new(1), rate: AtomicU32::new(48000), taken: AtomicBool::new(false), name: Mutex::new(String::new()), ring: AtomicPtr::new(std::ptr::null_mut()), stop: AtomicBool::new(false) });
  let s = slot.clone();
  let claimer = thread::Builder::new().name("cuerider-clap-send".into()).spawn(move || claimer(s)).ok();
  let inst = Box::into_raw(Box::new(SendInstance {
    clap: Plugin {
      desc: &SEND_DESCRIPTOR.0,
      plugin_data: std::ptr::null_mut(),
      init: send_init,
      destroy: send_destroy,
      activate: send_activate,
      deactivate: send_noop,
      start_processing: send_true,
      stop_processing: send_noop,
      reset: send_noop,
      process: send_process,
      get_extension: send_extension,
      on_main_thread: send_noop,
    },
    host,
    slot,
    claimer,
    buf: UnsafeCell::new(Vec::new()),
  }));
  (*inst).clap.plugin_data = inst as *mut c_void;
  &(*inst).clap
}

unsafe fn inst<'a>(p: *const Plugin) -> &'a SendInstance {
  &*((*p).plugin_data as *const SendInstance)
}

/// keeps the chosen slot's ring claimed, its rate and track name up to date
fn claimer(s: Arc<Slot>) {
  let mut open: Option<(u32, u32, Ring)> = None;
  let mut retired: Vec<(Instant, Ring)> = Vec::new();
  let mut last_try = Instant::now() - Duration::from_secs(5);
  let mut named = String::new();
  while !s.stop.load(Ordering::Relaxed) {
    let want = s.param.load(Ordering::Acquire).min(SLOTS);
    let rate = s.rate.load(Ordering::Acquire);
    let wrong = open.as_ref().is_some_and(|(slot, r, _)| *slot != want || *r != rate);
    if wrong || (open.is_none() && want > 0 && last_try.elapsed() > Duration::from_secs(1)) {
      s.ring.store(std::ptr::null_mut(), Ordering::Release);
      if let Some((_, _, r)) = open.take() {
        retired.push((Instant::now(), r));
      }
      named.clear();
      if want > 0 {
        last_try = Instant::now();
        match Ring::claim(want, rate) {
          Some(r) => {
            s.ring.store(r.ptr(), Ordering::Release);
            s.taken.store(false, Ordering::Release);
            open = Some((want, rate, r));
          }
          None => s.taken.store(true, Ordering::Release),
        }
      } else {
        s.taken.store(false, Ordering::Release);
      }
    }
    if let Some((_, _, r)) = &open {
      let name = s.name.lock().unwrap().clone();
      if name != named {
        r.set_name(&name);
        named = name;
      }
    }
    retired.retain(|(t, _)| t.elapsed() < Duration::from_secs(2));
    thread::sleep(Duration::from_millis(100));
  }
  s.ring.store(std::ptr::null_mut(), Ordering::Release);
}

// ------------------------------------------------------------------ track name (clap.track-info)

#[repr(C)]
struct TrackInfo {
  flags: u64,
  name: [c_char; 256],
  color: [u8; 4],
  audio_channel_count: i32,
  audio_port_type: *const c_char,
}

#[repr(C)]
struct HostTrackInfo {
  get: unsafe extern "C" fn(*const Host, *mut TrackInfo) -> bool,
}

#[repr(C)]
struct PluginTrackInfo {
  changed: unsafe extern "C" fn(*const Plugin),
}

const TRACK_INFO_HAS_TRACK_NAME: u64 = 1;

/// the host's track name (main thread)
unsafe fn read_track_name(i: &SendInstance) {
  if i.host.is_null() {
    return;
  }
  let host = &*i.host;
  let mut ext = (host.get_extension)(i.host, c"clap.track-info".as_ptr()) as *const HostTrackInfo;
  if ext.is_null() {
    ext = (host.get_extension)(i.host, c"clap.track-info.draft/1".as_ptr()) as *const HostTrackInfo;
  }
  if ext.is_null() {
    return;
  }
  let mut info: TrackInfo = std::mem::zeroed();
  if ((*ext).get)(i.host, &mut info) && info.flags & TRACK_INFO_HAS_TRACK_NAME != 0 {
    let name = CStr::from_ptr(info.name.as_ptr()).to_string_lossy().into_owned();
    *i.slot.name.lock().unwrap() = name;
  }
}

unsafe extern "C" fn track_info_changed(p: *const Plugin) {
  read_track_name(inst(p));
}

// ------------------------------------------------------------------ plugin

unsafe extern "C" fn send_init(p: *const Plugin) -> bool {
  read_track_name(inst(p));
  true
}

unsafe extern "C" fn send_destroy(p: *const Plugin) {
  let mut b = Box::from_raw((*p).plugin_data as *mut SendInstance);
  b.slot.stop.store(true, Ordering::Relaxed);
  if let Some(t) = b.claimer.take() {
    let _ = t.join();
  }
}

unsafe extern "C" fn send_activate(p: *const Plugin, rate: f64, _min: u32, max: u32) -> bool {
  let i = inst(p);
  i.slot.rate.store(rate.round().max(1.0) as u32, Ordering::Release);
  *i.buf.get() = vec![0.0; max.max(16) as usize * 2];
  true
}
unsafe extern "C" fn send_noop(_: *const Plugin) {}
unsafe extern "C" fn send_true(_: *const Plugin) -> bool {
  true
}

unsafe fn read_slot_events(i: &SendInstance, events: *const InputEvents) {
  if events.is_null() {
    return;
  }
  for k in 0..((*events).size)(events) {
    let e = ((*events).get)(events, k);
    if e.is_null() || (*e).space_id != CLAP_CORE_EVENT_SPACE_ID || (*e).kind != CLAP_EVENT_PARAM_VALUE {
      continue;
    }
    let pv = &*(e as *const EventParamValue);
    if pv.param_id == 0 {
      i.slot.param.store(pv.value.round().clamp(0.0, SLOTS as f64) as u32, Ordering::Release);
    }
  }
}

/// the track's channels `ch` of an audio buffer (mono repeats channel 0)
unsafe fn channel<'a>(b: &AudioBuffer, ch: usize, n: usize) -> Option<&'a mut [f32]> {
  if b.data32.is_null() || b.channel_count == 0 {
    return None;
  }
  let c = ch.min(b.channel_count as usize - 1);
  let p = *b.data32.add(c);
  (!p.is_null()).then(|| std::slice::from_raw_parts_mut(p, n))
}

unsafe extern "C" fn send_process(p: *const Plugin, pr: *const Process) -> i32 {
  let i = inst(p);
  let pr = &*pr;
  read_slot_events(i, pr.in_events);
  let n = pr.frames_count as usize;
  if pr.audio_inputs_count == 0 || pr.audio_inputs.is_null() {
    return CLAP_PROCESS_CONTINUE;
  }
  let input = &*pr.audio_inputs;
  let (Some(il), Some(ir)) = (channel(input, 0, n), channel(input, 1, n)) else { return CLAP_PROCESS_CONTINUE };
  // the track goes on unchanged
  if pr.audio_outputs_count > 0 && !pr.audio_outputs.is_null() {
    let out = &*pr.audio_outputs;
    for (ch, src) in [&*il, &*ir].into_iter().enumerate() {
      if let Some(dst) = channel(out, ch, n) {
        if dst.as_ptr() != src.as_ptr() {
          dst.copy_from_slice(src);
        }
      }
    }
  }
  let ring = i.slot.ring.load(Ordering::Acquire);
  if ring.is_null() {
    return CLAP_PROCESS_CONTINUE;
  }
  let h = &*(ring as *const TapHeader);
  let data = (ring as *mut u8).add(std::mem::size_of::<TapHeader>()) as *mut f32;
  let cap = h.capacity as u64;
  let mut pos = h.written.load(Ordering::Relaxed);
  for k in 0..n {
    let at = ((pos % cap) * 2) as usize;
    *data.add(at) = il[k];
    *data.add(at + 1) = ir[k];
    pos += 1;
  }
  h.written.store(pos, Ordering::Release);
  h.heartbeat_ms.store(now_ms(), Ordering::Release);
  CLAP_PROCESS_CONTINUE
}

// ------------------------------------------------------------------ extensions

static SEND_PORTS: Shared<AudioPorts> = Shared(AudioPorts { count: send_ports_count, get: send_ports_get });
static SEND_PARAMS: Shared<Params> =
  Shared(Params { count: send_params_count, get_info: send_params_info, get_value: send_params_value, value_to_text: send_params_to_text, text_to_value: send_params_from_text, flush: send_params_flush });
static SEND_STATE: Shared<State> = Shared(State { save: send_state_save, load: send_state_load });
static SEND_TRACK_INFO: Shared<PluginTrackInfo> = Shared(PluginTrackInfo { changed: track_info_changed });

unsafe extern "C" fn send_extension(_: *const Plugin, id: *const c_char) -> *const c_void {
  if id.is_null() {
    return std::ptr::null();
  }
  match CStr::from_ptr(id).to_bytes() {
    b"clap.audio-ports" => &SEND_PORTS.0 as *const AudioPorts as *const c_void,
    b"clap.params" => &SEND_PARAMS.0 as *const Params as *const c_void,
    b"clap.state" => &SEND_STATE.0 as *const State as *const c_void,
    b"clap.track-info" | b"clap.track-info.draft/1" => &SEND_TRACK_INFO.0 as *const PluginTrackInfo as *const c_void,
    _ => std::ptr::null(),
  }
}

/// one stereo input and one stereo output, processed in place (the track passes through)
unsafe extern "C" fn send_ports_count(_: *const Plugin, _is_input: bool) -> u32 {
  1
}
unsafe extern "C" fn send_ports_get(_: *const Plugin, index: u32, is_input: bool, info: *mut AudioPortInfo) -> bool {
  if index != 0 {
    return false;
  }
  let info = &mut *info;
  info.id = 0;
  put(&mut info.name, if is_input { "In" } else { "Out" });
  info.flags = CLAP_AUDIO_PORT_IS_MAIN;
  info.channel_count = 2;
  info.port_type = c"stereo".as_ptr();
  info.in_place_pair = 0;
  true
}

unsafe extern "C" fn send_params_count(_: *const Plugin) -> u32 {
  1
}
unsafe extern "C" fn send_params_info(_: *const Plugin, index: u32, info: *mut ParamInfo) -> bool {
  if index != 0 {
    return false;
  }
  let info = &mut *info;
  info.id = 0;
  info.flags = CLAP_PARAM_IS_STEPPED | CLAP_PARAM_IS_ENUM;
  info.cookie = std::ptr::null_mut();
  put(&mut info.name, "Slot");
  put(&mut info.module, "");
  info.min_value = 0.0;
  info.max_value = SLOTS as f64;
  info.default_value = 1.0;
  true
}
unsafe extern "C" fn send_params_value(p: *const Plugin, id: u32, out: *mut f64) -> bool {
  if id != 0 {
    return false;
  }
  *out = inst(p).slot.param.load(Ordering::Acquire) as f64;
  true
}
unsafe extern "C" fn send_params_to_text(p: *const Plugin, id: u32, value: f64, buf: *mut c_char, cap: u32) -> bool {
  if id != 0 || buf.is_null() || cap == 0 {
    return false;
  }
  let k = value.round().max(0.0) as u32;
  let taken = !p.is_null() && k == inst(p).slot.param.load(Ordering::Acquire) && inst(p).slot.taken.load(Ordering::Acquire);
  let text = match (k, taken) {
    (0, _) => "Off".to_string(),
    (k, true) => format!("DAW {k} (in use)"),
    (k, false) => format!("DAW {k}"),
  };
  put(std::slice::from_raw_parts_mut(buf, cap as usize), &text);
  true
}
unsafe extern "C" fn send_params_from_text(_: *const Plugin, id: u32, text: *const c_char, out: *mut f64) -> bool {
  if id != 0 || text.is_null() {
    return false;
  }
  let t = CStr::from_ptr(text).to_string_lossy().to_lowercase();
  let t = t.trim().trim_start_matches("daw").trim();
  if t == "off" {
    *out = 0.0;
    return true;
  }
  match t.parse::<u32>() {
    Ok(n) if n <= SLOTS => {
      *out = n as f64;
      true
    }
    _ => false,
  }
}
unsafe extern "C" fn send_params_flush(p: *const Plugin, events: *const InputEvents, _out: *const c_void) {
  read_slot_events(inst(p), events);
}

unsafe extern "C" fn send_state_save(p: *const Plugin, s: *const OStream) -> bool {
  let data = [b'C', b'R', b'S', b'1', inst(p).slot.param.load(Ordering::Acquire) as u8];
  ((*s).write)(s, data.as_ptr() as *const c_void, data.len() as u64) == data.len() as i64
}
unsafe extern "C" fn send_state_load(p: *const Plugin, s: *const IStream) -> bool {
  let mut data = [0u8; 5];
  let mut got = 0usize;
  while got < data.len() {
    let r = ((*s).read)(s, data[got..].as_mut_ptr() as *mut c_void, (data.len() - got) as u64);
    if r <= 0 {
      break;
    }
    got += r as usize;
  }
  if got < 5 || &data[..4] != b"CRS1" {
    return false;
  }
  inst(p).slot.param.store((data[4] as u32).min(SLOTS), Ordering::Release);
  true
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::shared::View;

  unsafe extern "C" fn no_events(_: *const InputEvents) -> u32 {
    0
  }
  unsafe extern "C" fn no_event(_: *const InputEvents, _: u32) -> *const EventHeader {
    std::ptr::null()
  }

  /// the track passes through, and lands in its slot's ring (what CueRider reads)
  #[test]
  fn sends_the_track_and_passes_it_on() {
    unsafe {
      let p = factory_create(&FACTORY.0, std::ptr::null(), c"org.cuerider.send".as_ptr());
      assert!(!p.is_null());
      let slot = 9;
      inst(p).slot.param.store(slot, Ordering::Release);
      assert!(send_activate(p, 44100.0, 32, 256));
      // the claimer makes the ring
      thread::sleep(Duration::from_millis(400));
      let (mut il, mut ir) = (vec![0.25f32; 256], vec![-0.5f32; 256]);
      let (mut ol, mut or) = (vec![0f32; 256], vec![0f32; 256]);
      let mut ins = [il.as_mut_ptr(), ir.as_mut_ptr()];
      let mut outs = [ol.as_mut_ptr(), or.as_mut_ptr()];
      let input = AudioBuffer { data32: ins.as_mut_ptr(), data64: std::ptr::null_mut(), channel_count: 2, latency: 0, constant_mask: 0 };
      let mut output = AudioBuffer { data32: outs.as_mut_ptr(), data64: std::ptr::null_mut(), channel_count: 2, latency: 0, constant_mask: 0 };
      let events = InputEvents { ctx: std::ptr::null_mut(), size: no_events, get: no_event };
      let pr = Process {
        steady_time: 0,
        frames_count: 256,
        transport: std::ptr::null(),
        audio_inputs: &input,
        audio_outputs: &mut output,
        audio_inputs_count: 1,
        audio_outputs_count: 1,
        in_events: &events,
        out_events: std::ptr::null(),
      };
      for _ in 0..4 {
        send_process(p, &pr);
      }
      assert_eq!((ol[10], or[10]), (0.25, -0.5));
      let v = View::open(&send_name(slot)).expect("ring made");
      let h = &*(v.ptr() as *const TapHeader);
      assert_eq!((h.magic, h.rate, h.channels), (TAP_MAGIC, 44100, 2));
      assert_eq!(h.written.load(Ordering::Acquire), 1024);
      let data = (v.ptr() as *const u8).add(std::mem::size_of::<TapHeader>()) as *const f32;
      assert_eq!((*data.add(100), *data.add(101)), (0.25, -0.5));
      // a second Send on the same slot finds it taken
      let q = factory_create(&FACTORY.0, std::ptr::null(), c"org.cuerider.send".as_ptr());
      inst(q).slot.param.store(slot, Ordering::Release);
      assert!(send_activate(q, 44100.0, 32, 256));
      thread::sleep(Duration::from_millis(300));
      assert!(inst(q).slot.taken.load(Ordering::Acquire));
      send_destroy(q);
      send_destroy(p);
    }
  }
}
