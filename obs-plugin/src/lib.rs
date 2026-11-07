//! CueRider plugin for OBS Studio: the "CueRider" source shows one CueRider video bus of
//! kind OBS, picture and sound.
//!
//! - picture: CueRider draws each frame into shared textures on the graphics card; the
//!   source opens them (gs_texture_open_shared) and draws the latest, with no copy
//! - sound: an audio bus whose device is "OBS · <bus>" writes into a shared ring; the
//!   source hands it to OBS's mixer (obs_source_output_audio)
//!
//! Written against libobs 32 (only the stable start of obs_source_info is used, so it
//! loads in OBS 30 and later). Linked to obs.dll by name: no OBS SDK needed to build.

mod shared;

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use shared::{AudioHeader, Header, View, AUDIO_MAGIC, BUFFERS, MAGIC, VERSION};

type Ptr = *mut c_void;

#[repr(C)]
struct SourceInfo {
  id: *const c_char,
  kind: i32,
  output_flags: u32,
  get_name: Option<unsafe extern "C" fn(Ptr) -> *const c_char>,
  create: Option<unsafe extern "C" fn(Ptr, Ptr) -> Ptr>,
  destroy: Option<unsafe extern "C" fn(Ptr)>,
  get_width: Option<unsafe extern "C" fn(Ptr) -> u32>,
  get_height: Option<unsafe extern "C" fn(Ptr) -> u32>,
  get_defaults: Option<unsafe extern "C" fn(Ptr)>,
  get_properties: Option<unsafe extern "C" fn(Ptr) -> Ptr>,
  update: Option<unsafe extern "C" fn(Ptr, Ptr)>,
  activate: Option<unsafe extern "C" fn(Ptr)>,
  deactivate: Option<unsafe extern "C" fn(Ptr)>,
  show: Option<unsafe extern "C" fn(Ptr)>,
  hide: Option<unsafe extern "C" fn(Ptr)>,
  video_tick: Option<unsafe extern "C" fn(Ptr, f32)>,
  video_render: Option<unsafe extern "C" fn(Ptr, Ptr)>,
}

#[repr(C)]
struct SourceAudio {
  data: [*const u8; 8],
  frames: u32,
  speakers: i32,
  format: i32,
  samples_per_sec: u32,
  timestamp: u64,
}

const OBS_SOURCE_TYPE_INPUT: i32 = 0;
const OBS_SOURCE_VIDEO: u32 = 1 << 0;
const OBS_SOURCE_AUDIO: u32 = 1 << 1;
const OBS_SOURCE_CUSTOM_DRAW: u32 = 1 << 3;
const OBS_COMBO_TYPE_LIST: i32 = 2;
const OBS_COMBO_FORMAT_STRING: i32 = 3;
const OBS_TEXT_INFO: i32 = 3;
const OBS_EFFECT_DEFAULT: i32 = 0;
const GS_BLEND_ONE: i32 = 1;
const GS_BLEND_INVSRCALPHA: i32 = 5;
const SPEAKERS_STEREO: i32 = 2;
const AUDIO_FORMAT_FLOAT: i32 = 4;

#[link(name = "obs", kind = "raw-dylib")]
extern "C" {
  fn obs_register_source_s(info: *const SourceInfo, size: usize);
  fn obs_data_get_string(data: Ptr, name: *const c_char) -> *const c_char;
  fn obs_data_set_default_string(data: Ptr, name: *const c_char, val: *const c_char);
  fn obs_properties_create() -> Ptr;
  fn obs_properties_add_list(props: Ptr, name: *const c_char, desc: *const c_char, kind: i32, format: i32) -> Ptr;
  fn obs_property_list_add_string(p: Ptr, name: *const c_char, val: *const c_char) -> usize;
  fn obs_properties_add_text(props: Ptr, name: *const c_char, desc: *const c_char, kind: i32) -> Ptr;
  fn obs_source_output_audio(source: Ptr, audio: *const SourceAudio);
  fn obs_get_base_effect(effect: i32) -> Ptr;
  fn obs_enter_graphics();
  fn obs_leave_graphics();
  fn gs_texture_open_shared(handle: u32) -> Ptr;
  fn gs_texture_destroy(tex: Ptr);
  fn gs_effect_get_param_by_name(effect: Ptr, name: *const c_char) -> Ptr;
  fn gs_effect_set_texture(param: Ptr, tex: Ptr);
  fn gs_effect_loop(effect: Ptr, technique: *const c_char) -> bool;
  fn gs_draw_sprite(tex: Ptr, flip: u32, width: u32, height: u32);
  fn gs_blend_state_push();
  fn gs_blend_state_pop();
  fn gs_blend_function(src: i32, dest: i32);
  fn os_gettime_ns() -> u64;
}

