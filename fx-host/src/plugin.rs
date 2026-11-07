//! One plugin instance: loading, the host side of its extensions, processing a block,
//! state, parameters. CLAP here; a VST3 plugin is a `Plug` too, its work done by
//! `crate::vst3::Vst` (the `vst` field).

//!
//! Threads, as CLAP wants them: everything but processing on the main thread (which runs
//! the message loop); `start_processing` / `process` / `stop_processing` on the audio
//! thread. The plugin's host callbacks only set flags and wake the main thread.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use clap_sys::audio_buffer::clap_audio_buffer;
use clap_sys::entry::clap_plugin_entry;
use clap_sys::events::{clap_event_header, clap_event_param_value, clap_input_events, clap_output_events, CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_PARAM_VALUE};
use clap_sys::ext::audio_ports::{clap_audio_port_info, clap_host_audio_ports, clap_plugin_audio_ports, CLAP_EXT_AUDIO_PORTS};
use clap_sys::ext::gui::{clap_host_gui, clap_plugin_gui, CLAP_EXT_GUI};
use clap_sys::ext::latency::{clap_host_latency, clap_plugin_latency, CLAP_EXT_LATENCY};
use clap_sys::ext::log::{clap_host_log, CLAP_EXT_LOG};
use clap_sys::ext::params::{clap_host_params, clap_param_info, clap_plugin_params, CLAP_EXT_PARAMS};
use clap_sys::ext::state::{clap_host_state, clap_plugin_state, CLAP_EXT_STATE};
use clap_sys::ext::thread_check::{clap_host_thread_check, CLAP_EXT_THREAD_CHECK};
use clap_sys::ext::timer_support::{clap_host_timer_support, clap_plugin_timer_support, CLAP_EXT_TIMER_SUPPORT};
use clap_sys::factory::plugin_factory::{clap_plugin_factory, CLAP_PLUGIN_FACTORY_ID};
use clap_sys::host::clap_host;
use clap_sys::id::clap_id;
use clap_sys::plugin::clap_plugin;
use clap_sys::process::clap_process;
use clap_sys::stream::{clap_istream, clap_ostream};
use clap_sys::version::CLAP_VERSION;
use serde_json::{json, Value};

/// frames per process call at most (the plugins are activated with it)
pub const MAX_BLOCK: usize = 1024;
/// channels a segment has at most
pub const MAXC: usize = 16;
/// audio ports of a plugin it is given (main + sidechains, extra outputs)
const MAX_PORTS: usize = 8;

pub static MAIN_TID: AtomicU32 = AtomicU32::new(0);
pub static AUDIO_TID: AtomicU32 = AtomicU32::new(0);
/// wakes the main thread to look at the plugins' flags
pub const WM_FLAGS: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 2;

fn tid() -> u32 {
  unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }
}

pub fn wake_main(msg: u32) {
  use windows::Win32::Foundation::{LPARAM, WPARAM};
  unsafe {
    let _ = windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(MAIN_TID.load(Ordering::Relaxed), msg, WPARAM(0), LPARAM(0));
  }
}

// ---------------------------------------------------------------- libraries

pub struct Library {
  _lib: libloading::Library,
  pub factory: *const clap_plugin_factory,
  entry: *const clap_plugin_entry,
}

impl Library {
  /// another factory of the library (preset discovery)
  pub fn get_factory(&self, id: &CStr) -> Option<*const c_void> {
    unsafe {
      let f = (*self.entry).get_factory?(id.as_ptr());
      if f.is_null() { None } else { Some(f) }
    }
  }
}

impl Drop for Library {
  fn drop(&mut self) {
    unsafe {
      if let Some(deinit) = (*self.entry).deinit {
        deinit();
      }
    }
  }
}

thread_local! {
  /// loaded once each, kept for the life of the host (main thread)
  static LIBS: RefCell<HashMap<String, Arc<Library>>> = RefCell::new(HashMap::new());
}

pub fn open_library(path: &str) -> Result<Arc<Library>, String> {
  if let Some(l) = LIBS.with(|l| l.borrow().get(path).cloned()) {
    return Ok(l);
  }
  let lib = load_library(path)?;
  let lib = Arc::new(lib);
  LIBS.with(|l| l.borrow_mut().insert(path.to_string(), lib.clone()));
  Ok(lib)
}

