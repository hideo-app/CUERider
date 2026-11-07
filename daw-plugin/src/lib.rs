//! CueRider CLAP plugin: put it on a DAW track (REAPER…) and it plays a CueRider audio bus
//! whose device is "Plugin DAW". The sound comes through shared memory (no network, no
//! driver): CueRider's engine writes 48 kHz stereo into a ring, the plugin reads it at the
//! DAW's rate with a few milliseconds of margin, and keeps the two clocks together with a
//! tiny, inaudible speed correction.
//!
//! The same file has "CueRider Send" (send.rs): the other way, a track into CueRider as
//! an audio input.
//!
//! Plain CLAP 1.x ABI written out by hand (no SDK needed to build).

mod reader;
mod send;
mod shared;

use std::cell::UnsafeCell;
use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use reader::Reader;
use shared::View;

// ------------------------------------------------------------------ CLAP ABI

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ClapVersion {
  major: u32,
  minor: u32,
  revision: u32,
}
const CLAP_VERSION: ClapVersion = ClapVersion { major: 1, minor: 2, revision: 2 };

#[repr(C)]
pub struct PluginEntry {
  version: ClapVersion,
  init: unsafe extern "C" fn(*const c_char) -> bool,
  deinit: unsafe extern "C" fn(),
  get_factory: unsafe extern "C" fn(*const c_char) -> *const c_void,
}

#[repr(C)]
struct PluginFactory {
  get_plugin_count: unsafe extern "C" fn(*const PluginFactory) -> u32,
  get_plugin_descriptor: unsafe extern "C" fn(*const PluginFactory, u32) -> *const Descriptor,
  create_plugin: unsafe extern "C" fn(*const PluginFactory, *const Host, *const c_char) -> *const Plugin,
}

#[repr(C)]
struct Descriptor {
  version: ClapVersion,
  id: *const c_char,
  name: *const c_char,
  vendor: *const c_char,
  url: *const c_char,
  manual_url: *const c_char,
  support_url: *const c_char,
  plugin_version: *const c_char,
  description: *const c_char,
  features: *const *const c_char,
}

#[repr(C)]
struct Host {
  version: ClapVersion,
  host_data: *mut c_void,
  name: *const c_char,
  vendor: *const c_char,
  url: *const c_char,
  version_str: *const c_char,
  get_extension: unsafe extern "C" fn(*const Host, *const c_char) -> *const c_void,
  request_restart: unsafe extern "C" fn(*const Host),
  request_process: unsafe extern "C" fn(*const Host),
  request_callback: unsafe extern "C" fn(*const Host),
}

#[repr(C)]
struct Plugin {
  desc: *const Descriptor,
  plugin_data: *mut c_void,
  init: unsafe extern "C" fn(*const Plugin) -> bool,
  destroy: unsafe extern "C" fn(*const Plugin),
  activate: unsafe extern "C" fn(*const Plugin, f64, u32, u32) -> bool,
  deactivate: unsafe extern "C" fn(*const Plugin),
  start_processing: unsafe extern "C" fn(*const Plugin) -> bool,
  stop_processing: unsafe extern "C" fn(*const Plugin),
  reset: unsafe extern "C" fn(*const Plugin),
  process: unsafe extern "C" fn(*const Plugin, *const Process) -> i32,
  get_extension: unsafe extern "C" fn(*const Plugin, *const c_char) -> *const c_void,
  on_main_thread: unsafe extern "C" fn(*const Plugin),
}

#[repr(C)]
struct AudioBuffer {
  data32: *mut *mut f32,
  data64: *mut *mut f64,
  channel_count: u32,
  latency: u32,
  constant_mask: u64,
}

#[repr(C)]
struct Process {
  steady_time: i64,
  frames_count: u32,
  transport: *const c_void,
  audio_inputs: *const AudioBuffer,
  audio_outputs: *mut AudioBuffer,
  audio_inputs_count: u32,
  audio_outputs_count: u32,
  in_events: *const InputEvents,
  out_events: *const c_void,
}

#[repr(C)]
struct InputEvents {
  ctx: *mut c_void,
  size: unsafe extern "C" fn(*const InputEvents) -> u32,
  get: unsafe extern "C" fn(*const InputEvents, u32) -> *const EventHeader,
}

#[repr(C)]
struct EventHeader {
  size: u32,
  time: u32,
  space_id: u16,
  kind: u16,
  flags: u32,
}