// ------------------------------------------------------------------ module

static mut MODULE: Ptr = std::ptr::null_mut();

#[no_mangle]
pub unsafe extern "C" fn obs_module_set_pointer(module: Ptr) {
  MODULE = module;
}

#[no_mangle]
pub unsafe extern "C" fn obs_current_module() -> Ptr {
  MODULE
}

/// the libobs API it needs: 30.0 (the start of obs_source_info it uses is older still)
#[no_mangle]
pub extern "C" fn obs_module_ver() -> u32 {
  30 << 24
}

#[no_mangle]
pub extern "C" fn obs_module_name() -> *const c_char {
  c"CueRider".as_ptr()
}

#[no_mangle]
pub extern "C" fn obs_module_description() -> *const c_char {
  c"Shows a CueRider video bus (picture and sound) as an OBS source".as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn obs_module_load() -> bool {
  let info = SourceInfo {
    id: c"cuerider_source".as_ptr(),
    kind: OBS_SOURCE_TYPE_INPUT,
    output_flags: OBS_SOURCE_VIDEO | OBS_SOURCE_AUDIO | OBS_SOURCE_CUSTOM_DRAW,
    get_name: Some(get_name),
    create: Some(create),
    destroy: Some(destroy),
    get_width: Some(get_width),
    get_height: Some(get_height),
    get_defaults: Some(get_defaults),
    get_properties: Some(get_properties),
    update: Some(update),
    activate: None,
    deactivate: None,
    show: None,
    hide: None,
    video_tick: Some(video_tick),
    video_render: Some(video_render),
  };
  obs_register_source_s(&info, std::mem::size_of::<SourceInfo>());
  true
}

// ------------------------------------------------------------------ source

/// what the graphics thread holds
struct Video {
  bus: String,
  frames: Option<View>,
  /// opened textures and the handles they came from
  textures: [Ptr; BUFFERS],
  handles: [u64; BUFFERS],
  width: u32,
  height: u32,
  last_try: Option<Instant>,
}

unsafe impl Send for Video {}

struct Source {
  obs: Ptr,
  video: Mutex<Video>,
  /// the bus the sound thread follows
  bus: Arc<Mutex<String>>,
  stop: Arc<AtomicBool>,
  audio: Option<thread::JoinHandle<()>>,
}

struct SendPtr(Ptr);
unsafe impl Send for SendPtr {}

fn setting(settings: Ptr, key: &CStr) -> String {
  unsafe {
    let v = obs_data_get_string(settings, key.as_ptr());
    if v.is_null() {
      String::new()
    } else {
      CStr::from_ptr(v).to_string_lossy().into_owned()
    }
  }
}

unsafe extern "C" fn get_name(_: Ptr) -> *const c_char {
  c"CueRider".as_ptr()
}

unsafe extern "C" fn get_defaults(settings: Ptr) {
  obs_data_set_default_string(settings, c"bus".as_ptr(), c"".as_ptr());
}

unsafe extern "C" fn create(settings: Ptr, obs: Ptr) -> Ptr {
  let bus = setting(settings, c"bus");
  let stop = Arc::new(AtomicBool::new(false));
  let shared_bus = Arc::new(Mutex::new(bus.clone()));
  let audio = {
    let (stop, bus, src) = (stop.clone(), shared_bus.clone(), SendPtr(obs));
    thread::Builder::new().name("cuerider-obs-audio".into()).spawn(move || audio_loop(src, bus, stop)).ok()
  };
  let s = Box::new(Source {
    obs,
    video: Mutex::new(Video { bus, frames: None, textures: [std::ptr::null_mut(); BUFFERS], handles: [0; BUFFERS], width: 1920, height: 1080, last_try: None }),
    bus: shared_bus,
    stop,
    audio,
  });
  Box::into_raw(s) as Ptr
}

unsafe extern "C" fn destroy(data: Ptr) {
  let mut s = Box::from_raw(data as *mut Source);
  s.stop.store(true, Ordering::Relaxed);
  if let Some(t) = s.audio.take() {
    let _ = t.join();
  }
  obs_enter_graphics();
  release_textures(&mut s.video.lock().unwrap());
  obs_leave_graphics();
}

unsafe extern "C" fn update(data: Ptr, settings: Ptr) {
  let s = &*(data as *const Source);
  let bus = setting(settings, c"bus");
  *s.bus.lock().unwrap() = bus.clone();
  let mut v = s.video.lock().unwrap();
  if v.bus != bus {
    v.bus = bus;
    v.frames = None;
    v.last_try = None;
  }
}

unsafe extern "C" fn get_properties(_: Ptr) -> Ptr {
  let props = obs_properties_create();
  let list = obs_properties_add_list(props, c"bus".as_ptr(), c"CueRider video bus".as_ptr(), OBS_COMBO_TYPE_LIST, OBS_COMBO_FORMAT_STRING);
  let buses = shared::buses();
  if buses.is_empty() {
    obs_property_list_add_string(list, c"— no OBS bus in CueRider —".as_ptr(), c"".as_ptr());
  }
  for (id, name) in buses {
    let (n, i) = (CString::new(if name.is_empty() { id.clone() } else { name }).unwrap_or_default(), CString::new(id).unwrap_or_default());
    obs_property_list_add_string(list, n.as_ptr(), i.as_ptr());
  }
  obs_properties_add_text(
    props,
    c"info".as_ptr(),
    c"In CueRider: Settings \xe2\x86\x92 Video \xe2\x86\x92 Add OBS. For the sound: an audio bus with the device \xe2\x80\x9cOBS \xc2\xb7 bus name\xe2\x80\x9d.".as_ptr(),
    OBS_TEXT_INFO,
  );
  props
}

unsafe extern "C" fn get_width(data: Ptr) -> u32 {
  (*(data as *const Source)).video.lock().unwrap().width
}

unsafe extern "C" fn get_height(data: Ptr) -> u32 {
  (*(data as *const Source)).video.lock().unwrap().height
}

/// textures opened from CueRider (graphics thread)
unsafe fn release_textures(v: &mut Video) {
  for t in v.textures.iter_mut() {
    if !t.is_null() {
      gs_texture_destroy(*t);
      *t = std::ptr::null_mut();
    }
  }
  v.handles = [0; BUFFERS];
}

/// a live header of the bus, opened when CueRider has it
fn header(v: &mut Video) -> Option<&Header> {
  if v.bus.is_empty() {
    return None;
  }
  if v.frames.is_none() {
    // look for it again at most once a second
    if v.last_try.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
      return None;
    }
    v.last_try = Some(Instant::now());
    v.frames = View::open(&shared::frames_name(&v.bus));
  }
  let ok = {
    let h = v.frames.as_ref()?.get::<Header>();
    h.magic == MAGIC && h.version == VERSION
  };
  if !ok {
    v.frames = None;
    return None;
  }
  v.frames.as_ref().map(|f| f.get::<Header>())
}