pub fn load_library(path: &str) -> Result<Library, String> {
  unsafe {
    let lib = libloading::Library::new(path).map_err(|e| format!("cannot load: {e}"))?;
    let entry = *lib.get::<*const clap_plugin_entry>(b"clap_entry\0").map_err(|_| "not a CLAP plugin (no clap_entry)".to_string())?;
    if entry.is_null() {
      return Err("not a CLAP plugin".into());
    }
    let cpath = CString::new(path).map_err(|e| e.to_string())?;
    let init = (*entry).init.ok_or("no init")?;
    if !init(cpath.as_ptr()) {
      return Err("the plugin library did not start".into());
    }
    let get_factory = (*entry).get_factory.ok_or("no factory")?;
    let factory = get_factory(CLAP_PLUGIN_FACTORY_ID.as_ptr()) as *const clap_plugin_factory;
    if factory.is_null() {
      if let Some(d) = (*entry).deinit {
        d();
      }
      return Err("no plugin factory".into());
    }
    Ok(Library { _lib: lib, factory, entry })
  }
}

pub unsafe fn cstr(p: *const c_char) -> String {
  if p.is_null() {
    String::new()
  } else {
    CStr::from_ptr(p).to_string_lossy().into_owned()
  }
}

/// the plugins a library has (scan)
pub fn describe(lib: &Library) -> Vec<Value> {
  let mut out = Vec::new();
  unsafe {
    let f = &*lib.factory;
    let n = f.get_plugin_count.map_or(0, |c| c(lib.factory));
    for i in 0..n {
      let Some(get) = f.get_plugin_descriptor else { break };
      let d = get(lib.factory, i);
      if d.is_null() {
        continue;
      }
      let d = &*d;
      let mut features = Vec::new();
      if !d.features.is_null() {
        let mut p = d.features;
        while !(*p).is_null() {
          features.push(cstr(*p));
          p = p.add(1);
        }
      }
      out.push(json!({
        "id": cstr(d.id), "name": cstr(d.name), "vendor": cstr(d.vendor),
        "version": cstr(d.version), "description": cstr(d.description), "features": features,
      }));
    }
  }
  out
}

// ---------------------------------------------------------------- host side

/// what a plugin's host callbacks set (any thread); the main thread acts on it
pub struct HostCtx {
  pub host: clap_host,
  pub plugin: AtomicPtr<clap_plugin>,
  pub callback: AtomicBool,
  pub flush: AtomicBool,
  pub dirty: AtomicBool,
  pub restart: AtomicBool,
  pub rescan: AtomicBool,
  /// 1 = closed, 2 = closed and destroyed (floating windows)
  pub gui_closed: AtomicU8,
  pub resize: Mutex<Option<(u32, u32)>>,
  /// parameter values the plugin reported (audio thread → main)
  pub param_out: Mutex<Vec<(u32, f64)>>,
}

unsafe fn ctx<'a>(host: *const clap_host) -> &'a HostCtx {
  &*((*host).host_data as *const HostCtx)
}

static NAME: &CStr = c"CueRider";
static VENDOR: &CStr = c"CueRider";
static URL: &CStr = c"";
static VERSION: &CStr = c"0.1.0";

unsafe extern "C" fn get_extension(_host: *const clap_host, id: *const c_char) -> *const c_void {
  if id.is_null() {
    return std::ptr::null();
  }
  let id = CStr::from_ptr(id);
  if id == CLAP_EXT_LOG {
    &HOST_LOG as *const _ as *const c_void
  } else if id == CLAP_EXT_THREAD_CHECK {
    &HOST_THREAD as *const _ as *const c_void
  } else if id == CLAP_EXT_PARAMS {
    &HOST_PARAMS as *const _ as *const c_void
  } else if id == CLAP_EXT_STATE {
    &HOST_STATE as *const _ as *const c_void
  } else if id == CLAP_EXT_LATENCY {
    &HOST_LATENCY as *const _ as *const c_void
  } else if id == CLAP_EXT_GUI {
    &HOST_GUI as *const _ as *const c_void
  } else if id == CLAP_EXT_TIMER_SUPPORT {
    &HOST_TIMER as *const _ as *const c_void
  } else if id == CLAP_EXT_AUDIO_PORTS {
    &HOST_PORTS as *const _ as *const c_void
  } else if id == clap_sys::ext::preset_load::CLAP_EXT_PRESET_LOAD || id == clap_sys::ext::preset_load::CLAP_EXT_PRESET_LOAD_COMPAT {
    &HOST_PRESET_LOAD as *const _ as *const c_void
  } else {
    std::ptr::null()
  }
}

