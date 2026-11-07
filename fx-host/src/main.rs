//! cuerider-fxhost: CueRider's CLAP plugin host, a process of its own so a plugin that
//! crashes does not take CueRider down (CueRider plays those effects dry and starts this
//! again).
//!
//! - `cuerider-fxhost --scan <file.clap>`: prints the plugins in that file (JSON), exits
//! - `cuerider-fxhost --wake <event>`: the host. Commands come as JSON lines on stdin,
//!   events go out as JSON lines on stdout (see src-tauri/src/audio/fx/ext.rs). Audio
//!   travels in shared memory "segments": the audio thread wakes on CueRider's event and
//!   runs each segment's plugins over what arrived
//!
//! Threads: main (commands, windows, timers, everything CLAP wants on the main thread),
//! stdin reader, audio.

#![cfg_attr(not(test), windows_subsystem = "console")]

mod plugin;
mod presets;
mod shm;
mod vst3;

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, Write};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

use plugin::{Plug, Work, AUDIO_TID, MAIN_TID, MAXC, MAX_BLOCK, WM_FLAGS};
use shm::SegMap;

const WM_CMD: u32 = WM_APP + 1;
/// the main thread's own timer: state saves, values moved in windows
const TICK_MS: u32 = 200;
/// a plugin's state is saved this long after its last change
const SAVE_AFTER: Duration = Duration::from_millis(700);

static OUT: Mutex<()> = Mutex::new(());

/// one JSON line to CueRider
pub fn out(v: Value) {
  let _g = OUT.lock().unwrap();
  let mut o = std::io::stdout().lock();
  let _ = writeln!(o, "{v}");
  let _ = o.flush();
}

/// a run of plugins over one shared memory
struct Seg {
  id: u64,
  map: SegMap,
  /// None: a plugin that could not be made (its place passes the sound through)
  plugs: Vec<Option<Box<Plug>>>,
  /// the automation slots' sequence numbers already taken in (audio thread)
  auto_seen: [std::sync::atomic::AtomicU32; shm::AUTO_SLOTS],
}

impl Seg {
  /// the plugins' total latency, told to CueRider
  fn publish_latency(&self) {
    let l: u32 = self.plugs.iter().flatten().filter(|p| !p.bypass.load(Ordering::Relaxed)).map(|p| p.latency()).sum();
    self.map.header().latency.store(l, Ordering::Release);
  }
}

/// what the audio thread runs
static SEGS: Mutex<Vec<Arc<Seg>>> = Mutex::new(Vec::new());
static INBOX: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// main-thread bookkeeping
struct Main {
  segs: HashMap<u64, Arc<Seg>>,
  /// windows: hwnd → (segment, plugin)
  windows: HashMap<isize, (u64, usize)>,
  /// open windows by (segment, plugin): our window (None = the plugin's floating one)
  open: HashMap<(u64, usize), Option<HWND>>,
  /// when each plugin last changed (state to save)
  dirty: HashMap<(u64, usize), Instant>,
}

thread_local! {
  static MAIN: std::cell::RefCell<Main> = std::cell::RefCell::new(Main { segs: HashMap::new(), windows: HashMap::new(), open: HashMap::new(), dirty: HashMap::new() });
}