#[repr(C)]
struct EventParamValue {
  header: EventHeader,
  param_id: u32,
  cookie: *mut c_void,
  note_id: i32,
  port_index: i16,
  channel: i16,
  key: i16,
  value: f64,
}

#[repr(C)]
struct AudioPortInfo {
  id: u32,
  name: [c_char; 256],
  flags: u32,
  channel_count: u32,
  port_type: *const c_char,
  in_place_pair: u32,
}

#[repr(C)]
struct AudioPorts {
  count: unsafe extern "C" fn(*const Plugin, bool) -> u32,
  get: unsafe extern "C" fn(*const Plugin, u32, bool, *mut AudioPortInfo) -> bool,
}

#[repr(C)]
struct ParamInfo {
  id: u32,
  flags: u32,
  cookie: *mut c_void,
  name: [c_char; 256],
  module: [c_char; 1024],
  min_value: f64,
  max_value: f64,
  default_value: f64,
}

#[repr(C)]
struct Params {
  count: unsafe extern "C" fn(*const Plugin) -> u32,
  get_info: unsafe extern "C" fn(*const Plugin, u32, *mut ParamInfo) -> bool,
  get_value: unsafe extern "C" fn(*const Plugin, u32, *mut f64) -> bool,
  value_to_text: unsafe extern "C" fn(*const Plugin, u32, f64, *mut c_char, u32) -> bool,
  text_to_value: unsafe extern "C" fn(*const Plugin, u32, *const c_char, *mut f64) -> bool,
  flush: unsafe extern "C" fn(*const Plugin, *const InputEvents, *const c_void),
}

#[repr(C)]
struct OStream {
  ctx: *mut c_void,
  write: unsafe extern "C" fn(*const OStream, *const c_void, u64) -> i64,
}

#[repr(C)]
struct IStream {
  ctx: *mut c_void,
  read: unsafe extern "C" fn(*const IStream, *mut c_void, u64) -> i64,
}

#[repr(C)]
struct State {
  save: unsafe extern "C" fn(*const Plugin, *const OStream) -> bool,
  load: unsafe extern "C" fn(*const Plugin, *const IStream) -> bool,
}

const CLAP_PROCESS_CONTINUE: i32 = 1;
const CLAP_AUDIO_PORT_IS_MAIN: u32 = 1;
const CLAP_INVALID_ID: u32 = u32::MAX;
const CLAP_PARAM_IS_STEPPED: u32 = 1 << 0;
const CLAP_PARAM_IS_ENUM: u32 = 1 << 16;
const CLAP_CORE_EVENT_SPACE_ID: u16 = 0;
const CLAP_EVENT_PARAM_VALUE: u16 = 5;

/// statics holding C pointers
struct Shared<T>(T);
unsafe impl<T> Sync for Shared<T> {}

static FEATURES: Shared<[*const c_char; 4]> = Shared([c"audio-effect".as_ptr(), c"utility".as_ptr(), c"stereo".as_ptr(), std::ptr::null()]);

static DESCRIPTOR: Shared<Descriptor> = Shared(Descriptor {
  version: CLAP_VERSION,
  id: c"org.cuerider.bus".as_ptr(),
  name: c"CueRider Bus".as_ptr(),
  vendor: c"CueRider".as_ptr(),
  url: c"".as_ptr(),
  manual_url: c"".as_ptr(),
  support_url: c"".as_ptr(),
  plugin_version: c"0.1.0".as_ptr(),
  description: c"Plays a CueRider audio bus (device \"Plugin DAW\") on this track".as_ptr(),
  features: FEATURES.0.as_ptr(),
});

static FACTORY: Shared<PluginFactory> = Shared(PluginFactory { get_plugin_count: factory_count, get_plugin_descriptor: factory_descriptor, create_plugin: factory_create });

#[no_mangle]
#[used]
pub static clap_entry: PluginEntry = PluginEntry { version: CLAP_VERSION, init: entry_init, deinit: entry_deinit, get_factory: entry_get_factory };

unsafe extern "C" fn entry_init(_path: *const c_char) -> bool {
  true
}
unsafe extern "C" fn entry_deinit() {}
unsafe extern "C" fn entry_get_factory(id: *const c_char) -> *const c_void {
  if !id.is_null() && CStr::from_ptr(id) == c"clap.plugin-factory" {
    &FACTORY.0 as *const PluginFactory as *const c_void
  } else {
    std::ptr::null()
  }
}

