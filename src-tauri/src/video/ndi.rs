//! NDI output through the NDI runtime installed on the PC (Vizrt's "NDI Tools" or "NDI
//! Runtime": it cannot be shipped with the app). Loaded at run time: without it the app
//! works as before and the NDI outputs say what is missing.

use std::ffi::{c_char, c_void, CString};
use std::sync::OnceLock;

use libloading::Library;

#[repr(C)]
struct SendCreate {
  p_ndi_name: *const c_char,
  p_groups: *const c_char,
  clock_video: bool,
  clock_audio: bool,
}

#[repr(C)]
struct VideoFrameV2 {
  xres: i32,
  yres: i32,
  four_cc: u32,
  frame_rate_n: i32,
  frame_rate_d: i32,
  picture_aspect_ratio: f32,
  frame_format_type: i32,
  timecode: i64,
  p_data: *const u8,
  line_stride_in_bytes: i32,
  p_metadata: *const c_char,
  timestamp: i64,
}

const fn fourcc(a: u8, b: u8, c: u8, d: u8) -> u32 {
  a as u32 | (b as u32) << 8 | (c as u32) << 16 | (d as u32) << 24
}
const FOURCC_BGRA: u32 = fourcc(b'B', b'G', b'R', b'A');
const FORMAT_PROGRESSIVE: i32 = 1;
/// let the SDK make the timecode
const TIMECODE_SYNTHESIZE: i64 = i64::MAX;

type FnInitialize = unsafe extern "C" fn() -> bool;
type FnSendCreate = unsafe extern "C" fn(*const SendCreate) -> *mut c_void;
type FnSendDestroy = unsafe extern "C" fn(*mut c_void);
type FnSendVideo = unsafe extern "C" fn(*mut c_void, *const VideoFrameV2);
type FnConnections = unsafe extern "C" fn(*mut c_void, u32) -> i32;

pub struct Ndi {
  _lib: Library,
  send_create: FnSendCreate,
  send_destroy: FnSendDestroy,
  send_video: FnSendVideo,
  connections: FnConnections,
}

const DLL: &str = "Processing.NDI.Lib.x64.dll";

fn load() -> Result<Ndi, String> {
  // the runtime's installer sets NDI_RUNTIME_DIR_V6 (V5 for older ones)
  let mut paths: Vec<std::path::PathBuf> = ["NDI_RUNTIME_DIR_V6", "NDI_RUNTIME_DIR_V5", "NDI_RUNTIME_DIR_V4"]
    .iter()
    .filter_map(|v| std::env::var_os(v))
    .map(|d| std::path::PathBuf::from(d).join(DLL))
    .collect();
  // where the runtime / NDI Tools install it, when the variable is not set
  let programs = std::env::var_os("ProgramFiles").map(std::path::PathBuf::from).unwrap_or_else(|| r"C:\Program Files".into());
  for dir in [r"NDI\NDI 6 Runtime\v6", r"NDI\NDI 6 Tools\Runtime", r"NDI\NDI 5 Runtime\v5", r"NDI\NDI 5 Tools\Runtime"] {
    paths.push(programs.join(dir).join(DLL));
  }
  paths.push(DLL.into());
  let mut last = String::new();
  for p in paths {
    match unsafe { Library::new(&p) } {
      Ok(lib) => unsafe {
        let init: FnInitialize = *lib.get(b"NDIlib_initialize\0").map_err(|e| e.to_string())?;
        if !init() {
          return Err("the NDI runtime does not start on this processor".into());
        }
        let ndi = Ndi {
          send_create: *lib.get(b"NDIlib_send_create\0").map_err(|e| e.to_string())?,
          send_destroy: *lib.get(b"NDIlib_send_destroy\0").map_err(|e| e.to_string())?,
          send_video: *lib.get(b"NDIlib_send_send_video_v2\0").map_err(|e| e.to_string())?,
          connections: *lib.get(b"NDIlib_send_get_no_connections\0").map_err(|e| e.to_string())?,
          _lib: lib,
        };
        return Ok(ndi);
      },
      Err(e) => last = e.to_string(),
    }
  }
  log::info!("NDI runtime not found: {last}");
  Err("NDI runtime not installed (NDI Tools or NDI Runtime by Vizrt)".into())
}

/// the NDI runtime, loaded once
pub fn runtime() -> Result<&'static Ndi, String> {
  static NDI: OnceLock<Result<Ndi, String>> = OnceLock::new();
  NDI.get_or_init(load).as_ref().map_err(|e| e.clone())
}

/// one NDI source on the network
pub struct Sender {
  ndi: &'static Ndi,
  handle: *mut c_void,
  width: u32,
  height: u32,
  fps: u32,
}

impl Sender {
  /// a source named `name` (the network sees "PC (name)"); frames paced at `fps` by the SDK
  pub fn new(name: &str, width: u32, height: u32, fps: u32) -> Result<Sender, String> {
    let ndi = runtime()?;
    let name = CString::new(name.replace('\0', "")).map_err(|e| e.to_string())?;
    let create = SendCreate { p_ndi_name: name.as_ptr(), p_groups: std::ptr::null(), clock_video: true, clock_audio: false };
    let handle = unsafe { (ndi.send_create)(&create) };
    if handle.is_null() {
      return Err("NDI: source not created (name already in use?)".into());
    }
    Ok(Sender { ndi, handle, width, height, fps: fps.max(1) })
  }