unsafe extern "C" fn request_restart(host: *const clap_host) {
  ctx(host).restart.store(true, Ordering::Release);
  wake_main(WM_FLAGS);
}
unsafe extern "C" fn request_process(_host: *const clap_host) {}
unsafe extern "C" fn request_callback(host: *const clap_host) {
  ctx(host).callback.store(true, Ordering::Release);
  wake_main(WM_FLAGS);
}

unsafe extern "C" fn log(_host: *const clap_host, severity: i32, msg: *const c_char) {
  crate::out(json!({"ev": "log", "severity": severity, "msg": cstr(msg)}));
}
static HOST_LOG: clap_host_log = clap_host_log { log: Some(log) };

unsafe extern "C" fn is_main_thread(_host: *const clap_host) -> bool {
  tid() == MAIN_TID.load(Ordering::Relaxed)
}
unsafe extern "C" fn is_audio_thread(_host: *const clap_host) -> bool {
  tid() == AUDIO_TID.load(Ordering::Relaxed)
}
static HOST_THREAD: clap_host_thread_check = clap_host_thread_check { is_main_thread: Some(is_main_thread), is_audio_thread: Some(is_audio_thread) };

unsafe extern "C" fn params_rescan(host: *const clap_host, _flags: u32) {
  ctx(host).rescan.store(true, Ordering::Release);
  wake_main(WM_FLAGS);
}
unsafe extern "C" fn params_clear(_host: *const clap_host, _id: clap_id, _flags: u32) {}
unsafe extern "C" fn params_request_flush(host: *const clap_host) {
  ctx(host).flush.store(true, Ordering::Release);
  wake_main(WM_FLAGS);
}
static HOST_PARAMS: clap_host_params = clap_host_params { rescan: Some(params_rescan), clear: Some(params_clear), request_flush: Some(params_request_flush) };

unsafe extern "C" fn mark_dirty(host: *const clap_host) {
  ctx(host).dirty.store(true, Ordering::Release);
  wake_main(WM_FLAGS);
}
static HOST_STATE: clap_host_state = clap_host_state { mark_dirty: Some(mark_dirty) };

unsafe extern "C" fn latency_changed(_host: *const clap_host) {}
static HOST_LATENCY: clap_host_latency = clap_host_latency { changed: Some(latency_changed) };

unsafe extern "C" fn ports_supported(_host: *const clap_host, _flag: u32) -> bool {
  false
}
unsafe extern "C" fn ports_rescan(_host: *const clap_host, _flags: u32) {}
static HOST_PORTS: clap_host_audio_ports = clap_host_audio_ports { is_rescan_flag_supported: Some(ports_supported), rescan: Some(ports_rescan) };

unsafe extern "C" fn preset_error(_host: *const clap_host, _kind: u32, _loc: *const c_char, _key: *const c_char, _err: i32, msg: *const c_char) {
  crate::out(json!({"ev": "log", "severity": 2, "msg": format!("preset: {}", cstr(msg))}));
}
unsafe extern "C" fn preset_loaded(host: *const clap_host, _kind: u32, _loc: *const c_char, _key: *const c_char) {
  // its new values: saved, and shown again
  ctx(host).dirty.store(true, Ordering::Release);
  ctx(host).rescan.store(true, Ordering::Release);
  wake_main(WM_FLAGS);
}
static HOST_PRESET_LOAD: clap_sys::ext::preset_load::clap_host_preset_load = clap_sys::ext::preset_load::clap_host_preset_load { on_error: Some(preset_error), loaded: Some(preset_loaded) };

unsafe extern "C" fn gui_hints_changed(_host: *const clap_host) {}
unsafe extern "C" fn gui_request_resize(host: *const clap_host, w: u32, h: u32) -> bool {
  *ctx(host).resize.lock().unwrap() = Some((w, h));
  wake_main(WM_FLAGS);
  true
}
unsafe extern "C" fn gui_request_show(_host: *const clap_host) -> bool {
  true
}
unsafe extern "C" fn gui_request_hide(_host: *const clap_host) -> bool {
  true
}
unsafe extern "C" fn gui_closed(host: *const clap_host, was_destroyed: bool) {
  ctx(host).gui_closed.store(if was_destroyed { 2 } else { 1 }, Ordering::Release);
  wake_main(WM_FLAGS);
}
static HOST_GUI: clap_host_gui = clap_host_gui {
  resize_hints_changed: Some(gui_hints_changed),
  request_resize: Some(gui_request_resize),
  request_show: Some(gui_request_show),
  request_hide: Some(gui_request_hide),
  closed: Some(gui_closed),
};

