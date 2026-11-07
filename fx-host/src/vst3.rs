//! VST3 effect plugins, next to the CLAP ones: the module (a `.vst3` bundle or file), its
//! component (processing) and edit controller (parameters, window), connected as the SDK
//! wants, driven through the same `Plug` the host uses for CLAP.
//!
//! Values: CueRider sees a stepped parameter in its steps (0…stepCount), any other one
//! normalised (0…1); the plugin always gets normalised values.
//!
//! Threads: everything on the main thread but `setProcessing` / `process`, which run on the
//! audio thread (as `start_processing` / `process` do for CLAP).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::Steinberg::Vst::IAttributeList_::AttrID;
use vst3::{Class, ComPtr, ComWrapper, Interface};

use crate::plugin::{wake_main, HostCtx, Work, MAXC, MAX_BLOCK, WM_FLAGS};

/// buses of a plugin it is given (main + sidechains, extra outputs)
const MAX_BUSES: usize = 8;
/// parameters changed in one block, at most
const MAX_QUEUES: usize = 64;

// ---------------------------------------------------------------- strings

fn utf16(s: &[u16]) -> String {
  let n = s.iter().position(|c| *c == 0).unwrap_or(s.len());
  String::from_utf16_lossy(&s[..n])
}

fn ascii(s: &[c_char]) -> String {
  let n = s.iter().position(|c| *c == 0).unwrap_or(s.len());
  String::from_utf8_lossy(&s[..n].iter().map(|c| *c as u8).collect::<Vec<u8>>()).into_owned()
}

fn write_utf16(src: &str, dst: &mut [u16]) {
  let mut n = 0;
  for (d, c) in dst.iter_mut().zip(src.encode_utf16()) {
    *d = c;
    n += 1;
  }
  if let Some(z) = dst.get_mut(n.min(dst.len().saturating_sub(1))) {
    *z = 0;
  }
}

/// a class id as text (CueRider's plugin id): 32 hex digits
pub fn cid_hex(cid: &TUID) -> String {
  cid.iter().map(|b| format!("{:02X}", *b as u8)).collect()
}

fn cid_of(hex: &str) -> Option<TUID> {
  if hex.len() != 32 {
    return None;
  }
  let mut out: TUID = [0; 16];
  for (i, o) in out.iter_mut().enumerate() {
    *o = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()? as c_char;
  }
  Some(out)
}

// ---------------------------------------------------------------- modules

pub struct Module {
  /// the plugin factory first: released before the library goes
  pub factory: ComPtr<IPluginFactory>,
  lib: libloading::Library,
}

impl Drop for Module {
  fn drop(&mut self) {
    unsafe {
      if let Ok(exit) = self.lib.get::<unsafe extern "system" fn() -> bool>(b"ExitDll\0") {
        exit();
      }
    }
  }
}

/// a `.vst3` path: the file itself, or the DLL inside a bundle folder
pub fn module_file(path: &str) -> PathBuf {
  let p = Path::new(path);
  if p.is_dir() {
    let name = p.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    p.join("Contents").join(if cfg!(target_pointer_width = "64") { "x86_64-win" } else { "x86-win" }).join(name)
  } else {
    p.to_path_buf()
  }
}

pub fn is_vst3(path: &str) -> bool {
  Path::new(path).extension().is_some_and(|e| e.eq_ignore_ascii_case("vst3"))
}

pub fn load_module(path: &str) -> Result<Module, String> {
  unsafe {
    let file = module_file(path);
    let lib = libloading::Library::new(&file).map_err(|e| format!("cannot load: {e}"))?;
    if let Ok(init) = lib.get::<unsafe extern "system" fn() -> bool>(b"InitDll\0") {
      if !init() {
        return Err("the plugin library did not start".into());
      }
    }
    let get = lib.get::<unsafe extern "system" fn() -> *mut IPluginFactory>(b"GetPluginFactory\0").map_err(|_| "not a VST3 plugin (no GetPluginFactory)".to_string())?;
    let factory = ComPtr::from_raw(get()).ok_or("no plugin factory")?;
    Ok(Module { factory, lib })
  }
}

thread_local! {
  /// loaded once each, kept for the life of the host (main thread)
  static MODULES: RefCell<HashMap<String, Arc<Module>>> = RefCell::new(HashMap::new());
}

fn open_module(path: &str) -> Result<Arc<Module>, String> {
  if let Some(m) = MODULES.with(|m| m.borrow().get(path).cloned()) {
    return Ok(m);
  }
  let m = Arc::new(load_module(path)?);
  MODULES.with(|x| x.borrow_mut().insert(path.to_string(), m.clone()));
  Ok(m)
}

const AUDIO_EFFECT_CLASS: &str = "Audio Module Class";

/// the effect classes a module has (scan)
pub fn describe(m: &Module) -> Vec<Value> {
  let mut out = Vec::new();
  unsafe {
    let mut finfo: PFactoryInfo = std::mem::zeroed();
    let vendor = if m.factory.getFactoryInfo(&mut finfo) == kResultOk { ascii(&finfo.vendor) } else { String::new() };
    let f2 = m.factory.cast::<IPluginFactory2>();
    for i in 0..m.factory.countClasses() {
      let mut info: PClassInfo = std::mem::zeroed();
      if m.factory.getClassInfo(i, &mut info) != kResultOk || ascii(&info.category) != AUDIO_EFFECT_CLASS {
        continue;
      }
      let (mut version, mut features, mut cvendor) = (String::new(), Vec::new(), String::new());
      if let Some(f2) = &f2 {
        let mut i2: PClassInfo2 = std::mem::zeroed();
        if f2.getClassInfo2(i, &mut i2) == kResultOk {
          version = ascii(&i2.version);
          cvendor = ascii(&i2.vendor);
          features = ascii(&i2.subCategories).split('|').filter(|s| !s.is_empty()).map(str::to_string).collect();
        }
      }
      // instruments are not effects here
      if features.iter().any(|f| f == "Instrument") && !features.iter().any(|f| f == "Fx") {
        continue;
      }
      out.push(json!({
        "id": cid_hex(&info.cid), "name": ascii(&info.name),
        "vendor": if cvendor.is_empty() { vendor.clone() } else { cvendor },
        "version": version, "description": "", "features": features, "format": "vst3",
      }));
    }
  }
  out
}