fn main() {
  let args: Vec<String> = std::env::args().collect();
  if let Some(i) = args.iter().position(|a| a == "--scan") {
    let path = args.get(i + 1).cloned().unwrap_or_default();
    let v = if vst3::is_vst3(&path) {
      match vst3::load_module(&path) {
        Ok(m) => json!({"plugins": vst3::describe(&m), "error": ""}),
        Err(e) => json!({"plugins": [], "error": e}),
      }
    } else {
      match plugin::load_library(&path) {
        Ok(lib) => json!({"plugins": plugin::describe(&lib), "error": ""}),
        Err(e) => json!({"plugins": [], "error": e}),
      }
    };
    println!("{v}");
    return;
  }
  if let Some(i) = args.iter().position(|a| a == "--presets") {
    let path = args.get(i + 1).cloned().unwrap_or_default();
    let id = args.get(i + 2).cloned().unwrap_or_default();
    // VST3: the .vstpreset files of that class
    let v = if vst3::is_vst3(&path) { vst3::list_presets(&id) } else { match plugin::load_library(&path) {
      Ok(lib) => presets::list(&lib, &id),
      Err(e) => json!({"presets": [], "error": e}),
    } };
    println!("{v}");
    return;
  }
  let wake_name = args.iter().position(|a| a == "--wake").and_then(|i| args.get(i + 1)).cloned().unwrap_or_default();
  unsafe {
    let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    MAIN_TID.store(windows::Win32::System::Threading::GetCurrentThreadId(), Ordering::Relaxed);
    // a message queue before anyone posts to it
    let mut msg = MSG::default();
    let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
  }
  register_class();
  // stdin: commands; its end (CueRider gone) ends the host
  std::thread::spawn(|| {
    for line in std::io::stdin().lock().lines() {
      let Ok(line) = line else { break };
      INBOX.lock().unwrap().push_back(line);
      plugin::wake_main(WM_CMD);
    }
    unsafe {
      let _ = PostThreadMessageW(MAIN_TID.load(Ordering::Relaxed), WM_QUIT, WPARAM(0), LPARAM(0));
    }
  });
  // audio
  let wake = unsafe {
    use windows::Win32::System::Threading::{OpenEventW, SYNCHRONIZATION_SYNCHRONIZE};
    OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, &HSTRING::from(wake_name.as_str())).ok()
  };
  let wake = wake.map(|h| h.0 as isize);
  std::thread::Builder::new().name("fxhost-audio".into()).spawn(move || audio_loop(wake)).unwrap();
  unsafe {
    let _ = SetTimer(None, 0, TICK_MS, None);
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
      if msg.hwnd.0.is_null() {
        match msg.message {
          WM_CMD => commands(),
          WM_FLAGS => flags(),
          WM_TIMER => {
            let plugin_timer = plugin::TIMERS.with(|t| t.borrow().get(&msg.wParam.0).copied());
            match plugin_timer {
              Some((p, ext)) => {
                if let Some(f) = (*ext).on_timer {
                  f(p, msg.wParam.0 as u32);
                }
              }
              None => {
                flags();
                save_dirty();
              }
            }
          }
          _ => {}
        }
        continue;
      }
      let _ = TranslateMessage(&msg);
      DispatchMessageW(&msg);
    }
  }
  // CueRider is gone: the plugins are let go (deactivated, destroyed) on the way out
  SEGS.lock().unwrap().clear();
  MAIN.with(|m| m.borrow_mut().segs.clear());
}

// ---------------------------------------------------------------- audio thread

fn audio_loop(wake: Option<isize>) {
  use windows::Win32::System::Threading::WaitForSingleObject;
  AUDIO_TID.store(unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }, Ordering::Relaxed);
  unsafe {
    let _ = windows::Win32::System::Threading::SetThreadPriority(windows::Win32::System::Threading::GetCurrentThread(), windows::Win32::System::Threading::THREAD_PRIORITY_TIME_CRITICAL);
  }
  let mut work = Work::new();
  loop {
    match wake {
      Some(h) => unsafe {
        let _ = WaitForSingleObject(HANDLE(h as *mut _), 5);
      },
      None => std::thread::sleep(Duration::from_millis(2)),
    }
    let segs: Vec<Arc<Seg>> = SEGS.lock().unwrap().clone();
    for s in &segs {
      run_segment(s, &mut work);
    }
  }
}