  /// send one BGRA frame (straight alpha, rows of width × 4 bytes); waits for its slot
  pub fn send(&self, bgra: &[u8]) {
    if bgra.len() < (self.width * self.height * 4) as usize {
      return;
    }
    // 30000/1001-style rates for 29.97 / 59.94
    let (n, d) = match self.fps {
      29 => (30000, 1001),
      59 => (60000, 1001),
      f => (f as i32 * 1000, 1000),
    };
    let frame = VideoFrameV2 {
      xres: self.width as i32,
      yres: self.height as i32,
      four_cc: FOURCC_BGRA,
      frame_rate_n: n,
      frame_rate_d: d,
      picture_aspect_ratio: self.width as f32 / self.height as f32,
      frame_format_type: FORMAT_PROGRESSIVE,
      timecode: TIMECODE_SYNTHESIZE,
      p_data: bgra.as_ptr(),
      line_stride_in_bytes: (self.width * 4) as i32,
      p_metadata: std::ptr::null(),
      timestamp: 0,
    };
    unsafe { (self.ndi.send_video)(self.handle, &frame) }
  }

  /// receivers watching this source now
  pub fn receivers(&self) -> i32 {
    unsafe { (self.ndi.connections)(self.handle, 0) }
  }
}

impl Drop for Sender {
  fn drop(&mut self) {
    unsafe { (self.ndi.send_destroy)(self.handle) }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn frame_layout_matches_the_sdk() {
    // NDIlib_video_frame_v2_t on x64: 72 bytes, p_data at 40
    assert_eq!(std::mem::size_of::<VideoFrameV2>(), 72);
    assert_eq!(std::mem::offset_of!(VideoFrameV2, p_data), 40);
    assert_eq!(std::mem::offset_of!(VideoFrameV2, timestamp), 64);
    assert_eq!(FOURCC_BGRA, 0x4152_4742);
  }
}

/// a minimal NDI receiver, to check what the sources send (tests only)
#[cfg(test)]
pub mod receiver {
  use super::*;

  #[repr(C)]
  struct FindCreate {
    show_local_sources: bool,
    p_groups: *const c_char,
    p_extra_ips: *const c_char,
  }

  #[repr(C)]
  #[derive(Clone, Copy)]
  struct Source {
    p_ndi_name: *const c_char,
    p_url_address: *const c_char,
  }

  #[repr(C)]
  struct RecvCreate {
    source: Source,
    color_format: i32,
    bandwidth: i32,
    allow_video_fields: bool,
    p_ndi_recv_name: *const c_char,
  }

  /// the first frame of the source whose name contains `name`: (width, height, BGRA rows)
  pub fn grab(name: &str, timeout: std::time::Duration) -> Option<(i32, i32, Vec<u8>)> {
    let ndi = runtime().ok()?;
    let lib = &ndi._lib;
    unsafe {
      let find_create: libloading::Symbol<unsafe extern "C" fn(*const FindCreate) -> *mut c_void> = lib.get(b"NDIlib_find_create_v2\0").ok()?;
      let find_wait: libloading::Symbol<unsafe extern "C" fn(*mut c_void, u32) -> bool> = lib.get(b"NDIlib_find_wait_for_sources\0").ok()?;
      let find_sources: libloading::Symbol<unsafe extern "C" fn(*mut c_void, *mut u32) -> *const Source> = lib.get(b"NDIlib_find_get_current_sources\0").ok()?;
      let find_destroy: libloading::Symbol<unsafe extern "C" fn(*mut c_void)> = lib.get(b"NDIlib_find_destroy\0").ok()?;
      let recv_create: libloading::Symbol<unsafe extern "C" fn(*const RecvCreate) -> *mut c_void> = lib.get(b"NDIlib_recv_create_v3\0").ok()?;
      let capture: libloading::Symbol<unsafe extern "C" fn(*mut c_void, *mut VideoFrameV2, *mut c_void, *mut c_void, u32) -> i32> = lib.get(b"NDIlib_recv_capture_v2\0").ok()?;
      let free_video: libloading::Symbol<unsafe extern "C" fn(*mut c_void, *const VideoFrameV2)> = lib.get(b"NDIlib_recv_free_video_v2\0").ok()?;
      let recv_destroy: libloading::Symbol<unsafe extern "C" fn(*mut c_void)> = lib.get(b"NDIlib_recv_destroy\0").ok()?;

      let find = find_create(&FindCreate { show_local_sources: true, p_groups: std::ptr::null(), p_extra_ips: std::ptr::null() });
      let until = std::time::Instant::now() + timeout;
      let mut source = None;
      while source.is_none() && std::time::Instant::now() < until {
        find_wait(find, 500);
        let mut n = 0u32;
        let list = find_sources(find, &mut n);
        for i in 0..n as usize {
          let s = *list.add(i);
          if std::ffi::CStr::from_ptr(s.p_ndi_name).to_string_lossy().contains(name) {
            source = Some(s);
          }
        }
      }
      let Some(source) = source else {
        find_destroy(find);
        return None;
      };
      // BGRX_BGRA, highest bandwidth
      let recv = recv_create(&RecvCreate { source, color_format: 0, bandwidth: 100, allow_video_fields: false, p_ndi_recv_name: std::ptr::null() });
      let mut out = None;
      while out.is_none() && std::time::Instant::now() < until {
        let mut f: VideoFrameV2 = std::mem::zeroed();
        if capture(recv, &mut f, std::ptr::null_mut(), std::ptr::null_mut(), 500) == 1 {
          let len = (f.line_stride_in_bytes * f.yres) as usize;
          out = Some((f.xres, f.yres, std::slice::from_raw_parts(f.p_data, len).to_vec()));
          free_video(recv, &f);
        }
      }
      recv_destroy(recv);
      find_destroy(find);
      out
    }
  }
}