// ---------------------------------------------------------------- presets (.vstpreset)

/// where VST3 presets are kept: the user's, then the shared (factory) ones
fn preset_dirs() -> Vec<(PathBuf, bool)> {
  let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
  let mut v = Vec::new();
  if let Some(p) = env("USERPROFILE") {
    v.push((p.join("Documents").join("VST3 Presets"), false));
  }
  if let Some(p) = env("APPDATA") {
    v.push((p.join("VST3 Presets"), false));
  }
  if let Some(p) = env("PROGRAMDATA") {
    v.push((p.join("VST3 Presets"), true));
  }
  v
}

/// a .vstpreset: its class id (hex) and its chunks ("Comp" component state, "Cont"
/// controller state)
pub fn read_vstpreset(data: &[u8]) -> Option<(String, Vec<u8>, Vec<u8>)> {
  if data.get(..4)? != b"VST3" {
    return None;
  }
  let cid = std::str::from_utf8(data.get(8..40)?).ok()?.to_ascii_uppercase();
  let at = i64::from_le_bytes(data.get(40..48)?.try_into().ok()?) as usize;
  if data.get(at..at + 4)? != b"List" {
    return None;
  }
  let n = i32::from_le_bytes(data.get(at + 4..at + 8)?.try_into().ok()?).max(0) as usize;
  let (mut comp, mut cont) = (Vec::new(), Vec::new());
  for i in 0..n.min(64) {
    let e = at + 8 + i * 20;
    let id = data.get(e..e + 4)?;
    let off = i64::from_le_bytes(data.get(e + 4..e + 12)?.try_into().ok()?) as usize;
    let size = i64::from_le_bytes(data.get(e + 12..e + 20)?.try_into().ok()?) as usize;
    let body = data.get(off..off.checked_add(size)?)?.to_vec();
    match id {
      b"Comp" => comp = body,
      b"Cont" => cont = body,
      _ => {}
    }
  }
  Some((cid, comp, cont))
}

fn collect_presets(dir: &Path, cid: &str, factory: bool, out: &mut Vec<Value>, depth: usize) {
  if depth > 6 {
    return;
  }
  let Ok(rd) = std::fs::read_dir(dir) else { return };
  for e in rd.flatten() {
    let p = e.path();
    if p.is_dir() {
      collect_presets(&p, cid, factory, out, depth + 1);
    } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("vstpreset")) {
      // only the header is needed to know whose it is
      let mut head = [0u8; 40];
      let ok = std::fs::File::open(&p).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head)).is_ok();
      if ok && &head[..4] == b"VST3" && head[8..40].eq_ignore_ascii_case(cid.as_bytes()) {
        let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        out.push(json!({"name": name, "kind": 1, "location": p.to_string_lossy(), "loadKey": null, "factory": factory}));
      }
    }
  }
}

/// the presets of class `cid` (hex) on this computer
pub fn list_presets(cid: &str) -> Value {
  let mut out = Vec::new();
  for (d, factory) in preset_dirs() {
    collect_presets(&d, cid, factory, &mut out, 0);
  }
  out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
  json!({"presets": out, "error": ""})
}

// ---------------------------------------------------------------- host objects

/// IHostApplication: the context plugins are initialised with (it also makes messages)
struct HostApp;

impl Class for HostApp {
  type Interfaces = (IHostApplication,);
}

impl IHostApplicationTrait for HostApp {
  unsafe fn getName(&self, name: *mut String128) -> tresult {
    write_utf16("CueRider", &mut *name);
    kResultOk
  }
  unsafe fn createInstance(&self, cid: *mut TUID, iid: *mut TUID, obj: *mut *mut c_void) -> tresult {
    let (cid, iid) = (*cid, *iid);
    let is = |a: &TUID, g: &[u8; 16]| a.iter().zip(g).all(|(x, y)| *x as u8 == *y);
    if is(&cid, &IMessage::IID) && is(&iid, &IMessage::IID) {
      let m = ComWrapper::new(Message::default());
      if let Some(p) = m.to_com_ptr::<IMessage>() {
        *obj = p.into_raw() as *mut c_void;
        return kResultOk;
      }
    }
    if is(&cid, &IAttributeList::IID) && is(&iid, &IAttributeList::IID) {
      let a = ComWrapper::new(Attributes::default());
      if let Some(p) = a.to_com_ptr::<IAttributeList>() {
        *obj = p.into_raw() as *mut c_void;
        return kResultOk;
      }
    }
    *obj = std::ptr::null_mut();
    kResultFalse
  }
}

/// a message between a plugin's component and controller (made by the host for them)
#[derive(Default)]
struct Message {
  id: RefCell<Vec<u8>>,
  attrs: RefCell<Option<ComPtr<IAttributeList>>>,
}

impl Class for Message {
  type Interfaces = (IMessage,);
}

impl IMessageTrait for Message {
  unsafe fn getMessageID(&self) -> FIDString {
    let id = self.id.borrow();
    if id.is_empty() {
      c"".as_ptr()
    } else {
      id.as_ptr() as FIDString
    }
  }
  unsafe fn setMessageID(&self, id: FIDString) {
    let mut v = if id.is_null() { Vec::new() } else { std::ffi::CStr::from_ptr(id).to_bytes().to_vec() };
    v.push(0);
    *self.id.borrow_mut() = v;
  }
  unsafe fn getAttributes(&self) -> *mut IAttributeList {
    let mut a = self.attrs.borrow_mut();
    if a.is_none() {
      *a = ComWrapper::new(Attributes::default()).to_com_ptr::<IAttributeList>();
    }
    a.as_ref().map_or(std::ptr::null_mut(), |p| p.as_ptr())
  }
}

enum Attr {
  Int(i64),
  Float(f64),
  Text(Vec<u16>),
  Binary(Vec<u8>),
}

#[derive(Default)]
struct Attributes {
  map: RefCell<HashMap<Vec<u8>, Attr>>,
}