unsafe extern "C" fn video_tick(data: Ptr, _seconds: f32) {
  let s = &*(data as *const Source);
  let mut v = s.video.lock().unwrap();
  let size = header(&mut v).map(|h| (h.width, h.height));
  if let Some((w, h)) = size {
    v.width = w;
    v.height = h;
  }
}

unsafe extern "C" fn video_render(data: Ptr, _effect: Ptr) {
  let s = &*(data as *const Source);
  let mut v = s.video.lock().unwrap();
  let Some(h) = header(&mut v) else { return };
  // CueRider closed or stuck: nothing (a source with no picture is transparent)
  let alive = shared::now_ms().saturating_sub(h.heartbeat_ms.load(Ordering::Acquire)) < 2000;
  let handles = h.handles;
  let current = (h.current.load(Ordering::Acquire) as usize).min(BUFFERS - 1);
  let started = h.frame.load(Ordering::Acquire) > 0;
  let (w, hh) = (h.width, h.height);
  if handles != v.handles {
    // a new CueRider (or a resized bus): its textures
    release_textures(&mut v);
    for (i, handle) in handles.iter().enumerate() {
      v.textures[i] = gs_texture_open_shared(*handle as u32);
    }
    v.handles = handles;
  }
  if !alive || !started {
    return;
  }
  let tex = v.textures[current];
  if tex.is_null() {
    return;
  }
  // CueRider's pictures are premultiplied
  gs_blend_state_push();
  gs_blend_function(GS_BLEND_ONE, GS_BLEND_INVSRCALPHA);
  let effect = obs_get_base_effect(OBS_EFFECT_DEFAULT);
  let image = gs_effect_get_param_by_name(effect, c"image".as_ptr());
  gs_effect_set_texture(image, tex);
  while gs_effect_loop(effect, c"Draw".as_ptr()) {
    gs_draw_sprite(tex, 0, w, hh);
  }
  gs_blend_state_pop();
}

