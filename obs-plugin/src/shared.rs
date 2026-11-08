//! What CueRider shares (src-tauri/src/video/obs_share.rs): the layouts and names are
//! shm-proto's, one copy for both sides.

use std::ffi::c_void;

use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::{MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS};

pub use shm_proto::obs::{audio_name, frames_name, Header, BUFFERS, INDEX_NAME, MAGIC, VERSION};
pub use shm_proto::{now_ms, wide, AudioHeader, Index, AUDIO_MAGIC, INDEX_MAGIC, MAX_BUSES};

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