/// everything that arrived in a segment, through its plugins in order
fn run_segment(s: &Seg, work: &mut Work) {
  let h = s.map.header();
  let (ch, cap) = (s.map.ch.min(MAXC), s.map.cap as u64);
  // stops asked for are done here, on the audio thread, even with no audio
  for p in s.plugs.iter().flatten() {
    if p.want_stop.load(Ordering::Acquire) {
      p.process(work, ch, 0);
    }
  }
  // parameters faded by CueRider: their newest values as events for the next block
  for (i, a) in h.auto.iter().enumerate() {
    let seq = a.seq.load(Ordering::Acquire);
    if seq != s.auto_seen[i].load(Ordering::Relaxed) {
      s.auto_seen[i].store(seq, Ordering::Relaxed);
      let (sub, id, v) = (a.sub.load(Ordering::Relaxed) as usize, a.id.load(Ordering::Relaxed), f64::from_bits(a.value.load(Ordering::Relaxed)));
      if let Some(Some(p)) = s.plugs.get(sub) {
        if let Ok(mut q) = p.pending.try_lock() {
          q.retain(|(i, _)| *i != id);
          q.push((id, v));
        }
      }
    }
  }
  let w = h.in_written.load(Ordering::Acquire);
  let mut d = h.out_written.load(Ordering::Relaxed);
  let (inr, outr) = (s.map.input(), s.map.output());
  if w < d {
    d = w;
  }
  // far behind (we were held up): from close to now. What is skipped plays dry: CueRider
  // takes everything below `out_written` as done
  if w - d > cap / 2 {
    let to = w.saturating_sub(MAX_BLOCK as u64);
    for pos in d..to {
      let at = (pos % cap) as usize * s.map.ch;
      for c in 0..s.map.ch {
        unsafe { *outr.add(at + c) = *inr.add(at + c) };
      }
    }
    d = to;
    h.out_written.store(d, Ordering::Release);
  }
  while d < w {
    let n = ((w - d) as usize).min(MAX_BLOCK);
    for f in 0..n {
      let at = ((d + f as u64) % cap) as usize * s.map.ch;
      for c in 0..ch {
        work.a[c][f] = unsafe { *inr.add(at + c) };
      }
    }
    for p in s.plugs.iter().flatten() {
      if !p.bypass.load(Ordering::Relaxed) {
        p.process(work, ch, n);
      }
    }
    for f in 0..n {
      let at = ((d + f as u64) % cap) as usize * s.map.ch;
      for c in 0..ch {
        unsafe { *outr.add(at + c) = work.a[c][f] };
      }
    }
    work.steady += n as i64;
    d += n as u64;
    h.out_written.store(d, Ordering::Release);
  }
}

// ---------------------------------------------------------------- commands (main thread)

fn commands() {
  loop {
    let Some(line) = INBOX.lock().unwrap().pop_front() else { break };
    let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
    let op = v["op"].as_str().unwrap_or("");
    let seg = v["seg"].as_u64().unwrap_or(0);
    let sub = v["sub"].as_u64().unwrap_or(0) as usize;
    match op {
      "create" => create(seg, &v),
      "destroy" => destroy(seg),
      "param" => {
        let (id, value) = (v["id"].as_u64().unwrap_or(0) as u32, v["value"].as_f64().unwrap_or(0.0));
        with_plug(seg, sub, |p| {
          let back = p.set_param(id, value);
          report_params(seg, sub, p, &back);
        });
        mark(seg, sub);
      }
      "bypass" => {
        let on = v["on"].as_bool().unwrap_or(false);
        with_plug(seg, sub, |p| p.bypass.store(on, Ordering::Relaxed));
        if let Some(s) = seg_of(seg) {
          s.publish_latency();
        }
      }
      "setState" => {
        let data = v["data"].as_str().and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok());
        if let Some(d) = data {
          with_plug(seg, sub, |p| {
            if p.load_state(d) {
              ready(seg, sub, p);
            }
          });
        }
      }
      "gui" => open_gui(seg, sub),
      // its parameters and values again (a page that reloaded, a check)
      "info" => with_plug(seg, sub, |p| ready(seg, sub, p)),
      "loadPreset" => {
        let kind = v["kind"].as_u64().unwrap_or(0) as u32;
        let (loc, key) = (v["location"].as_str().map(str::to_string), v["loadKey"].as_str().map(str::to_string));
        let class = v["pluginId"].as_str().unwrap_or("").to_string();
        with_plug(seg, sub, |p| {
          let ok = match &p.vst {
            Some(x) => loc.as_deref().is_some_and(|l| x.load_preset(l, &class)),
            None => unsafe { presets::load(p.plugin, kind, loc.as_deref(), key.as_deref()) },
          };
          if ok {
            ready(seg, sub, p);
          } else {
            out(json!({"ev": "error", "seg": seg, "sub": sub, "msg": "the plugin did not load the preset"}));
          }
        });
        mark(seg, sub);
      }
      _ => {}
    }
  }
}