thread_local! {
  /// Win32 timer id → plugin (main thread)
  pub static TIMERS: RefCell<HashMap<usize, (*const clap_plugin, *const clap_plugin_timer_support)>> = RefCell::new(HashMap::new());
}

unsafe extern "C" fn register_timer(host: *const clap_host, period_ms: u32, id: *mut clap_id) -> bool {
  let plugin = ctx(host).plugin.load(Ordering::Acquire) as *const clap_plugin;
  if plugin.is_null() || id.is_null() {
    return false;
  }
  let ext = ext::<clap_plugin_timer_support>(plugin, CLAP_EXT_TIMER_SUPPORT);
  if ext.is_null() {
    return false;
  }
  let t = windows::Win32::UI::WindowsAndMessaging::SetTimer(None, 0, period_ms.max(10), None);
  if t == 0 {
    return false;
  }
  TIMERS.with(|m| m.borrow_mut().insert(t, (plugin, ext)));
  *id = t as clap_id;
  true
}
unsafe extern "C" fn unregister_timer(_host: *const clap_host, id: clap_id) -> bool {
  let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(None, id as usize);
  TIMERS.with(|m| m.borrow_mut().remove(&(id as usize))).is_some()
}
static HOST_TIMER: clap_host_timer_support = clap_host_timer_support { register_timer: Some(register_timer), unregister_timer: Some(unregister_timer) };

unsafe fn ext<T>(plugin: *const clap_plugin, id: &CStr) -> *const T {
  match (*plugin).get_extension {
    Some(g) => g(plugin, id.as_ptr()) as *const T,
    None => std::ptr::null(),
  }
}

// ---------------------------------------------------------------- streams (state)

unsafe extern "C" fn ostream_write(s: *const clap_ostream, buf: *const c_void, size: u64) -> i64 {
  let v = &mut *((*s).ctx as *mut Vec<u8>);
  v.extend_from_slice(std::slice::from_raw_parts(buf as *const u8, size as usize));
  size as i64
}

struct Reader {
  data: Vec<u8>,
  pos: usize,
}

unsafe extern "C" fn istream_read(s: *const clap_istream, buf: *mut c_void, size: u64) -> i64 {
  let r = &mut *((*s).ctx as *mut Reader);
  let n = (size as usize).min(r.data.len() - r.pos);
  std::ptr::copy_nonoverlapping(r.data.as_ptr().add(r.pos), buf as *mut u8, n);
  r.pos += n;
  n as i64
}

// ---------------------------------------------------------------- events

/// parameter changes in (to the plugin)
pub struct InEvents {
  pub list: Vec<clap_event_param_value>,
}

unsafe extern "C" fn in_size(l: *const clap_input_events) -> u32 {
  (*((*l).ctx as *const InEvents)).list.len() as u32
}
unsafe extern "C" fn in_get(l: *const clap_input_events, i: u32) -> *const clap_event_header {
  let e = &*((*l).ctx as *const InEvents);
  e.list.get(i as usize).map_or(std::ptr::null(), |p| &p.header as *const _)
}

/// parameter values out (from the plugin)
pub struct OutEvents {
  pub list: Vec<(u32, f64)>,
}

unsafe extern "C" fn out_push(l: *const clap_output_events, ev: *const clap_event_header) -> bool {
  let o = &mut *((*l).ctx as *mut OutEvents);
  if (*ev).space_id == CLAP_CORE_EVENT_SPACE_ID && (*ev).type_ == CLAP_EVENT_PARAM_VALUE {
    let p = &*(ev as *const clap_event_param_value);
    if o.list.len() < o.list.capacity() {
      o.list.push((p.param_id, p.value));
    }
  }
  true
}

fn param_event(id: u32, value: f64) -> clap_event_param_value {
  clap_event_param_value {
    header: clap_event_header { size: std::mem::size_of::<clap_event_param_value>() as u32, time: 0, space_id: CLAP_CORE_EVENT_SPACE_ID, type_: CLAP_EVENT_PARAM_VALUE, flags: 0 },
    param_id: id,
    cookie: std::ptr::null_mut(),
    note_id: -1,
    port_index: -1,
    channel: -1,
    key: -1,
    value,
  }
}

// ---------------------------------------------------------------- the plugin

