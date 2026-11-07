//! What CueRider shares (src-tauri/src/video/obs_share.rs): the layouts must match.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::{MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS};
use windows::Win32::System::SystemInformation::GetTickCount64;

pub const INDEX_MAGIC: u32 = 0x4352_5649;
pub const AUDIO_MAGIC: u32 = 0x4352_5641;
pub const MAX_BUSES: usize = 32;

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

/// a CueRider Send's ring (CueRider's src-tauri/src/audio/live.rs `TapHeader`): the plugin
/// writes the track into it, CueRider reads it as an audio input
#[repr(C)]
pub struct TapHeader {
  pub magic: u32,
  pub rate: u32,
  pub channels: u32,
  pub capacity: u32,
  pub written: AtomicU64,
  pub heartbeat_ms: AtomicU64,
  /// the track's name, UTF-16, 0-terminated
  pub name: [u16; 64],
}

pub const TAP_MAGIC: u32 = 0x4352_5654;
pub const TAP_CAPACITY: u32 = 32_768;
/// slots a Send can write ("DAW 1"…)
pub const SLOTS: u32 = 16;

pub fn send_name(slot: u32) -> String {
  format!(r"Local\CueRider-DAW-in-{slot}-audio")
}

pub const INDEX_NAME: &str = r"Local\CueRider-DAW-index";
pub fn audio_name(bus: &str) -> String {
  format!(r"Local\CueRider-DAW-{bus}-audio")
}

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
unsafe impl Sync for View {}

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
}

impl Drop for View {
  fn drop(&mut self) {
    unsafe {
      let _ = UnmapViewOfFile(self.view);
      let _ = CloseHandle(self.handle);
    }
  }
}

/// the audio buses CueRider plays into this plugin: (id, name)
pub fn buses() -> Vec<(String, String)> {
  let Some(v) = View::open(INDEX_NAME) else { return Vec::new() };
  let idx = unsafe { &*(v.ptr() as *const Index) };
  if idx.magic != INDEX_MAGIC {
    return Vec::new();
  }
  let n = (idx.count.load(Ordering::Acquire) as usize).min(MAX_BUSES);
  idx.entries[..n].iter().map(|e| (wide(&e.id), wide(&e.name))).collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn layout_matches_cuerider() {
    assert_eq!(std::mem::size_of::<Index>(), 8 + 32 * 224);
    assert_eq!(std::mem::size_of::<AudioHeader>(), 32);
    // CueRider's live.rs asserts the same
    assert_eq!(std::mem::size_of::<TapHeader>(), 160);
  }
}