fn seg_of(seg: u64) -> Option<Arc<Seg>> {
  MAIN.with(|m| m.borrow().segs.get(&seg).cloned())
}

fn with_plug(seg: u64, sub: usize, f: impl FnOnce(&Plug)) {
  if let Some(s) = seg_of(seg) {
    if let Some(Some(p)) = s.plugs.get(sub) {
      f(p);
    }
  }
}

fn mark(seg: u64, sub: usize) {
  MAIN.with(|m| m.borrow_mut().dirty.insert((seg, sub), Instant::now()));
}

fn ready(seg: u64, sub: usize, p: &Plug) {
  out(json!({"ev": "ready", "seg": seg, "sub": sub, "name": p.name, "latency": p.latency(), "hasGui": p.has_gui(), "params": p.params_info()}));
}

fn create(seg: u64, v: &Value) {
  // already there (sent twice): the one running stays
  if seg_of(seg).is_some() {
    return;
  }
  let map = match SegMap::open(v["shm"].as_str().unwrap_or("")) {
    Ok(m) => m,
    Err(e) => {
      out(json!({"ev": "error", "seg": seg, "sub": 0, "msg": e}));
      return;
    }
  };
  let rate = v["rate"].as_u64().unwrap_or(48000) as u32;
  let editor = v["editor"].as_bool().unwrap_or(false);
  let mut plugs = Vec::new();
  for (k, pv) in v["plugins"].as_array().into_iter().flatten().enumerate() {
    let path = pv["path"].as_str().unwrap_or("");
    let id = pv["pluginId"].as_str().unwrap_or("");
    match Plug::create(path, id, pv["title"].as_str().unwrap_or("")) {
      Ok(p) => {
        if let Some(st) = pv["state"].as_str().and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok()) {
          p.load_state(st);
        }
        p.bypass.store(pv["bypass"].as_bool().unwrap_or(false), Ordering::Relaxed);
        // an editor instance is not processing: never activated (its values go by flush)
        if !editor && !p.activate(rate) {
          out(json!({"ev": "error", "seg": seg, "sub": k, "msg": "the plugin did not activate"}));
        }
        let values: Vec<(u32, f64)> = pv["params"].as_object().into_iter().flatten().filter_map(|(k, x)| Some((k.parse().ok()?, x.as_f64()?))).collect();
        for (id, x) in values {
          p.set_param(id, x);
        }
        ready(seg, k, &p);
        plugs.push(Some(p));
      }
      Err(e) => {
        out(json!({"ev": "error", "seg": seg, "sub": k, "msg": e}));
        plugs.push(None);
      }
    }
  }
  let s = Arc::new(Seg { id: seg, map, plugs, auto_seen: std::array::from_fn(|_| std::sync::atomic::AtomicU32::new(0)) });
  s.publish_latency();
  s.map.header().ready.store(1, Ordering::Release);
  MAIN.with(|m| m.borrow_mut().segs.insert(seg, s.clone()));
  if !editor {
    SEGS.lock().unwrap().push(s);
  }
}

fn destroy(seg: u64) {
  let Some(s) = MAIN.with(|m| m.borrow_mut().segs.remove(&seg)) else { return };
  // stopped on the audio thread first (it still runs the segment for that)
  for p in s.plugs.iter().flatten() {
    if p.run.load(Ordering::Acquire) == plugin::RUN_PROCESSING {
      p.want_stop.store(true, Ordering::Release);
    }
  }
  let t = Instant::now();
  while s.plugs.iter().flatten().any(|p| p.run.load(Ordering::Acquire) == plugin::RUN_PROCESSING) && t.elapsed() < Duration::from_millis(300) {
    std::thread::sleep(Duration::from_millis(1));
  }
  SEGS.lock().unwrap().retain(|x| x.id != seg);
  for k in 0..s.plugs.len() {
    close_gui(seg, k, true);
  }
  MAIN.with(|m| m.borrow_mut().dirty.retain(|(sg, _), _| *sg != seg));
  // the audio thread may still hold a clone for its current pass
  let t = Instant::now();
  let mut s = s;
  loop {
    match Arc::try_unwrap(s) {
      Ok(x) => {
        drop(x);
        break;
      }
      Err(back) if t.elapsed() < Duration::from_millis(500) => {
        s = back;
        std::thread::sleep(Duration::from_millis(1));
      }
      // never freed under the audio thread: leaked instead
      Err(back) => {
        std::mem::forget(back);
        break;
      }
    }
  }
}