impl Class for Attributes {
  type Interfaces = (IAttributeList,);
}

unsafe fn key(id: AttrID) -> Vec<u8> {
  if id.is_null() {
    Vec::new()
  } else {
    std::ffi::CStr::from_ptr(id).to_bytes().to_vec()
  }
}

impl IAttributeListTrait for Attributes {
  unsafe fn setInt(&self, id: AttrID, value: int64) -> tresult {
    self.map.borrow_mut().insert(key(id), Attr::Int(value));
    kResultOk
  }
  unsafe fn getInt(&self, id: AttrID, value: *mut int64) -> tresult {
    match self.map.borrow().get(&key(id)) {
      Some(Attr::Int(v)) => {
        *value = *v;
        kResultOk
      }
      _ => kResultFalse,
    }
  }
  unsafe fn setFloat(&self, id: AttrID, value: f64) -> tresult {
    self.map.borrow_mut().insert(key(id), Attr::Float(value));
    kResultOk
  }
  unsafe fn getFloat(&self, id: AttrID, value: *mut f64) -> tresult {
    match self.map.borrow().get(&key(id)) {
      Some(Attr::Float(v)) => {
        *value = *v;
        kResultOk
      }
      _ => kResultFalse,
    }
  }
  unsafe fn setString(&self, id: AttrID, string: *const TChar) -> tresult {
    let mut v = Vec::new();
    if !string.is_null() {
      let mut p = string;
      while *p != 0 {
        v.push(*p as u16);
        p = p.add(1);
      }
    }
    v.push(0);
    self.map.borrow_mut().insert(key(id), Attr::Text(v));
    kResultOk
  }
  unsafe fn getString(&self, id: AttrID, string: *mut TChar, size: uint32) -> tresult {
    match self.map.borrow().get(&key(id)) {
      Some(Attr::Text(v)) => {
        let n = (size as usize / 2).min(v.len());
        if n == 0 {
          return kResultFalse;
        }
        std::ptr::copy_nonoverlapping(v.as_ptr() as *const TChar, string, n);
        *string.add(n - 1) = 0;
        kResultOk
      }
      _ => kResultFalse,
    }
  }
  unsafe fn setBinary(&self, id: AttrID, data: *const c_void, size: uint32) -> tresult {
    let v = if data.is_null() { Vec::new() } else { std::slice::from_raw_parts(data as *const u8, size as usize).to_vec() };
    self.map.borrow_mut().insert(key(id), Attr::Binary(v));
    kResultOk
  }
  unsafe fn getBinary(&self, id: AttrID, data: *mut *const c_void, size: *mut uint32) -> tresult {
    match self.map.borrow().get(&key(id)) {
      // the bytes stay in the list as long as it lives (what the SDK promises too)
      Some(Attr::Binary(v)) => {
        *data = v.as_ptr() as *const c_void;
        *size = v.len() as uint32;
        kResultOk
      }
      _ => kResultFalse,
    }
  }
}

/// IBStream over bytes in memory (states)
#[derive(Default)]
struct Stream {
  data: RefCell<Vec<u8>>,
  pos: Cell<usize>,
}

impl Class for Stream {
  type Interfaces = (IBStream,);
}

impl IBStreamTrait for Stream {
  unsafe fn read(&self, buffer: *mut c_void, n: int32, read: *mut int32) -> tresult {
    let d = self.data.borrow();
    let pos = self.pos.get().min(d.len());
    let k = (n.max(0) as usize).min(d.len() - pos);
    std::ptr::copy_nonoverlapping(d.as_ptr().add(pos), buffer as *mut u8, k);
    self.pos.set(pos + k);
    if !read.is_null() {
      *read = k as int32;
    }
    kResultOk
  }
  unsafe fn write(&self, buffer: *mut c_void, n: int32, written: *mut int32) -> tresult {
    let mut d = self.data.borrow_mut();
    let n = n.max(0) as usize;
    let pos = self.pos.get();
    if d.len() < pos + n {
      d.resize(pos + n, 0);
    }
    std::ptr::copy_nonoverlapping(buffer as *const u8, d.as_mut_ptr().add(pos), n);
    self.pos.set(pos + n);
    if !written.is_null() {
      *written = n as int32;
    }
    kResultOk
  }
  unsafe fn seek(&self, pos: int64, mode: int32, result: *mut int64) -> tresult {
    let len = self.data.borrow().len() as i64;
    let base = match mode {
      IBStream_::IStreamSeekMode_::kIBSeekCur => self.pos.get() as i64,
      IBStream_::IStreamSeekMode_::kIBSeekEnd => len,
      _ => 0,
    };
    let to = (base + pos).clamp(0, len);
    self.pos.set(to as usize);
    if !result.is_null() {
      *result = to;
    }
    kResultOk
  }
  unsafe fn tell(&self, pos: *mut int64) -> tresult {
    if !pos.is_null() {
      *pos = self.pos.get() as int64;
    }
    kResultOk
  }
}

fn stream(data: Vec<u8>) -> ComWrapper<Stream> {
  ComWrapper::new(Stream { data: RefCell::new(data), pos: Cell::new(0) })
}

/// one parameter's points in a block
struct Queue {
  id: Cell<u32>,
  points: RefCell<Vec<(i32, f64)>>,
}