unsafe extern "C" fn factory_count(_: *const PluginFactory) -> u32 {
  2
}
unsafe extern "C" fn factory_descriptor(_: *const PluginFactory, index: u32) -> *const Descriptor {
  match index {
    0 => &DESCRIPTOR.0,
    1 => &send::SEND_DESCRIPTOR.0,
    _ => std::ptr::null(),
  }
}
unsafe extern "C" fn factory_create(_: *const PluginFactory, host: *const Host, id: *const c_char) -> *const Plugin {
  if !id.is_null() && CStr::from_ptr(id) == c"org.cuerider.send" {
    return send::create(host);
  }
  if id.is_null() || CStr::from_ptr(id) != c"org.cuerider.bus" {
    return std::ptr::null();
  }
  let inst = Box::new(Instance::new());
  let inst = Box::into_raw(inst);
  (*inst).clap.plugin_data = inst as *mut c_void;
  &(*inst).clap
}

// ------------------------------------------------------------------ instance

/// which bus: chosen on any thread, opened by the instance's own thread
struct Choice {
  /// bus id ('' = none)
  bus: Mutex<String>,
  /// "Bus" parameter: 0 none, n = the n-th bus of CueRider's list when it was picked
  param: AtomicU32,
  /// a parameter change the opener thread has to turn into a bus id
  pending: AtomicU32,
  /// the open ring of the bus (null = none); the opener keeps views alive a while after a swap
  ring: AtomicPtr<c_void>,
  stop: AtomicBool,
}

struct Instance {
  clap: Plugin,
  choice: Arc<Choice>,
  opener: Option<thread::JoinHandle<()>>,
  /// audio-thread state
  reader: UnsafeCell<Reader>,
}

const NO_CHANGE: u32 = u32::MAX;

impl Instance {
  fn new() -> Instance {
    let choice = Arc::new(Choice { bus: Mutex::new(String::new()), param: AtomicU32::new(0), pending: AtomicU32::new(NO_CHANGE), ring: AtomicPtr::new(std::ptr::null_mut()), stop: AtomicBool::new(false) });
    let c = choice.clone();
    let opener = thread::Builder::new().name("cuerider-clap".into()).spawn(move || opener(c)).ok();
    Instance {
      clap: Plugin {
        desc: &DESCRIPTOR.0,
        plugin_data: std::ptr::null_mut(),
        init: plugin_init,
        destroy: plugin_destroy,
        activate: plugin_activate,
        deactivate: plugin_deactivate,
        start_processing: plugin_start,
        stop_processing: plugin_stop,
        reset: plugin_reset,
        process: plugin_process,
        get_extension: plugin_extension,
        on_main_thread: plugin_main_thread,
      },
      choice,
      opener,
      reader: UnsafeCell::new(Reader::new(48000.0)),
    }
  }
}

unsafe fn inst<'a>(p: *const Plugin) -> &'a Instance {
  &*((*p).plugin_data as *const Instance)
}

/// keeps the chosen bus's ring open (opening shared memory is not for the audio thread)
fn opener(c: Arc<Choice>) {
  let mut open: Option<(String, View)> = None;
  // views swapped out, unmapped once the audio thread cannot be using them any more
  let mut retired: Vec<(Instant, View)> = Vec::new();
  let mut last_try = Instant::now() - Duration::from_secs(5);
  while !c.stop.load(Ordering::Relaxed) {
    let p = c.pending.swap(NO_CHANGE, Ordering::AcqRel);
    if p != NO_CHANGE {
      let id = if p == 0 { String::new() } else { shared::buses().get(p as usize - 1).map(|b| b.0.clone()).unwrap_or_default() };
      *c.bus.lock().unwrap() = id;
      c.param.store(p, Ordering::Release);
    }
    let want = c.bus.lock().unwrap().clone();
    // the parameter follows the list (a bus picked by id, from a saved project)
    if p == NO_CHANGE && !want.is_empty() {
      if let Some(i) = shared::buses().iter().position(|b| b.0 == want) {
        c.param.store(i as u32 + 1, Ordering::Release);
      }
    }
    let stale = open.as_ref().is_some_and(|(id, v)| {
      let h = unsafe { &*(v.ptr() as *const shared::AudioHeader) };
      *id != want || h.magic != shared::AUDIO_MAGIC
    });
    if stale || (open.is_none() && !want.is_empty() && last_try.elapsed() > Duration::from_secs(1)) {
      c.ring.store(std::ptr::null_mut(), Ordering::Release);
      if let Some((_, v)) = open.take() {
        retired.push((Instant::now(), v));
      }
      if !want.is_empty() {
        last_try = Instant::now();
        if let Some(v) = View::open(&shared::audio_name(&want)) {
          c.ring.store(v.ptr() as *mut c_void, Ordering::Release);
          open = Some((want, v));
        }
      }
    }
    retired.retain(|(t, _)| t.elapsed() < Duration::from_secs(2));
    thread::sleep(Duration::from_millis(100));
  }
  c.ring.store(std::ptr::null_mut(), Ordering::Release);
}