fn report_params(seg: u64, sub: usize, p: &Plug, vals: &[(u32, f64)]) {
  for (id, value) in vals {
    out(json!({"ev": "param", "seg": seg, "sub": sub, "id": id, "value": value, "text": p.value_text(*id, *value)}));
  }
  if !vals.is_empty() {
    mark(seg, sub);
  }
}

/// the plugins' flags: callbacks asked for, values moved, states to save, windows
fn flags() {
  let segs: Vec<Arc<Seg>> = MAIN.with(|m| m.borrow().segs.values().cloned().collect());
  for s in segs {
    for (k, p) in s.plugs.iter().enumerate() {
      let Some(p) = p else { continue };
      let h = &p.host;
      if h.callback.swap(false, Ordering::AcqRel) {
        p.on_main_thread();
      }
      if h.flush.swap(false, Ordering::AcqRel) && p.run.load(Ordering::Acquire) == plugin::RUN_INACTIVE {
        let back = p.flush(&[]);
        report_params(s.id, k, p, &back);
      }
      let moved: Vec<(u32, f64)> = std::mem::take(&mut *h.param_out.lock().unwrap());
      if !moved.is_empty() {
        // the last value of each parameter
        let mut last: Vec<(u32, f64)> = Vec::new();
        for (id, v) in moved.into_iter().rev() {
          if !last.iter().any(|(i, _)| *i == id) {
            last.push((id, v));
          }
        }
        report_params(s.id, k, p, &last);
      }
      if h.dirty.swap(false, Ordering::AcqRel) {
        mark(s.id, k);
      }
      if h.rescan.swap(false, Ordering::AcqRel) {
        ready(s.id, k, p);
      }
      if h.restart.swap(false, Ordering::AcqRel) && p.run.load(Ordering::Acquire) != plugin::RUN_INACTIVE {
        p.deactivate();
        p.activate(s.map.header().rate);
        ready(s.id, k, p);
        s.publish_latency();
      }
      if let Some((w, hgt)) = h.resize.lock().unwrap().take() {
        resize_window(s.id, k, w, hgt);
      }
      match h.gui_closed.swap(0, Ordering::AcqRel) {
        0 => {}
        2 => close_gui(s.id, k, true),
        _ => close_gui(s.id, k, false),
      }
    }
  }
}

/// states not saved since their plugin changed (after a pause in the changes)
fn save_dirty() {
  let due: Vec<(u64, usize)> = MAIN.with(|m| m.borrow().dirty.iter().filter(|(_, t)| t.elapsed() >= SAVE_AFTER).map(|(k, _)| *k).collect());
  for (seg, sub) in due {
    MAIN.with(|m| m.borrow_mut().dirty.remove(&(seg, sub)));
    with_plug(seg, sub, |p| {
      if let Some(data) = p.save_state() {
        out(json!({"ev": "state", "seg": seg, "sub": sub, "data": base64::engine::general_purpose::STANDARD.encode(data)}));
      }
    });
  }
}

// ---------------------------------------------------------------- windows

const CLASS: PCWSTR = windows::core::w!("CueRiderFxHostWindow");