// ------------------------------------------------------------------ sound

/// hands the bus's sound to OBS, 10 ms at a time, ~20 ms behind CueRider
fn audio_loop(src: SendPtr, bus: Arc<Mutex<String>>, stop: Arc<AtomicBool>) {
  let mut ring: Option<(String, View)> = None;
  let mut read: Option<u64> = None;
  let mut last_try = Instant::now() - Duration::from_secs(5);
  let mut buf: Vec<f32> = Vec::new();
  while !stop.load(Ordering::Relaxed) {
    thread::sleep(Duration::from_millis(10));
    let want = bus.lock().unwrap().clone();
    if ring.as_ref().is_some_and(|(b, _)| *b != want) {
      ring = None;
    }
    if ring.is_none() {
      if want.is_empty() || last_try.elapsed() < Duration::from_secs(1) {
        continue;
      }
      last_try = Instant::now();
      ring = View::open(&shared::audio_name(&want)).map(|v| (want.clone(), v));
      read = None;
      continue;
    }
    let (_, view) = ring.as_ref().unwrap();
    let h = view.get::<AudioHeader>();
    if h.magic != AUDIO_MAGIC || h.channels != 2 || h.capacity == 0 {
      ring = None;
      continue;
    }
    if shared::now_ms().saturating_sub(h.heartbeat_ms.load(Ordering::Acquire)) > 1000 {
      // CueRider closed or that bus moved elsewhere
      ring = None;
      read = None;
      continue;
    }
    let written = h.written.load(Ordering::Acquire);
    let cap = h.capacity as u64;
    let lag = 960u64;
    let mut pos = match read {
      Some(r) if r <= written && written - r < cap / 2 => r,
      _ => written.saturating_sub(lag),
    };
    let data = unsafe { (view.ptr() as *const u8).add(std::mem::size_of::<AudioHeader>()) as *const f32 };
    while pos < written {
      let n = (written - pos).min(1024);
      buf.clear();
      for k in 0..n {
        let at = (((pos + k) % cap) * 2) as usize;
        unsafe {
          buf.push(*data.add(at));
          buf.push(*data.add(at + 1));
        }
      }
      let behind_ns = (written - pos) * 1_000_000_000 / h.rate as u64;
      let mut planes = [std::ptr::null::<u8>(); 8];
      planes[0] = buf.as_ptr() as *const u8;
      let packet = SourceAudio { data: planes, frames: n as u32, speakers: SPEAKERS_STEREO, format: AUDIO_FORMAT_FLOAT, samples_per_sec: h.rate, timestamp: unsafe { os_gettime_ns() }.saturating_sub(behind_ns) };
      unsafe { obs_source_output_audio(src.0, &packet) };
      pos += n;
    }
    read = Some(pos);
  }
}