impl Class for Queue {
  type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for Queue {
  unsafe fn getParameterId(&self) -> ParamID {
    self.id.get()
  }
  unsafe fn getPointCount(&self) -> int32 {
    self.points.borrow().len() as int32
  }
  unsafe fn getPoint(&self, index: int32, offset: *mut int32, value: *mut ParamValue) -> tresult {
    match self.points.borrow().get(index.max(0) as usize) {
      Some((o, v)) => {
        *offset = *o;
        *value = *v;
        kResultOk
      }
      None => kResultFalse,
    }
  }
  unsafe fn addPoint(&self, offset: int32, value: ParamValue, index: *mut int32) -> tresult {
    let mut p = self.points.borrow_mut();
    // no allocation on the audio thread: a full queue keeps its last value updated
    if p.len() < p.capacity() {
      p.push((offset, value));
    } else if let Some(last) = p.last_mut() {
      *last = (offset, value);
    }
    if !index.is_null() {
      *index = p.len() as int32 - 1;
    }
    kResultOk
  }
}

/// IParameterChanges: the parameters changed in a block (reused, made once)
struct Changes {
  queues: Vec<ComWrapper<Queue>>,
  used: Cell<usize>,
}

impl Class for Changes {
  type Interfaces = (IParameterChanges,);
}

impl Changes {
  fn new() -> ComWrapper<Changes> {
    let queues = (0..MAX_QUEUES).map(|_| ComWrapper::new(Queue { id: Cell::new(0), points: RefCell::new(Vec::with_capacity(16)) })).collect();
    ComWrapper::new(Changes { queues, used: Cell::new(0) })
  }
  fn clear(&self) {
    for q in &self.queues[..self.used.get()] {
      q.points.borrow_mut().clear();
    }
    self.used.set(0);
  }
  fn queue_for(&self, id: u32) -> Option<(usize, &ComWrapper<Queue>)> {
    let n = self.used.get();
    if let Some(i) = self.queues[..n].iter().position(|q| q.id.get() == id) {
      return Some((i, &self.queues[i]));
    }
    let q = self.queues.get(n)?;
    q.id.set(id);
    q.points.borrow_mut().clear();
    self.used.set(n + 1);
    Some((n, q))
  }
  /// a value at the start of the block
  fn set(&self, id: u32, value: f64) {
    if let Some((_, q)) = self.queue_for(id) {
      let mut p = q.points.borrow_mut();
      p.clear();
      p.push((0, value));
    }
  }
}

impl IParameterChangesTrait for Changes {
  unsafe fn getParameterCount(&self) -> int32 {
    self.used.get() as int32
  }
  unsafe fn getParameterData(&self, index: int32) -> *mut IParamValueQueue {
    if index < 0 || index as usize >= self.used.get() {
      return std::ptr::null_mut();
    }
    self.queues[index as usize].as_com_ref::<IParamValueQueue>().map_or(std::ptr::null_mut(), |r| r.as_ptr())
  }
  unsafe fn addParameterData(&self, id: *const ParamID, index: *mut int32) -> *mut IParamValueQueue {
    match self.queue_for(*id) {
      Some((i, q)) => {
        if !index.is_null() {
          *index = i as int32;
        }
        q.as_com_ref::<IParamValueQueue>().map_or(std::ptr::null_mut(), |r| r.as_ptr())
      }
      None => std::ptr::null_mut(),
    }
  }
}

/// what the component handler and the processing share
pub struct Shared {
  /// steps of each stepped parameter (others: normalised)
  steps: Mutex<HashMap<u32, i32>>,
  /// values the plugin's window set (normalised), for the processor's next block
  edits: Mutex<Vec<(u32, f64)>>,
}

impl Shared {
  fn plain(&self, id: u32, norm: f64) -> f64 {
    match self.steps.lock().unwrap().get(&id) {
      Some(&s) if s > 0 => (norm * s as f64).round(),
      _ => norm,
    }
  }
  fn norm(&self, id: u32, v: f64) -> f64 {
    match self.steps.lock().unwrap().get(&id) {
      Some(&s) if s > 0 => (v / s as f64).clamp(0.0, 1.0),
      _ => v.clamp(0.0, 1.0),
    }
  }
}

/// IComponentHandler: the controller telling the host about edits and restarts
struct Handler {
  host: *const HostCtx,
  shared: Arc<Shared>,
}

impl Class for Handler {
  type Interfaces = (IComponentHandler,);
}

impl IComponentHandlerTrait for Handler {
  unsafe fn beginEdit(&self, _id: ParamID) -> tresult {
    kResultOk
  }
  unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
    self.shared.edits.lock().unwrap().push((id, value));
    let h = &*self.host;
    h.param_out.lock().unwrap().push((id, self.shared.plain(id, value)));
    wake_main(WM_FLAGS);
    kResultOk
  }
  unsafe fn endEdit(&self, _id: ParamID) -> tresult {
    (*self.host).dirty.store(true, Ordering::Release);
    wake_main(WM_FLAGS);
    kResultOk
  }
  unsafe fn restartComponent(&self, flags: int32) -> tresult {
    let h = &*self.host;
    if flags & (RestartFlags_::kLatencyChanged | RestartFlags_::kReloadComponent | RestartFlags_::kIoChanged) as int32 != 0 {
      h.restart.store(true, Ordering::Release);
    }
    if flags & (RestartFlags_::kParamValuesChanged | RestartFlags_::kParamTitlesChanged) as int32 != 0 {
      h.rescan.store(true, Ordering::Release);
      h.dirty.store(true, Ordering::Release);
    }
    wake_main(WM_FLAGS);
    kResultOk
  }
}

/// IPlugFrame: the window the plugin's view lives in (it asks to be resized)
struct Frame {
  host: *const HostCtx,
}

impl Class for Frame {
  type Interfaces = (IPlugFrame,);
}

impl IPlugFrameTrait for Frame {
  unsafe fn resizeView(&self, _view: *mut IPlugView, size: *mut ViewRect) -> tresult {
    if size.is_null() {
      return kInvalidArgument;
    }
    let r = &*size;
    *(*self.host).resize.lock().unwrap() = Some(((r.right - r.left).max(1) as u32, (r.bottom - r.top).max(1) as u32));
    wake_main(WM_FLAGS);
    kResultOk
  }
}

// ---------------------------------------------------------------- the plugin

pub struct Vst {
  component: ComPtr<IComponent>,
  processor: ComPtr<IAudioProcessor>,
  controller: Option<ComPtr<IEditController>>,
  /// controller made apart from the component (terminated apart too)
  separate: bool,
  points: Option<(ComPtr<IConnectionPoint>, ComPtr<IConnectionPoint>)>,
  pub shared: Arc<Shared>,
  _app: ComWrapper<HostApp>,
  _handler: ComWrapper<Handler>,
  frame: ComWrapper<Frame>,
  view: RefCell<Option<ComPtr<IPlugView>>>,
  /// channels of each audio bus
  in_buses: Vec<u32>,
  out_buses: Vec<u32>,
  ins: ComWrapper<Changes>,
  outs: ComWrapper<Changes>,
  pub name: String,
  _module: Arc<Module>,
}