fn register_class() {
  unsafe {
    let inst = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).unwrap_or_default();
    let wc = WNDCLASSW {
      lpfnWndProc: Some(wndproc),
      hInstance: inst.into(),
      lpszClassName: CLASS,
      hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
      hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH((windows::Win32::Graphics::Gdi::COLOR_WINDOW.0 + 1) as isize as *mut _),
      ..Default::default()
    };
    RegisterClassW(&wc);
  }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
  match msg {
    WM_CLOSE => {
      if let Some((seg, sub)) = MAIN.with(|m| m.borrow().windows.get(&(hwnd.0 as isize)).copied()) {
        close_gui(seg, sub, false);
      } else {
        let _ = DestroyWindow(hwnd);
      }
      LRESULT(0)
    }
    WM_SIZE => {
      if let Some((seg, sub)) = MAIN.with(|m| m.borrow().windows.get(&(hwnd.0 as isize)).copied()) {
        let (mut w, mut h) = ((lp.0 & 0xffff) as u32, ((lp.0 >> 16) & 0xffff) as u32);
        with_plug(seg, sub, |p| {
          if let Some(v) = &p.vst {
            v.view_resized(w, h);
            return;
          }
          let g = &*p.gui;
          if g.can_resize.is_some_and(|c| c(p.plugin)) {
            if let Some(adj) = g.adjust_size {
              adj(p.plugin, &mut w, &mut h);
            }
            if let Some(set) = g.set_size {
              set(p.plugin, w, h);
            }
          }
        });
      }
      LRESULT(0)
    }
    _ => DefWindowProcW(hwnd, msg, wp, lp),
  }
}

/// window size for a client area of w × h
fn outer_size(w: u32, h: u32, style: WINDOW_STYLE) -> (i32, i32) {
  let mut r = RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 };
  unsafe {
    let _ = AdjustWindowRectEx(&mut r, style, false, WS_EX_APPWINDOW);
  }
  (r.right - r.left, r.bottom - r.top)
}

fn open_gui(seg: u64, sub: usize) {
  // already open: brought forward
  if let Some(w) = MAIN.with(|m| m.borrow().open.get(&(seg, sub)).copied()) {
    if let Some(hwnd) = w {
      unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
      }
    }
    return;
  }
  let Some(s) = seg_of(seg) else { return };
  let Some(Some(p)) = s.plugs.get(sub) else { return };
  if let Some(v) = &p.vst {
    return open_vst_gui(seg, sub, p, v);
  }
  if p.gui.is_null() {
    out(json!({"ev": "error", "seg": seg, "sub": sub, "msg": "this plugin has no window"}));
    return;
  }
  use clap_sys::ext::gui::{clap_window, clap_window_handle, CLAP_WINDOW_API_WIN32};
  unsafe {
    let g = &*p.gui;
    let api = CLAP_WINDOW_API_WIN32.as_ptr();
    let embedded = g.is_api_supported.is_some_and(|f| f(p.plugin, api, false));
    if !embedded {
      // only a floating window: the plugin's own
      if g.is_api_supported.is_some_and(|f| f(p.plugin, api, true)) && g.create.is_some_and(|c| c(p.plugin, api, true)) {
        let title = std::ffi::CString::new(p.title.clone()).unwrap_or_default();
        if let Some(t) = g.suggest_title {
          t(p.plugin, title.as_ptr());
        }
        if let Some(show) = g.show {
          show(p.plugin);
        }
        MAIN.with(|m| m.borrow_mut().open.insert((seg, sub), None));
        out(json!({"ev": "opened", "seg": seg, "sub": sub}));
      } else {
        out(json!({"ev": "error", "seg": seg, "sub": sub, "msg": "the plugin's window could not be opened"}));
      }
      return;
    }
    if !g.create.is_some_and(|c| c(p.plugin, api, false)) {
      out(json!({"ev": "error", "seg": seg, "sub": sub, "msg": "the plugin's window could not be opened"}));
      return;
    }
    let resizable = g.can_resize.is_some_and(|c| c(p.plugin));
    let style = if resizable { WS_OVERLAPPEDWINDOW } else { WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX };
    let inst = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).unwrap_or_default();
    let title = if p.title.is_empty() { p.name.clone() } else { p.title.clone() };
    let Ok(hwnd) = CreateWindowExW(WS_EX_APPWINDOW, CLASS, &HSTRING::from(title), style, CW_USEDEFAULT, CW_USEDEFAULT, 400, 300, None, None, Some(inst.into()), None) else {
      if let Some(d) = g.destroy {
        d(p.plugin);
      }
      return;
    };
    let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd);
    if let Some(sc) = g.set_scale {
      sc(p.plugin, dpi.max(96) as f64 / 96.0);
    }
    let (mut w, mut h) = (400u32, 300u32);
    if let Some(gs) = g.get_size {
      gs(p.plugin, &mut w, &mut h);
    }
    let (ow, oh) = outer_size(w, h, style);
    let _ = SetWindowPos(hwnd, None, 0, 0, ow, oh, SWP_NOMOVE | SWP_NOZORDER);
    let win = clap_window { api, specific: clap_window_handle { win32: hwnd.0 } };
    if let Some(sp) = g.set_parent {
      sp(p.plugin, &win);
    }
    if let Some(show) = g.show {
      show(p.plugin);
    }
    MAIN.with(|m| {
      let mut m = m.borrow_mut();
      m.windows.insert(hwnd.0 as isize, (seg, sub));
      m.open.insert((seg, sub), Some(hwnd));
    });
    let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
    let _ = SetForegroundWindow(hwnd);
    out(json!({"ev": "opened", "seg": seg, "sub": sub}));
  }
}