pub const RUN_INACTIVE: u8 = 0;
pub const RUN_ACTIVE: u8 = 1;
pub const RUN_PROCESSING: u8 = 2;

pub struct Plug {
  /// the CLAP plugin (null for a VST3 one)
  pub plugin: *const clap_plugin,
  pub host: Box<HostCtx>,
  _lib: Option<Arc<Library>>,
  /// a VST3 plugin (None for a CLAP one)
  pub vst: Option<Box<crate::vst3::Vst>>,
  params: *const clap_plugin_params,
  state: *const clap_plugin_state,
  pub gui: *const clap_plugin_gui,
  latency: *const clap_plugin_latency,
  /// channels of each audio port
  in_ports: Vec<u32>,
  out_ports: Vec<u32>,
  pub run: AtomicU8,
  pub want_stop: AtomicBool,
  pub bypass: AtomicBool,
  /// parameter changes for the next process (main → audio)
  pub pending: Mutex<Vec<(u32, f64)>>,
  pub title: String,
  pub name: String,
}

unsafe impl Send for Plug {}
unsafe impl Sync for Plug {}

impl Plug {
  /// the host context a plugin talks to (its flags read by the main thread)
  fn new_host() -> Box<HostCtx> {
    let mut host = Box::new(HostCtx {
      host: clap_host {
        clap_version: CLAP_VERSION,
        host_data: std::ptr::null_mut(),
        name: NAME.as_ptr(),
        vendor: VENDOR.as_ptr(),
        url: URL.as_ptr(),
        version: VERSION.as_ptr(),
        get_extension: Some(get_extension),
        request_restart: Some(request_restart),
        request_process: Some(request_process),
        request_callback: Some(request_callback),
      },
      plugin: AtomicPtr::new(std::ptr::null_mut()),
      callback: AtomicBool::new(false),
      flush: AtomicBool::new(false),
      dirty: AtomicBool::new(false),
      restart: AtomicBool::new(false),
      rescan: AtomicBool::new(false),
      gui_closed: AtomicU8::new(0),
      resize: Mutex::new(None),
      param_out: Mutex::new(Vec::with_capacity(256)),
    });
    host.host.host_data = &*host as *const HostCtx as *mut c_void;
    host
  }

  /// makes and initialises the plugin `id` of the library at `path` (main thread): a CLAP
  /// file, or a VST3 module (its class id in hex)
  pub fn create(path: &str, id: &str, title: &str) -> Result<Box<Plug>, String> {
    let host = Self::new_host();
    if crate::vst3::is_vst3(path) {
      let v = crate::vst3::Vst::create(path, id, &*host as *const HostCtx)?;
      let name = v.name.clone();
      return Ok(Box::new(Plug {
        plugin: std::ptr::null(),
        host,
        _lib: None,
        vst: Some(Box::new(v)),
        params: std::ptr::null(),
        state: std::ptr::null(),
        gui: std::ptr::null(),
        latency: std::ptr::null(),
        in_ports: Vec::new(),
        out_ports: Vec::new(),
        run: AtomicU8::new(RUN_INACTIVE),
        want_stop: AtomicBool::new(false),
        bypass: AtomicBool::new(false),
        pending: Mutex::new(Vec::new()),
        title: title.to_string(),
        name,
      }));
    }
    let lib = open_library(path)?;
    let cid = CString::new(id).map_err(|e| e.to_string())?;
    unsafe {
      let f = &*lib.factory;
      let make = f.create_plugin.ok_or("no create_plugin")?;
      let plugin = make(lib.factory, &host.host, cid.as_ptr());
      if plugin.is_null() {
        return Err(format!("plugin {id} not found in {path}"));
      }
      host.plugin.store(plugin as *mut clap_plugin, Ordering::Release);
      let init = (*plugin).init.ok_or("no init")?;
      if !init(plugin) {
        if let Some(d) = (*plugin).destroy {
          d(plugin);
        }
        return Err("the plugin did not start".into());
      }
      let ports = ext::<clap_plugin_audio_ports>(plugin, CLAP_EXT_AUDIO_PORTS);
      let list = |input: bool| -> Vec<u32> {
        if ports.is_null() {
          // no audio-ports extension: assume stereo in and out
          return vec![2];
        }
        let p = &*ports;
        let n = p.count.map_or(0, |c| c(plugin, input));
        (0..n)
          .map(|i| {
            let mut info: clap_audio_port_info = std::mem::zeroed();
            if p.get.is_some_and(|g| g(plugin, i, input, &mut info)) {
              info.channel_count.min(MAXC as u32)
            } else {
              0
            }
          })
          .collect()
      };
      let (in_ports, out_ports) = (list(true), list(false));
      let name = cstr((*(*plugin).desc).name);
      Ok(Box::new(Plug {
        plugin,
        host,
        _lib: Some(lib),
        vst: None,
        params: ext(plugin, CLAP_EXT_PARAMS),
        state: ext(plugin, CLAP_EXT_STATE),
        gui: ext(plugin, CLAP_EXT_GUI),
        latency: ext(plugin, CLAP_EXT_LATENCY),
        in_ports,
        out_ports,
        run: AtomicU8::new(RUN_INACTIVE),
        want_stop: AtomicBool::new(false),
        bypass: AtomicBool::new(false),
        pending: Mutex::new(Vec::new()),
        title: title.to_string(),
        name,
      }))
    }
  }