impl Vst {
  /// makes and initialises the class `id` (hex) of the module at `path` (main thread)
  pub fn create(path: &str, id: &str, host: *const HostCtx) -> Result<Vst, String> {
    let module = open_module(path)?;
    let cid = cid_of(id).ok_or_else(|| format!("bad VST3 class id {id}"))?;
    unsafe {
      let f = &module.factory;
      let mut name = String::new();
      for i in 0..f.countClasses() {
        let mut info: PClassInfo = std::mem::zeroed();
        if f.getClassInfo(i, &mut info) == kResultOk && info.cid == cid {
          name = ascii(&info.name);
        }
      }
      let mut obj = std::ptr::null_mut();
      if f.createInstance(cid.as_ptr(), IComponent::IID.as_ptr() as FIDString, &mut obj) != kResultOk || obj.is_null() {
        return Err(format!("plugin {id} not found in {path}"));
      }
      let component = ComPtr::from_raw(obj as *mut IComponent).ok_or("no component")?;
      let app = ComWrapper::new(HostApp);
      let ctx = app.to_com_ptr::<FUnknown>().ok_or("host context")?;
      if component.initialize(ctx.as_ptr()) != kResultOk {
        return Err("the plugin did not start".into());
      }
      let Some(processor) = component.cast::<IAudioProcessor>() else {
        component.terminate();
        return Err("not an audio effect (no processor)".into());
      };
      if processor.canProcessSampleSize(SymbolicSampleSizes_::kSample32 as int32) != kResultOk {
        component.terminate();
        return Err("the plugin does not process 32-bit samples".into());
      }
      // the controller: the component itself, or a class of its own
      let (controller, separate) = match component.cast::<IEditController>() {
        Some(c) => (Some(c), false),
        None => {
          let mut ccid: TUID = [0; 16];
          let mut made = None;
          if component.getControllerClassId(&mut ccid) == kResultOk {
            let mut o = std::ptr::null_mut();
            if f.createInstance(ccid.as_ptr(), IEditController::IID.as_ptr() as FIDString, &mut o) == kResultOk && !o.is_null() {
              if let Some(c) = ComPtr::from_raw(o as *mut IEditController) {
                if c.initialize(ctx.as_ptr()) == kResultOk {
                  made = Some(c);
                }
              }
            }
          }
          (made, true)
        }
      };
      // component ↔ controller messages
      let points = match (&controller, separate) {
        (Some(c), true) => match (component.cast::<IConnectionPoint>(), c.cast::<IConnectionPoint>()) {
          (Some(a), Some(b)) => {
            a.connect(b.as_ptr());
            b.connect(a.as_ptr());
            Some((a, b))
          }
          _ => None,
        },
        _ => None,
      };
      let shared = Arc::new(Shared { steps: Mutex::new(HashMap::new()), edits: Mutex::new(Vec::with_capacity(256)) });
      let handler = ComWrapper::new(Handler { host, shared: shared.clone() });
      if let Some(c) = &controller {
        // the controller learns the processor's state, then reports its edits to us
        let s = stream(Vec::new());
        if let Some(sp) = s.to_com_ptr::<IBStream>() {
          if component.getState(sp.as_ptr()) == kResultOk {
            s.pos.set(0);
            c.setComponentState(sp.as_ptr());
          }
        }
        if let Some(h) = handler.to_com_ptr::<IComponentHandler>() {
          c.setComponentHandler(h.as_ptr());
        }
      }
      // buses: the main ones on, the others off (they get silence / are not read)
      let buses = |dir: BusDirection| -> Vec<u32> {
        let n = component.getBusCount(MediaTypes_::kAudio as MediaType, dir).clamp(0, MAX_BUSES as i32);
        (0..n)
          .map(|i| {
            let mut b: BusInfo = std::mem::zeroed();
            if component.getBusInfo(MediaTypes_::kAudio as MediaType, dir, i, &mut b) == kResultOk {
              component.activateBus(MediaTypes_::kAudio as MediaType, dir, i, (i == 0) as TBool);
              (b.channelCount.max(0) as u32).min(MAXC as u32)
            } else {
              0
            }
          })
          .collect()
      };
      let in_buses = buses(BusDirections_::kInput as BusDirection);
      let out_buses = buses(BusDirections_::kOutput as BusDirection);
      let v = Vst {
        component,
        processor,
        controller,
        separate,
        points,
        shared,
        _app: app,
        _handler: handler,
        frame: ComWrapper::new(Frame { host }),
        view: RefCell::new(None),
        in_buses,
        out_buses,
        ins: Changes::new(),
        outs: Changes::new(),
        name,
        _module: module,
      };
      v.learn_steps();
      Ok(v)
    }
  }

  /// which parameters are stepped (and in how many steps)
  fn learn_steps(&self) {
    let Some(c) = &self.controller else { return };
    let mut m = self.shared.steps.lock().unwrap();
    m.clear();
    unsafe {
      for i in 0..c.getParameterCount() {
        let mut info: ParameterInfo = std::mem::zeroed();
        if c.getParameterInfo(i, &mut info) == kResultOk && info.stepCount > 0 {
          m.insert(info.id, info.stepCount);
        }
      }
    }
  }

  pub fn activate(&self, rate: u32) -> bool {
    unsafe {
      let mut setup = ProcessSetup {
        processMode: ProcessModes_::kRealtime as int32,
        symbolicSampleSize: SymbolicSampleSizes_::kSample32 as int32,
        maxSamplesPerBlock: MAX_BLOCK as int32,
        sampleRate: rate as f64,
      };
      if self.processor.setupProcessing(&mut setup) != kResultOk {
        return false;
      }
      self.component.setActive(1) == kResultOk
    }
  }

  pub fn deactivate(&self) {
    unsafe {
      self.component.setActive(0);
    }
  }