unsafe extern "C" fn plugin_init(_: *const Plugin) -> bool {
  true
}

unsafe extern "C" fn plugin_destroy(p: *const Plugin) {
  let mut b = Box::from_raw((*p).plugin_data as *mut Instance);
  b.choice.stop.store(true, Ordering::Relaxed);
  if let Some(t) = b.opener.take() {
    let _ = t.join();
  }
}

unsafe extern "C" fn plugin_activate(p: *const Plugin, rate: f64, _min: u32, max: u32) -> bool {
  *inst(p).reader.get() = Reader::new(rate);
  (*inst(p).reader.get()).set_block(max);
  true
}
unsafe extern "C" fn plugin_deactivate(_: *const Plugin) {}
unsafe extern "C" fn plugin_start(_: *const Plugin) -> bool {
  true
}
unsafe extern "C" fn plugin_stop(_: *const Plugin) {}
unsafe extern "C" fn plugin_reset(p: *const Plugin) {
  (*inst(p).reader.get()).resync();
}
unsafe extern "C" fn plugin_main_thread(_: *const Plugin) {}

/// "Bus" parameter changes from the host
unsafe fn read_events(i: &Instance, events: *const InputEvents) {
  if events.is_null() {
    return;
  }
  let n = ((*events).size)(events);
  for k in 0..n {
    let e = ((*events).get)(events, k);
    if e.is_null() || (*e).space_id != CLAP_CORE_EVENT_SPACE_ID || (*e).kind != CLAP_EVENT_PARAM_VALUE {
      continue;
    }
    let pv = &*(e as *const EventParamValue);
    if pv.param_id == 0 {
      let v = pv.value.round().clamp(0.0, shared::MAX_BUSES as f64) as u32;
      i.choice.param.store(v, Ordering::Release);
      i.choice.pending.store(v, Ordering::Release);
    }
  }
}

unsafe extern "C" fn plugin_process(p: *const Plugin, pr: *const Process) -> i32 {
  let i = inst(p);
  let pr = &*pr;
  read_events(i, pr.in_events);
  if pr.audio_outputs_count == 0 || pr.audio_outputs.is_null() {
    return CLAP_PROCESS_CONTINUE;
  }
  let out = &*pr.audio_outputs;
  let n = pr.frames_count as usize;
  if out.data32.is_null() || out.channel_count == 0 {
    return CLAP_PROCESS_CONTINUE;
  }
  let l = std::slice::from_raw_parts_mut(*out.data32, n);
  let r = if out.channel_count > 1 { std::slice::from_raw_parts_mut(*out.data32.add(1), n) } else { std::slice::from_raw_parts_mut(*out.data32, n) };
  let ring = i.choice.ring.load(Ordering::Acquire);
  (*i.reader.get()).render(ring as *const u8, l, r);
  CLAP_PROCESS_CONTINUE
}

// ------------------------------------------------------------------ extensions

static AUDIO_PORTS: Shared<AudioPorts> = Shared(AudioPorts { count: ports_count, get: ports_get });
static PARAMS: Shared<Params> = Shared(Params { count: params_count, get_info: params_info, get_value: params_value, value_to_text: params_to_text, text_to_value: params_from_text, flush: params_flush });
static STATE: Shared<State> = Shared(State { save: state_save, load: state_load });

unsafe extern "C" fn plugin_extension(_: *const Plugin, id: *const c_char) -> *const c_void {
  if id.is_null() {
    return std::ptr::null();
  }
  match CStr::from_ptr(id).to_bytes() {
    b"clap.audio-ports" => &AUDIO_PORTS.0 as *const AudioPorts as *const c_void,
    b"clap.params" => &PARAMS.0 as *const Params as *const c_void,
    b"clap.state" => &STATE.0 as *const State as *const c_void,
    _ => std::ptr::null(),
  }
}

