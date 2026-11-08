//! A segment's shared memory, made by CueRider (src-tauri/src/audio/fx/ext.rs): a header,
//! then the input ring CueRider writes and the output ring this host writes, interleaved
//! f32, `capacity` frames each. The layout is shm-proto's.

pub use shm_proto::fx::{SegHeader, AUTO_SLOTS, SEG_MAGIC};

pub struct SegMap {
  handle: windows::Win32::Foundation::HANDLE,
  view: windows::Win32::System::Memory::MEMORY_MAPPED_VIEW_ADDRESS,
  pub ch: usize,
  pub cap: usize,
}

unsafe impl Send for SegMap {}
unsafe impl Sync for SegMap {}

impl SegMap {
  pub fn open(name: &str) -> Result<SegMap, String> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Memory::{MapViewOfFile, OpenFileMappingW, FILE_MAP_ALL_ACCESS};
    unsafe {
      let handle = OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, &HSTRING::from(name)).map_err(|e| format!("shared memory {name}: {e}"))?;
      let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, 0);
      if view.Value.is_null() {
        let _ = CloseHandle(handle);
        return Err(format!("shared memory {name}: not mapped"));
      }
      let h = &*(view.Value as *const SegHeader);
      if h.magic != SEG_MAGIC || h.channels == 0 || h.channels > 16 || h.capacity == 0 {
        let _ = windows::Win32::System::Memory::UnmapViewOfFile(view);
        let _ = CloseHandle(handle);
        return Err(format!("shared memory {name}: not a segment"));
      }
      Ok(SegMap { handle, view, ch: h.channels as usize, cap: h.capacity as usize })
    }
  }

  pub fn header(&self) -> &SegHeader {
    unsafe { &*(self.view.Value as *const SegHeader) }
  }

  pub fn input(&self) -> *const f32 {
    unsafe { (self.view.Value as *const u8).add(std::mem::size_of::<SegHeader>()) as *const f32 }
  }

  pub fn output(&self) -> *mut f32 {
    unsafe { (self.view.Value as *mut u8).add(std::mem::size_of::<SegHeader>() + self.cap * self.ch * 4) as *mut f32 }
  }
}

impl Drop for SegMap {
  fn drop(&mut self) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Memory::UnmapViewOfFile;
    unsafe {
      let _ = UnmapViewOfFile(self.view);
      let _ = CloseHandle(self.handle);
    }
  }
}
