//! Named shared memory (Windows): what CueRider shares with its other processes — the
//! plugin host's segments, the OBS plugin's frames and sound, the DAW plugin's taps.

use windows::core::{Result, HSTRING};
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_ALL_ACCESS, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE};

/// a view of a named shared memory; the memory goes when the last view of any process closes
pub struct Shm {
  handle: HANDLE,
  view: MEMORY_MAPPED_VIEW_ADDRESS,
}

// a handle and an address: what is shared through them is the users' business (atomics)
unsafe impl Send for Shm {}
unsafe impl Sync for Shm {}

impl Shm {
  /// makes `name` (`bytes` long), zeroed, readable and writable
  pub fn create(name: &str, bytes: usize) -> Result<Shm> {
    unsafe {
      let handle = CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, bytes as u32, &HSTRING::from(name))?;
      let shm = Shm::map(handle, FILE_MAP_ALL_ACCESS, bytes)?;
      // a fresh mapping is zeroed already; one left by an earlier run may not be
      std::ptr::write_bytes(shm.ptr(), 0, bytes);
      Ok(shm)
    }
  }

  /// opens `name`, made by another process (all of it): read only, or read and write
  pub fn open(name: &str, read_only: bool) -> Result<Shm> {
    let access = if read_only { FILE_MAP_READ } else { FILE_MAP_ALL_ACCESS };
    unsafe {
      let handle = OpenFileMappingW(access.0, false, &HSTRING::from(name))?;
      Shm::map(handle, access, 0)
    }
  }

  unsafe fn map(handle: HANDLE, access: windows::Win32::System::Memory::FILE_MAP, bytes: usize) -> Result<Shm> {
    let view = MapViewOfFile(handle, access, 0, 0, bytes);
    if view.Value.is_null() {
      let e = windows::core::Error::from_thread();
      let _ = CloseHandle(handle);
      return Err(e);
    }
    Ok(Shm { handle, view })
  }

  pub fn ptr(&self) -> *mut u8 {
    self.view.Value as *mut u8
  }
}

impl Drop for Shm {
  fn drop(&mut self) {
    unsafe {
      let _ = UnmapViewOfFile(self.view);
      let _ = CloseHandle(self.handle);
    }
  }
}

#[cfg(test)]
mod tests {
  use super::Shm;

  #[test]
  fn a_view_opened_by_name_sees_what_the_maker_wrote() {
    let name = format!(r"Local\CueRider-shm-test-{}", std::process::id());
    let a = Shm::create(&name, 64).unwrap();
    unsafe { *a.ptr().add(5) = 42 };
    let b = Shm::open(&name, true).unwrap();
    assert_eq!(unsafe { *b.ptr().add(5) }, 42);
    assert!(Shm::open(r"Local\CueRider-shm-test-none", true).is_err());
  }
}