fn put(dst: &mut [c_char], s: &str) {
  let n = s.len().min(dst.len() - 1);
  for (d, b) in dst.iter_mut().zip(s.as_bytes()[..n].iter()) {
    *d = *b as c_char;
  }
  dst[n] = 0;
}

/// one stereo input (passed by, ignored) and one stereo output
unsafe extern "C" fn ports_count(_: *const Plugin, _is_input: bool) -> u32 {
  1
}
unsafe extern "C" fn ports_get(_: *const Plugin, index: u32, is_input: bool, info: *mut AudioPortInfo) -> bool {
  if index != 0 {
    return false;
  }
  let info = &mut *info;
  info.id = 0;
  put(&mut info.name, if is_input { "In" } else { "CueRider" });
  info.flags = CLAP_AUDIO_PORT_IS_MAIN;
  info.channel_count = 2;
  info.port_type = c"stereo".as_ptr();
  info.in_place_pair = CLAP_INVALID_ID;
  true
}

unsafe extern "C" fn params_count(_: *const Plugin) -> u32 {
  1
}
unsafe extern "C" fn params_info(_: *const Plugin, index: u32, info: *mut ParamInfo) -> bool {
  if index != 0 {
    return false;
  }
  let info = &mut *info;
  info.id = 0;
  info.flags = CLAP_PARAM_IS_STEPPED | CLAP_PARAM_IS_ENUM;
  info.cookie = std::ptr::null_mut();
  put(&mut info.name, "Bus");
  put(&mut info.module, "");
  info.min_value = 0.0;
  info.max_value = shared::MAX_BUSES as f64;
  info.default_value = 0.0;
  true
}
unsafe extern "C" fn params_value(p: *const Plugin, id: u32, out: *mut f64) -> bool {
  if id != 0 {
    return false;
  }
  *out = inst(p).choice.param.load(Ordering::Acquire) as f64;
  true
}
unsafe extern "C" fn params_to_text(_: *const Plugin, id: u32, value: f64, buf: *mut c_char, cap: u32) -> bool {
  if id != 0 || buf.is_null() || cap == 0 {
    return false;
  }
  let k = value.round().max(0.0) as usize;
  let text = if k == 0 {
    "—".to_string()
  } else {
    shared::buses().get(k - 1).map(|(id, name)| if name.is_empty() { id.clone() } else { name.clone() }).unwrap_or_else(|| format!("Bus {k}"))
  };
  put(std::slice::from_raw_parts_mut(buf, cap as usize), &text);
  true
}
unsafe extern "C" fn params_from_text(_: *const Plugin, id: u32, text: *const c_char, out: *mut f64) -> bool {
  if id != 0 || text.is_null() {
    return false;
  }
  let t = CStr::from_ptr(text).to_string_lossy();
  let t = t.trim();
  if let Ok(n) = t.parse::<f64>() {
    *out = n;
    return true;
  }
  match shared::buses().iter().position(|(id, name)| name.eq_ignore_ascii_case(t) || id == t) {
    Some(i) => {
      *out = (i + 1) as f64;
      true
    }
    None => false,
  }
}
unsafe extern "C" fn params_flush(p: *const Plugin, events: *const InputEvents, _out: *const c_void) {
  read_events(inst(p), events);
}