  pub fn activate(&self, rate: u32) -> bool {
    if let Some(v) = &self.vst {
      let ok = v.activate(rate);
      if ok {
        self.run.store(RUN_ACTIVE, Ordering::Release);
      }
      return ok;
    }
    unsafe {
      let ok = (*self.plugin).activate.is_some_and(|a| a(self.plugin, rate as f64, 1, MAX_BLOCK as u32));
      if ok {
        self.run.store(RUN_ACTIVE, Ordering::Release);
      }
      ok
    }
  }

  /// stops processing (on the audio thread, waited for) and deactivates (main thread)
  pub fn deactivate(&self) {
    if self.run.load(Ordering::Acquire) == RUN_INACTIVE {
      return;
    }
    self.want_stop.store(true, Ordering::Release);
    let t = std::time::Instant::now();
    while self.run.load(Ordering::Acquire) == RUN_PROCESSING && t.elapsed() < std::time::Duration::from_millis(300) {
      std::thread::sleep(std::time::Duration::from_millis(1));
    }
    match &self.vst {
      Some(v) => v.deactivate(),
      None => unsafe {
        if let Some(d) = (*self.plugin).deactivate {
          d(self.plugin);
        }
      },
    }
    self.run.store(RUN_INACTIVE, Ordering::Release);
    self.want_stop.store(false, Ordering::Release);
  }

  pub fn latency(&self) -> u32 {
    if let Some(v) = &self.vst {
      return v.latency();
    }
    unsafe { if self.latency.is_null() { 0 } else { (*self.latency).get.map_or(0, |g| g(self.plugin)) } }
  }

  pub fn has_gui(&self) -> bool {
    self.vst.as_ref().map_or(!self.gui.is_null(), |v| v.has_gui())
  }

  /// the parameters (id, name, module, range, default, value, flags)
  pub fn params_info(&self) -> Vec<Value> {
    if let Some(v) = &self.vst {
      v.rescan();
      return v.params_info();
    }
    let mut out = Vec::new();
    if self.params.is_null() {
      return out;
    }
    unsafe {
      let p = &*self.params;
      let n = p.count.map_or(0, |c| c(self.plugin));
      for i in 0..n {
        let mut info: clap_param_info = std::mem::zeroed();
        if !p.get_info.is_some_and(|g| g(self.plugin, i, &mut info)) {
          continue;
        }
        let mut v = info.default_value;
        if let Some(g) = p.get_value {
          g(self.plugin, info.id, &mut v);
        }
        out.push(json!({
          "id": info.id,
          "name": cstr(info.name.as_ptr()),
          "module": cstr(info.module.as_ptr()),
          "min": info.min_value, "max": info.max_value, "default": info.default_value,
          "value": v, "flags": info.flags,
        }));
      }
    }
    out
  }

  /// the value shown for a parameter value
  pub fn value_text(&self, id: u32, value: f64) -> Option<String> {
    if let Some(v) = &self.vst {
      return v.value_text(id, value);
    }
    if self.params.is_null() {
      return None;
    }
    unsafe {
      let f = (*self.params).value_to_text?;
      let mut buf = [0 as c_char; 128];
      if f(self.plugin, id, value, buf.as_mut_ptr(), buf.len() as u32) {
        Some(cstr(buf.as_ptr()))
      } else {
        None
      }
    }
  }

  pub fn save_state(&self) -> Option<Vec<u8>> {
    if let Some(v) = &self.vst {
      return v.save_state();
    }
    if self.state.is_null() {
      return None;
    }
    let mut data: Vec<u8> = Vec::new();
    let s = clap_ostream { ctx: &mut data as *mut Vec<u8> as *mut c_void, write: Some(ostream_write) };
    unsafe { if (*self.state).save.is_some_and(|f| f(self.plugin, &s)) { Some(data) } else { None } }
  }

