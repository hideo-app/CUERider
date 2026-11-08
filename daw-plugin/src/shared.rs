//! What CueRider shares (src-tauri/src/video/obs_share.rs, src-tauri/src/audio/live.rs):
//! the layouts and names are shm-proto's, one copy for both sides.

use std::ffi::c_void;
use std::sync::atomic::Ordering;

use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::{MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS};

pub use shm_proto::daw::{audio_name, send_name, TapHeader, INDEX_NAME, SLOTS, TAP_CAPACITY, TAP_MAGIC};
pub use shm_proto::{now_ms, wide, AudioHeader, Index, AUDIO_MAGIC, INDEX_MAGIC, MAX_BUSES};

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