  pub fn start_processing(&self) -> bool {
    // kNotImplemented is fine: many plugins do not need it
    unsafe { self.processor.setProcessing(1) != kResultFalse }
  }

  pub fn stop_processing(&self) {
    unsafe {
      self.processor.setProcessing(0);
    }
  }

  pub fn latency(&self) -> u32 {
    unsafe { self.processor.getLatencySamples() }
  }

  pub fn has_gui(&self) -> bool {
    self.controller.is_some()
  }

  pub fn rescan(&self) {
    self.learn_steps();
  }

  pub fn params_info(&self) -> Vec<Value> {
    let Some(c) = &self.controller else { return Vec::new() };
    use clap_sys::ext::params::*;
    let mut out = Vec::new();
    unsafe {
      for i in 0..c.getParameterCount() {
        let mut info: ParameterInfo = std::mem::zeroed();
        if c.getParameterInfo(i, &mut info) != kResultOk {
          continue;
        }
        let f = info.flags;
        let has = |k: i32| f & k != 0;
        let mut flags = 0u32;
        if info.stepCount > 0 {
          flags |= CLAP_PARAM_IS_STEPPED;
        }
        if has(ParameterInfo_::ParameterFlags_::kIsReadOnly as i32) {
          flags |= CLAP_PARAM_IS_READONLY;
        }
        if has(ParameterInfo_::ParameterFlags_::kIsHidden as i32) {
          flags |= CLAP_PARAM_IS_HIDDEN;
        }
        if has(ParameterInfo_::ParameterFlags_::kIsBypass as i32) {
          flags |= CLAP_PARAM_IS_BYPASS;
        }
        if has(ParameterInfo_::ParameterFlags_::kCanAutomate as i32) {
          flags |= CLAP_PARAM_IS_AUTOMATABLE;
        }
        let max = if info.stepCount > 0 { info.stepCount as f64 } else { 1.0 };
        let units = utf16(&info.units);
        out.push(json!({
          "id": info.id,
          "name": utf16(&info.title),
          "module": units,
          "min": 0.0, "max": max,
          "default": self.shared.plain(info.id, info.defaultNormalizedValue),
          "value": self.shared.plain(info.id, c.getParamNormalized(info.id)),
          "flags": flags,
        }));
      }
    }
    out
  }

  pub fn value_text(&self, id: u32, value: f64) -> Option<String> {
    let c = self.controller.as_ref()?;
    unsafe {
      let mut s: String128 = [0; 128];
      if c.getParamStringByValue(id, self.shared.norm(id, value), &mut s) != kResultOk {
        return None;
      }
      Some(utf16(&s))
    }
  }

  /// "VST3" + component state + controller state (each with its length)
  pub fn save_state(&self) -> Option<Vec<u8>> {
    unsafe {
      let comp = stream(Vec::new());
      let cp = comp.to_com_ptr::<IBStream>()?;
      if self.component.getState(cp.as_ptr()) != kResultOk {
        return None;
      }
      let ctrl = stream(Vec::new());
      if let (Some(c), Some(sp)) = (&self.controller, ctrl.to_com_ptr::<IBStream>()) {
        if self.separate {
          c.getState(sp.as_ptr());
        }
      }
      let (a, b) = (comp.data.borrow().clone(), ctrl.data.borrow().clone());
      let mut out = b"VST3".to_vec();
      out.extend_from_slice(&(a.len() as u32).to_le_bytes());
      out.extend_from_slice(&a);
      out.extend_from_slice(&(b.len() as u32).to_le_bytes());
      out.extend_from_slice(&b);
      Some(out)
    }
  }

  pub fn load_state(&self, data: Vec<u8>) -> bool {
    let part = |at: usize| -> Option<(Vec<u8>, usize)> {
      let n = u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize;
      Some((data.get(at + 4..at + 4 + n)?.to_vec(), at + 4 + n))
    };
    if data.get(..4) != Some(b"VST3") {
      return false;
    }
    let Some((comp, next)) = part(4) else { return false };
    let ctrl = part(next).map(|(b, _)| b).unwrap_or_default();
    unsafe {
      let s = stream(comp.clone());
      let Some(sp) = s.to_com_ptr::<IBStream>() else { return false };
      if self.component.setState(sp.as_ptr()) != kResultOk {
        return false;
      }
      if let Some(c) = &self.controller {
        let s2 = stream(comp);
        if let Some(p) = s2.to_com_ptr::<IBStream>() {
          c.setComponentState(p.as_ptr());
        }
        if self.separate && !ctrl.is_empty() {
          let s3 = stream(ctrl);
          if let Some(p) = s3.to_com_ptr::<IBStream>() {
            c.setState(p.as_ptr());
          }
        }
      }
    }
    self.learn_steps();
    true
  }

  /// a .vstpreset file of this class: its states into the plugin
  pub fn load_preset(&self, path: &str, cid: &str) -> bool {
    let Ok(data) = std::fs::read(path) else { return false };
    let Some((id, comp, cont)) = read_vstpreset(&data) else { return false };
    if !id.eq_ignore_ascii_case(cid) || comp.is_empty() {
      return false;
    }
    let mut blob = b"VST3".to_vec();
    blob.extend_from_slice(&(comp.len() as u32).to_le_bytes());
    blob.extend_from_slice(&comp);
    blob.extend_from_slice(&(cont.len() as u32).to_le_bytes());
    blob.extend_from_slice(&cont);
    self.load_state(blob)
  }

  /// a value set from CueRider: the controller now (main thread); the processor gets it with
  /// the next block (the caller queues it)
  pub fn set_controller(&self, id: u32, value: f64) -> f64 {
    let n = self.shared.norm(id, value);
    if let Some(c) = &self.controller {
      unsafe {
        c.setParamNormalized(id, n);
      }
    }
    n
  }