/// the project keeps the bus by id (the list order can change)
unsafe extern "C" fn state_save(p: *const Plugin, s: *const OStream) -> bool {
  let id = inst(p).choice.bus.lock().unwrap().clone();
  let mut data = b"CRB1".to_vec();
  data.extend_from_slice(id.as_bytes());
  let mut done = 0usize;
  while done < data.len() {
    let w = ((*s).write)(s, data[done..].as_ptr() as *const c_void, (data.len() - done) as u64);
    if w <= 0 {
      return false;
    }
    done += w as usize;
  }
  true
}
unsafe extern "C" fn state_load(p: *const Plugin, s: *const IStream) -> bool {
  let mut data = Vec::new();
  let mut buf = [0u8; 256];
  loop {
    let r = ((*s).read)(s, buf.as_mut_ptr() as *mut c_void, buf.len() as u64);
    if r < 0 {
      return false;
    }
    if r == 0 {
      break;
    }
    data.extend_from_slice(&buf[..r as usize]);
  }
  if data.len() < 4 || &data[..4] != b"CRB1" {
    return false;
  }
  let id = String::from_utf8_lossy(&data[4..]).into_owned();
  *inst(p).choice.bus.lock().unwrap() = id;
  true
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::sync::atomic::AtomicU64;
  use windows::core::HSTRING;
  use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
  use windows::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, FILE_MAP_ALL_ACCESS, PAGE_READWRITE};

  unsafe extern "C" fn read_bus(s: *const IStream, buf: *mut c_void, size: u64) -> i64 {
    let src = &mut *((*s).ctx as *mut Vec<u8>);
    let n = src.len().min(size as usize);
    std::ptr::copy_nonoverlapping(src.as_ptr(), buf as *mut u8, n);
    src.drain(..n);
    n as i64
  }
  unsafe extern "C" fn no_events(_: *const InputEvents) -> u32 {
    0
  }
  unsafe extern "C" fn no_event(_: *const InputEvents, _: u32) -> *const EventHeader {
    std::ptr::null()
  }

  /// CueRider's side made by hand: the plugin, given the bus by its saved state, plays it
  #[test]
  fn plays_a_bus_from_shared_memory() {
    let bus = format!("test{}", std::process::id());
    let cap = 32768u32;
    let size = std::mem::size_of::<shared::AudioHeader>() + cap as usize * 8;
    let view = unsafe {
      let m = CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, size as u32, &HSTRING::from(shared::audio_name(&bus))).unwrap();
      MapViewOfFile(m, FILE_MAP_ALL_ACCESS, 0, 0, size).Value as usize
    };
    let h = unsafe { &mut *(view as *mut shared::AudioHeader) };
    h.rate = 48000;
    h.channels = 2;
    h.capacity = cap;
    h.magic = shared::AUDIO_MAGIC;
    // CueRider's engine: 10 ms of a 440 Hz tone every 10 ms
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    let writer = thread::spawn(move || {
      let h = unsafe { &*(view as *const shared::AudioHeader) };
      let data = (view + std::mem::size_of::<shared::AudioHeader>()) as *mut f32;
      let written: &AtomicU64 = &h.written;
      let start = Instant::now();
      let mut n = 0u64;
      while !s2.load(Ordering::Relaxed) {
        while (n as f64) < start.elapsed().as_secs_f64() * 48000.0 {
          for _ in 0..480 {
            let v = ((n as f64 * 440.0 / 48000.0) * std::f64::consts::TAU).sin() as f32 * 0.5;
            unsafe {
              *data.add(((n % cap as u64) * 2) as usize) = v;
              *data.add(((n % cap as u64) * 2) as usize + 1) = v;
            }
            n += 1;
          }
          written.store(n, Ordering::Release);
          h.heartbeat_ms.store(shared::now_ms(), Ordering::Release);
        }
        thread::sleep(Duration::from_millis(2));
      }
    });
    unsafe {
      let p = factory_create(&FACTORY.0, std::ptr::null(), c"org.cuerider.bus".as_ptr());
      let mut saved = b"CRB1".to_vec();
      saved.extend_from_slice(bus.as_bytes());
      let is = IStream { ctx: &mut saved as *mut Vec<u8> as *mut c_void, read: read_bus };
      assert!(state_load(p, &is));
      assert!(plugin_activate(p, 44100.0, 32, 512));
      // the opener finds the ring
      thread::sleep(Duration::from_millis(400));
      let (mut l, mut r) = (vec![0f32; 512], vec![0f32; 512]);
      let mut chans = [l.as_mut_ptr(), r.as_mut_ptr()];
      let mut out = AudioBuffer { data32: chans.as_mut_ptr(), data64: std::ptr::null_mut(), channel_count: 2, latency: 0, constant_mask: 0 };
      let events = InputEvents { ctx: std::ptr::null_mut(), size: no_events, get: no_event };
      let mut peak = 0f32;
      for _ in 0..60 {
        let pr = Process {
          steady_time: 0,
          frames_count: 512,
          transport: std::ptr::null(),
          audio_inputs: std::ptr::null(),
          audio_outputs: &mut out,
          audio_inputs_count: 0,
          audio_outputs_count: 1,
          in_events: &events,
          out_events: std::ptr::null(),
        };
        plugin_process(p, &pr);
        peak = peak.max(l.iter().fold(0f32, |a, v| a.max(v.abs())));
        thread::sleep(Duration::from_secs_f64(512.0 / 44100.0));
      }
      plugin_destroy(p);
      assert!(peak > 0.45, "peak {peak}");
    }
    stop.store(true, Ordering::Relaxed);
    writer.join().unwrap();
  }
}