/// a VST3 plugin's view in a window of ours
fn open_vst_gui(seg: u64, sub: usize, p: &Plug, v: &vst3::Vst) {
  unsafe {
    let inst = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).unwrap_or_default();
    let title = if p.title.is_empty() { p.name.clone() } else { p.title.clone() };
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let Ok(hwnd) = CreateWindowExW(WS_EX_APPWINDOW, CLASS, &HSTRING::from(title), style, CW_USEDEFAULT, CW_USEDEFAULT, 400, 300, None, None, Some(inst.into()), None) else {
      return;
    };
    let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd);
    let Some((w, h, resizable)) = v.open_view(hwnd.0, dpi.max(96) as f32 / 96.0) else {
      let _ = DestroyWindow(hwnd);
      out(json!({"ev": "error", "seg": seg, "sub": sub, "msg": "the plugin's window could not be opened"}));
      return;
    };
    // a view that resizes: a window that does
    let style = if resizable { WS_OVERLAPPEDWINDOW } else { style };
    let _ = SetWindowLongW(hwnd, GWL_STYLE, style.0 as i32);
    MAIN.with(|m| {
      let mut m = m.borrow_mut();
      m.windows.insert(hwnd.0 as isize, (seg, sub));
      m.open.insert((seg, sub), Some(hwnd));
    });
    let (ow, oh) = outer_size(w, h, style);
    let _ = SetWindowPos(hwnd, None, 0, 0, ow, oh, SWP_NOMOVE | SWP_NOZORDER | SWP_FRAMECHANGED);
    let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
    let _ = SetForegroundWindow(hwnd);
    out(json!({"ev": "opened", "seg": seg, "sub": sub}));
  }
}

fn resize_window(seg: u64, sub: usize, w: u32, h: u32) {
  if let Some(Some(hwnd)) = MAIN.with(|m| m.borrow().open.get(&(seg, sub)).copied()) {
    unsafe {
      let style = WINDOW_STYLE(GetWindowLongW(hwnd, GWL_STYLE) as u32);
      let (ow, oh) = outer_size(w, h, style);
      let _ = SetWindowPos(hwnd, None, 0, 0, ow, oh, SWP_NOMOVE | SWP_NOZORDER);
    }
  }
}

/// the plugin's window goes (`destroyed`: the plugin already let go of its side)
fn close_gui(seg: u64, sub: usize, destroyed: bool) {
  let Some(w) = MAIN.with(|m| m.borrow_mut().open.remove(&(seg, sub))) else { return };
  with_plug(seg, sub, |p| unsafe {
    if let Some(v) = &p.vst {
      v.close_view();
      return;
    }
    let g = &*p.gui;
    if !destroyed {
      if let Some(hide) = g.hide {
        hide(p.plugin);
      }
    }
    if let Some(d) = g.destroy {
      d(p.plugin);
    }
  });
  if let Some(hwnd) = w {
    MAIN.with(|m| m.borrow_mut().windows.remove(&(hwnd.0 as isize)));
    unsafe {
      let _ = DestroyWindow(hwnd);
    }
  }
  out(json!({"ev": "closed", "seg": seg, "sub": sub}));
}