  /// one block on the audio thread (`pending`: CueRider's values, in its units)
  pub fn process(&self, work: &mut Work, ch: usize, n: usize, pending: &mut Vec<(u32, f64)>, host: &HostCtx) {
    unsafe {
      self.ins.clear();
      for (id, v) in pending.drain(..) {
        self.ins.set(id, self.shared.norm(id, v));
      }
      if let Ok(mut e) = self.shared.edits.try_lock() {
        for (id, v) in e.drain(..) {
          self.ins.set(id, v);
        }
      }
      self.outs.clear();
      let mut in_ptrs: [[*mut f32; MAXC]; MAX_BUSES] = [[std::ptr::null_mut(); MAXC]; MAX_BUSES];
      let mut out_ptrs: [[*mut f32; MAXC]; MAX_BUSES] = [[std::ptr::null_mut(); MAXC]; MAX_BUSES];
      let mut in_bufs: [AudioBusBuffers; MAX_BUSES] = std::mem::zeroed();
      let mut out_bufs: [AudioBusBuffers; MAX_BUSES] = std::mem::zeroed();
      let (ni, no) = (self.in_buses.len(), self.out_buses.len());
      for (b, &cc) in self.in_buses.iter().enumerate() {
        for c in 0..cc as usize {
          in_ptrs[b][c] = if b == 0 { work.a[c.min(ch - 1)].as_mut_ptr() } else { work.silence.as_mut_ptr() };
        }
        in_bufs[b].numChannels = cc as int32;
        in_bufs[b].__field0.channelBuffers32 = in_ptrs[b].as_mut_ptr();
      }
      for (b, &cc) in self.out_buses.iter().enumerate() {
        for c in 0..cc as usize {
          out_ptrs[b][c] = if b == 0 { work.b[c].as_mut_ptr() } else { work.spare[c].as_mut_ptr() };
        }
        out_bufs[b].numChannels = cc as int32;
        out_bufs[b].__field0.channelBuffers32 = out_ptrs[b].as_mut_ptr();
      }
      let ic = self.ins.as_com_ref::<IParameterChanges>().map_or(std::ptr::null_mut(), |r| r.as_ptr());
      let oc = self.outs.as_com_ref::<IParameterChanges>().map_or(std::ptr::null_mut(), |r| r.as_ptr());
      let mut data = ProcessData {
        processMode: ProcessModes_::kRealtime as int32,
        symbolicSampleSize: SymbolicSampleSizes_::kSample32 as int32,
        numSamples: n as int32,
        numInputs: ni as int32,
        numOutputs: no as int32,
        inputs: in_bufs.as_mut_ptr(),
        outputs: out_bufs.as_mut_ptr(),
        inputParameterChanges: ic,
        outputParameterChanges: oc,
        inputEvents: std::ptr::null_mut(),
        outputEvents: std::ptr::null_mut(),
        processContext: std::ptr::null_mut(),
      };
      if self.processor.process(&mut data) != kResultOk {
        return;
      }
      // out: the main bus back onto our channels (stereo → mono: their mean)
      if no > 0 && n > 0 {
        let oc = self.out_buses[0] as usize;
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
      // values the processor moved (meters, automation it makes)
      let used = self.outs.used.get();
      if used > 0 {
        if let Ok(mut q) = host.param_out.try_lock() {
          for qd in &self.outs.queues[..used] {
            if let Some((_, v)) = qd.points.borrow().last() {
              q.push((qd.id.get(), self.shared.plain(qd.id.get(), *v)));
            }
          }
        }
        wake_main(WM_FLAGS);
      }
    }
  }

  // ---------------------------------------------------------------- window

  /// the plugin's view, made and attached to `hwnd`; its size (and whether it resizes)
  pub fn open_view(&self, hwnd: *mut c_void, scale: f32) -> Option<(u32, u32, bool)> {
    let c = self.controller.as_ref()?;
    unsafe {
      let view = ComPtr::from_raw(c.createView(ViewType::kEditor))?;
      if view.isPlatformTypeSupported(kPlatformTypeHWND) != kResultOk {
        return None;
      }
      if let Some(f) = self.frame.to_com_ptr::<IPlugFrame>() {
        view.setFrame(f.as_ptr());
      }
      if let Some(sc) = view.cast::<IPlugViewContentScaleSupport>() {
        sc.setContentScaleFactor(scale);
      }
      let mut r: ViewRect = std::mem::zeroed();
      view.getSize(&mut r);
      if view.attached(hwnd, kPlatformTypeHWND) != kResultOk {
        view.setFrame(std::ptr::null_mut());
        return None;
      }
      // some views know their size only once attached
      let mut after: ViewRect = std::mem::zeroed();
      if view.getSize(&mut after) == kResultOk && after.right - after.left > 0 && after.bottom - after.top > 0 {
        r = after;
      }
      let resizable = view.canResize() == kResultTrue;
      *self.view.borrow_mut() = Some(view);
      Some(((r.right - r.left).max(100) as u32, (r.bottom - r.top).max(50) as u32, resizable))
    }
  }

  /// the window's client area changed: the view follows (what it accepts)
  pub fn view_resized(&self, w: u32, h: u32) {
    if let Some(v) = self.view.borrow().as_ref() {
      unsafe {
        let mut r = ViewRect { left: 0, top: 0, right: w as int32, bottom: h as int32 };
        if v.canResize() == kResultTrue {
          v.checkSizeConstraint(&mut r);
        }
        v.onSize(&mut r);
      }
    }
  }

  pub fn close_view(&self) {
    if let Some(v) = self.view.borrow_mut().take() {
      unsafe {
        v.removed();
        v.setFrame(std::ptr::null_mut());
      }
    }
  }
}

impl Drop for Vst {
  fn drop(&mut self) {
    self.close_view();
    unsafe {
      if let Some((a, b)) = &self.points {
        a.disconnect(b.as_ptr());
        b.disconnect(a.as_ptr());
      }
      if let Some(c) = &self.controller {
        c.setComponentHandler(std::ptr::null_mut());
        if self.separate {
          c.terminate();
        }
      }
      self.component.terminate();
    }
  }
}

/// a host context the tests can make
#[cfg(test)]
pub fn test_state_roundtrip() -> bool {
  let s = stream(Vec::new());
  unsafe {
    let Some(p) = s.to_com_ptr::<IBStream>() else { return false };
    let mut buf = [1u8, 2, 3];
    let mut n = 0;
    p.write(buf.as_mut_ptr() as *mut c_void, 3, &mut n);
    let mut at = 0;
    p.seek(0, IBStream_::IStreamSeekMode_::kIBSeekSet, &mut at);
    let mut back = [0u8; 3];
    p.read(back.as_mut_ptr() as *mut c_void, 3, &mut n);
    back == [1, 2, 3] && n == 3 && at == 0
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn ids_and_paths() {
    let cid: TUID = [0x12, 0x34, 0x56, 0x78, -1i8 as c_char, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
    let hex = cid_hex(&cid);
    assert_eq!(hex, "12345678FF000102030405060708090A");
    assert_eq!(cid_of(&hex), Some(cid));
    assert_eq!(cid_of("XYZ"), None);
    assert!(is_vst3(r"C:\Program Files\Common Files\VST3\A.VST3") && !is_vst3("a.clap"));
    assert!(test_state_roundtrip());
  }

  #[test]
  fn reads_a_vstpreset() {
    // header, two chunks, chunk list
    let cid = "54545356356474616472206E6F766100";
    let mut d = b"VST3".to_vec();
    d.extend_from_slice(&1i32.to_le_bytes());
    d.extend_from_slice(cid.as_bytes());
    let list_at = 48 + 3 + 2;
    d.extend_from_slice(&(list_at as i64).to_le_bytes());
    d.extend_from_slice(&[1, 2, 3]);
    d.extend_from_slice(&[9, 9]);
    d.extend_from_slice(b"List");
    d.extend_from_slice(&2i32.to_le_bytes());
    for (id, off, size) in [(b"Comp", 48i64, 3i64), (b"Cont", 51, 2)] {
      d.extend_from_slice(id);
      d.extend_from_slice(&off.to_le_bytes());
      d.extend_from_slice(&size.to_le_bytes());
    }
    assert_eq!(read_vstpreset(&d), Some((cid.to_string(), vec![1, 2, 3], vec![9, 9])));
    assert_eq!(read_vstpreset(b"nope"), None);
  }

  #[test]
  fn values_in_steps_or_normalised() {
    let s = Shared { steps: Mutex::new(HashMap::from([(7, 4)])), edits: Mutex::new(Vec::new()) };
    assert_eq!(s.plain(7, 0.5), 2.0);
    assert_eq!(s.norm(7, 3.0), 0.75);
    assert_eq!(s.plain(1, 0.3), 0.3);
    assert_eq!(s.norm(1, 2.0), 1.0);
  }

  /// a real VST3 effect, if one is installed (`CUERIDER_VST3=path\to\X.vst3`)
  #[test]
  #[ignore]
  fn an_installed_plugin_loads_and_processes() {
    let Ok(path) = std::env::var("CUERIDER_VST3") else { return };
    let m = load_module(&path).expect("module");
    let classes = describe(&m);
    eprintln!("{classes:?}");
    let id = classes[0]["id"].as_str().unwrap().to_string();
    let host = crate::plugin::Plug::create(&path, &id, "test").expect("plugin");
    assert!(host.activate(48000));
    let mut work = Work::new();
    for c in 0..2 {
      work.a[c][..256].fill(0.25);
    }
    for _ in 0..4 {
      host.process(&mut work, 2, 256);
    }
    eprintln!("latency {} params {}", host.latency(), host.params_info().len());
    let st = host.save_state().expect("state");
    assert!(host.load_state(st.clone()));
    // the same state as a .vstpreset file, loaded back
    let n = |at: usize| u32::from_le_bytes(st[at..at + 4].try_into().unwrap()) as usize;
    let comp = st[8..8 + n(4)].to_vec();
    let mut f = b"VST3".to_vec();
    f.extend_from_slice(&1i32.to_le_bytes());
    f.extend_from_slice(id.as_bytes());
    let list = 48 + comp.len();
    f.extend_from_slice(&(list as i64).to_le_bytes());
    f.extend_from_slice(&comp);
    f.extend_from_slice(b"List");
    f.extend_from_slice(&1i32.to_le_bytes());
    f.extend_from_slice(b"Comp");
    f.extend_from_slice(&48i64.to_le_bytes());
    f.extend_from_slice(&(comp.len() as i64).to_le_bytes());
    let file = std::env::temp_dir().join("cuerider-test.vstpreset");
    std::fs::write(&file, f).unwrap();
    assert!(host.vst.as_ref().unwrap().load_preset(file.to_str().unwrap(), &id));
    assert!(!host.vst.as_ref().unwrap().load_preset(file.to_str().unwrap(), "00000000000000000000000000000000"));
    host.deactivate();
  }

  /// a real plugin's window, attached to a real window (`CUERIDER_VST3`, needs a desktop)
  #[test]
  #[ignore]
  fn an_installed_plugin_opens_its_window() {
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::*;
    let Ok(path) = std::env::var("CUERIDER_VST3") else { return };
    let m = load_module(&path).expect("module");
    let id = describe(&m)[0]["id"].as_str().unwrap().to_string();
    let host = crate::plugin::Plug::create(&path, &id, "test").expect("plugin");
    let v = host.vst.as_ref().unwrap();
    unsafe {
      let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("VST3 test"), WS_OVERLAPPEDWINDOW | WS_VISIBLE, 100, 100, 400, 300, None, None, None, None).expect("window");
      let (w, h, resizable) = v.open_view(hwnd.0, 1.0).expect("the plugin's view");
      eprintln!("view {w}×{h}, resizable {resizable}");
      assert!(w >= 100 && h >= 50);
      let t = std::time::Instant::now();
      let mut msg = MSG::default();
      while t.elapsed() < std::time::Duration::from_millis(800) {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
          let _ = TranslateMessage(&msg);
          DispatchMessageW(&msg);
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
      }
      v.view_resized(w, h);
      // the plugin's own child window is there
      assert!(FindWindowExW(Some(hwnd), None, None, None).is_ok_and(|c| !c.0.is_null()), "no child window");
      v.close_view();
      let _ = DestroyWindow(hwnd);
    }
  }
}