  pub fn load_state(&self, data: Vec<u8>) -> bool {
    if let Some(v) = &self.vst {
      return v.load_state(data);
    }
    if self.state.is_null() {
      return false;
    }
    let mut r = Reader { data, pos: 0 };
    let s = clap_istream { ctx: &mut r as *mut Reader as *mut c_void, read: Some(istream_read) };
    unsafe { (*self.state).load.is_some_and(|f| f(self.plugin, &s)) }
  }

  /// parameter changes while not processing (main thread): through `flush`
  pub fn flush(&self, changes: &[(u32, f64)]) -> Vec<(u32, f64)> {
    if let Some(v) = &self.vst {
      // the controller now; the processor with its first block
      let mut p = self.pending.lock().unwrap();
      for (id, x) in changes {
        v.set_controller(*id, *x);
        p.push((*id, *x));
      }
      return Vec::new();
    }
    if self.params.is_null() {
      return Vec::new();
    }
    let ins = InEvents { list: changes.iter().map(|(i, v)| param_event(*i, *v)).collect() };
    let mut outs = OutEvents { list: Vec::with_capacity(256) };
    let il = clap_input_events { ctx: &ins as *const InEvents as *mut c_void, size: Some(in_size), get: Some(in_get) };
    let ol = clap_output_events { ctx: &mut outs as *mut OutEvents as *mut c_void, try_push: Some(out_push) };
    unsafe {
      if let Some(f) = (*self.params).flush {
        f(self.plugin, &il, &ol);
      }
    }
    outs.list
  }

  /// a parameter change, now (not processing) or with the next block
  pub fn set_param(&self, id: u32, value: f64) -> Vec<(u32, f64)> {
    if let Some(v) = &self.vst {
      v.set_controller(id, value);
      self.pending.lock().unwrap().push((id, value));
      return Vec::new();
    }
    if self.run.load(Ordering::Acquire) == RUN_INACTIVE {
      self.flush(&[(id, value)])
    } else {
      self.pending.lock().unwrap().push((id, value));
      Vec::new()
    }
  }

  pub fn on_main_thread(&self) {
    if self.vst.is_some() {
      return;
    }
    unsafe {
      if let Some(f) = (*self.plugin).on_main_thread {
        f(self.plugin);
      }
    }
  }

