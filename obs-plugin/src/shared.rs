//! What CueRider shares (src-tauri/src/video/obs_share.rs): the layouts must match.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64};

use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::{MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS};
use windows::Win32::System::SystemInformation::GetTickCount64;

pub const MAGIC: u32 = 0x4352_5642;
pub const INDEX_MAGIC: u32 = 0x4352_5649;
pub const AUDIO_MAGIC: u32 = 0x4352_5641;
pub const VERSION: u32 = 1;
pub const BUFFERS: usize = 3;
pub const MAX_BUSES: usize = 32;

#[repr(C)]
pub struct Header {
  pub magic: u32,
  pub version: u32,
  pub width: u32,
  pub height: u32,
  pub handles: [u64; BUFFERS],
  pub current: AtomicU32,
  pub pid: u32,
  pub frame: AtomicU64,
  pub heartbeat_ms: AtomicU64,
  pub adapter_luid: u64,
  pub name: [u16; 64],
}

#[repr(C)]
pub struct IndexEntry {
  pub id: [u16; 48],
  pub name: [u16; 64],
}

#[repr(C)]
pub struct Index {
  pub magic: u32,
  pub count: AtomicU32,
  pub entries: [IndexEntry; MAX_BUSES],
}

#[repr(C)]
pub struct AudioHeader {
  pub magic: u32,
  pub rate: u32,
  pub channels: u32,
  pub capacity: u32,
  pub written: AtomicU64,
  pub heartbeat_ms: AtomicU64,
}

pub fn frames_name(id: &str) -> String {
  format!("Local\\CueRider-OBS-{id}")
}
pub fn audio_name(id: &str) -> String {
  format!("Local\\CueRider-OBS-{id}-audio")
}
pub const INDEX_NAME: &str = "Local\\CueRider-OBS-index";

pub fn now_ms() -> u64 {
  unsafe { GetTickCount64() }
}

pub fn wide(s: &[u16]) -> String {
  let n = s.iter().position(|c| *c == 0).unwrap_or(s.len());
  String::from_utf16_lossy(&s[..n])
}

/// a read-only view of a named shared memory CueRider made
pub struct View {
  handle: HANDLE,
  view: MEMORY_MAPPED_VIEW_ADDRESS,
}

unsafe impl Send for View {}

impl View {
  pub fn open(name: &str) -> Option<View> {
    unsafe {
      let handle = OpenFileMappingW(FILE_MAP_READ.0, false, &HSTRING::from(name)).ok()?;
      let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, 0);
      if view.Value.is_null() {
        let _ = CloseHandle(handle);
        return None;
      }
      Some(View { handle, view })
    }
  }

  pub fn ptr(&self) -> *const c_void {
    self.view.Value
  }

  pub fn get<T>(&self) -> &T {
    unsafe { &*(self.view.Value as *const T) }
  }
}

impl Drop for View {
  fn drop(&mut self) {
    unsafe {
      let _ = UnmapViewOfFile(self.view);
      let _ = CloseHandle(self.handle);
    }
  }
}

/// the OBS buses of the running CueRider: (id, name)
pub fn buses() -> Vec<(String, String)> {
  let Some(v) = View::open(INDEX_NAME) else { return Vec::new() };
  let idx = v.get::<Index>();
  if idx.magic != INDEX_MAGIC {
    return Vec::new();
  }
  let n = (idx.count.load(std::sync::atomic::Ordering::Acquire) as usize).min(MAX_BUSES);
  idx.entries[..n].iter().map(|e| (wide(&e.id), wide(&e.name))).collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn layout_matches_cuerider() {
    assert_eq!(std::mem::size_of::<Header>(), 200);
    assert_eq!(std::mem::size_of::<Index>(), 8 + 32 * 224);
    assert_eq!(std::mem::size_of::<AudioHeader>(), 32);
  }
}