  /// one block on the audio thread: `a` holds `ch` channels in and gets the result
  pub fn process(&self, work: &mut Work, ch: usize, n: usize) {
    let run = self.run.load(Ordering::Acquire);
    if run == RUN_INACTIVE {
      return;
    }
    if let Some(v) = &self.vst {
      if self.want_stop.load(Ordering::Acquire) {
        if run == RUN_PROCESSING {
          v.stop_processing();
          self.run.store(RUN_ACTIVE, Ordering::Release);
        }
        return;
      }
      if run == RUN_ACTIVE {
        if !v.start_processing() {
          return;
        }
        self.run.store(RUN_PROCESSING, Ordering::Release);
      }
      if n == 0 {
        return;
      }
      let mut pend = std::mem::take(&mut work.pend);
      if let Ok(mut p) = self.pending.try_lock() {
        let room = pend.capacity() - pend.len();
        let k = p.len().min(room);
        pend.extend(p.drain(..k));
      }
      v.process(work, ch, n, &mut pend, &self.host);
      pend.clear();
      work.pend = pend;
      return;
    }
    unsafe {
      if self.want_stop.load(Ordering::Acquire) {
        if run == RUN_PROCESSING {
          if let Some(s) = (*self.plugin).stop_processing {
            s(self.plugin);
          }
          self.run.store(RUN_ACTIVE, Ordering::Release);
        }
        return;
      }
      if run == RUN_ACTIVE {
        let ok = (*self.plugin).start_processing.is_none_or(|s| s(self.plugin));
        if !ok {
          return;
        }
        self.run.store(RUN_PROCESSING, Ordering::Release);
      }
      let Some(process) = (*self.plugin).process else { return };
      // inputs: the main port gets our channels (a mono signal on both sides of a stereo
      // port); other ports silence
      work.ins.list.clear();
      if let Ok(mut p) = self.pending.try_lock() {
        for (id, v) in p.drain(..) {
          if work.ins.list.len() < work.ins.list.capacity() {
            work.ins.list.push(param_event(id, v));
          }
        }
      }
      let mut in_ptrs: [[*mut f32; MAXC]; MAX_PORTS] = [[std::ptr::null_mut(); MAXC]; MAX_PORTS];
      let mut out_ptrs: [[*mut f32; MAXC]; MAX_PORTS] = [[std::ptr::null_mut(); MAXC]; MAX_PORTS];
      let mut in_bufs: [clap_audio_buffer; MAX_PORTS] = std::mem::zeroed();
      let mut out_bufs: [clap_audio_buffer; MAX_PORTS] = std::mem::zeroed();
      let ni = self.in_ports.len().min(MAX_PORTS);
      let no = self.out_ports.len().min(MAX_PORTS);
      for (p, &cc) in self.in_ports.iter().take(ni).enumerate() {
        for c in 0..cc as usize {
          in_ptrs[p][c] = if p == 0 { work.a[c.min(ch - 1)].as_mut_ptr() } else { work.silence.as_mut_ptr() };
        }
        in_bufs[p] = clap_audio_buffer { data32: in_ptrs[p].as_mut_ptr(), data64: std::ptr::null_mut(), channel_count: cc, latency: 0, constant_mask: 0 };
      }
      for (p, &cc) in self.out_ports.iter().take(no).enumerate() {
        for c in 0..cc as usize {
          out_ptrs[p][c] = if p == 0 { work.b[c].as_mut_ptr() } else { work.spare[c].as_mut_ptr() };
        }
        out_bufs[p] = clap_audio_buffer { data32: out_ptrs[p].as_mut_ptr(), data64: std::ptr::null_mut(), channel_count: cc, latency: 0, constant_mask: 0 };
      }
      work.outs.list.clear();
      let il = clap_input_events { ctx: &work.ins as *const InEvents as *mut c_void, size: Some(in_size), get: Some(in_get) };
      let ol = clap_output_events { ctx: &mut work.outs as *mut OutEvents as *mut c_void, try_push: Some(out_push) };
      let proc = clap_process {
        steady_time: work.steady,
        frames_count: n as u32,
        transport: std::ptr::null(),
        audio_inputs: in_bufs.as_ptr(),
        audio_outputs: out_bufs.as_mut_ptr(),
        audio_inputs_count: ni as u32,
        audio_outputs_count: no as u32,
        in_events: &il,
        out_events: &ol,
      };
      let status = process(self.plugin, &proc);
      if status == clap_sys::process::CLAP_PROCESS_ERROR {
        return;
      }
      // out: the main port back onto our channels (stereo → mono: their mean)
      if no > 0 {
        let oc = self.out_ports[0] as usize;
        if ch == 1 && oc >= 2 {
          for f in 0..n {
            work.a[0][f] = 0.5 * (work.b[0][f] + work.b[1][f]);
          }
        } else {
          for c in 0..ch.min(oc) {
            let (a, b) = (&mut work.a[c], &work.b[c]);
            a[..n].copy_from_slice(&b[..n]);
          }
        }
      }
      if !work.outs.list.is_empty() {
        if let Ok(mut q) = self.host.param_out.try_lock() {
          q.extend_from_slice(&work.outs.list);
        }
        wake_main(WM_FLAGS);
      }
    }
  }
}

impl Drop for Plug {
  fn drop(&mut self) {
    self.deactivate();
    if self.vst.is_some() {
      return;
    }
    unsafe {
      if let Some(d) = (*self.plugin).destroy {
        d(self.plugin);
      }
    }
  }
}

/// the audio thread's buffers (made once)
pub struct Work {
  pub a: Vec<Vec<f32>>,
  pub b: Vec<Vec<f32>>,
  pub spare: Vec<Vec<f32>>,
  pub silence: Vec<f32>,
  pub ins: InEvents,
  pub outs: OutEvents,
  pub steady: i64,
  /// a VST3 plugin's values for its next block
  pub pend: Vec<(u32, f64)>,
}

impl Work {
  pub fn new() -> Work {
    let bufs = || (0..MAXC).map(|_| vec![0f32; MAX_BLOCK]).collect::<Vec<_>>();
    Work { a: bufs(), b: bufs(), spare: bufs(), silence: vec![0f32; MAX_BLOCK], ins: InEvents { list: Vec::with_capacity(512) }, outs: OutEvents { list: Vec::with_capacity(512) }, steady: 0, pend: Vec::with_capacity(512) }
  }
}
