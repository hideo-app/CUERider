//! Video buses for the CueRider OBS plugin (obs-plugin/): the frames stay on the graphics
//! card. Each bus draws into three shared textures in turn and says, in a small named
//! shared memory, which one holds the latest frame; the plugin's "CueRider" source opens
//! them in OBS (same GPU) and draws them with no copy. An index lists the buses for the
//! source's picker. The layout here and in obs-plugin/src/shared.rs must match.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;

use crate::audio::live::{now_ms, ring_write};
use crate::shm::Shm;

pub const MAGIC: u32 = 0x4352_5642; // "CRVB"
pub const INDEX_MAGIC: u32 = 0x4352_5649; // "CRVI"
pub const AUDIO_MAGIC: u32 = 0x4352_5641; // "CRVA"
pub const VERSION: u32 = 1;
pub const BUFFERS: usize = 3;
pub const MAX_BUSES: usize = 32;

/// one bus's frames
#[repr(C)]
pub struct Header {
  pub magic: u32,
  pub version: u32,
  pub width: u32,
  pub height: u32,
  /// legacy shared handles of the textures (BGRA, premultiplied alpha)
  pub handles: [u64; BUFFERS],
  /// texture holding the latest complete frame
  pub current: AtomicU32,
  pub pid: u32,
  /// frames written so far
  pub frame: AtomicU64,
  /// GetTickCount64 of the last frame: the plugin shows nothing when it gets old
  pub heartbeat_ms: AtomicU64,
  /// the graphics card (LUID) the textures live on
  pub adapter_luid: u64,
  /// the bus name, UTF-16, 0-terminated
  pub name: [u16; 64],
}

#[repr(C)]
pub struct IndexEntry {
  pub id: [u16; 48],
  pub name: [u16; 64],
}

/// the OBS buses of the running CueRider, for the plugin's picker
#[repr(C)]
pub struct Index {
  pub magic: u32,
  pub count: AtomicU32,
  pub entries: [IndexEntry; MAX_BUSES],
}

/// audio for a bus's source: a ring of interleaved stereo f32 frames
#[repr(C)]
pub struct AudioHeader {
  pub magic: u32,
  pub rate: u32,
  pub channels: u32,
  /// frames in the ring (a power of two)
  pub capacity: u32,
  /// frames written so far (position = written % capacity)
  pub written: AtomicU64,
  pub heartbeat_ms: AtomicU64,
}

pub const AUDIO_RATE: u32 = 48_000;
pub const AUDIO_CHANNELS: u32 = 2;
pub const AUDIO_CAPACITY: u32 = 32_768;

pub fn frames_name(id: &str) -> String {
  format!("Local\\CueRider-OBS-{id}")
}
pub fn audio_name(id: &str) -> String {
  format!("Local\\CueRider-OBS-{id}-audio")
}
pub const INDEX_NAME: &str = "Local\\CueRider-OBS-index";

pub fn put_wide(dst: &mut [u16], s: &str) {
  let n = dst.len() - 1;
  let mut i = 0;
  for c in s.encode_utf16().take(n) {
    dst[i] = c;
    i += 1;
  }
  dst[i..].iter_mut().for_each(|c| *c = 0);
}

/// the frames shared memory of one bus
pub struct Frames {
  map: Shm,
}

impl Frames {
  pub fn create(id: &str, name: &str, width: u32, height: u32, handles: [u64; BUFFERS], adapter_luid: u64) -> windows::core::Result<Frames> {
    let map = Shm::create(&frames_name(id), std::mem::size_of::<Header>())?;
    let h = unsafe { &mut *(map.ptr() as *mut Header) };
    h.version = VERSION;
    h.width = width;
    h.height = height;
    h.handles = handles;
    h.pid = std::process::id();
    h.adapter_luid = adapter_luid;
    put_wide(&mut h.name, name);
    // last: a reader trusts the header once the magic is there
    std::sync::atomic::fence(Ordering::Release);
    h.magic = MAGIC;
    Ok(Frames { map })
  }

  fn header(&self) -> &Header {
    unsafe { &*(self.map.ptr() as *const Header) }
  }

  /// texture `i` now holds the latest frame
  pub fn publish(&self, i: usize) {
    let h = self.header();
    h.current.store(i as u32, Ordering::Release);
    h.frame.fetch_add(1, Ordering::Release);
    h.heartbeat_ms.store(now_ms(), Ordering::Release);
  }

  /// still alive with nothing new (no device)
  pub fn beat(&self) {
    self.header().heartbeat_ms.store(now_ms(), Ordering::Release);
  }

  pub fn rename(&self, name: &str) {
    let h = unsafe { &mut *(self.map.ptr() as *mut Header) };
    put_wide(&mut h.name, name);
  }
}

/// the audio ring of one bus
pub struct AudioRing {
  map: Shm,
}

impl AudioRing {
  pub fn create(id: &str) -> windows::core::Result<AudioRing> {
    Self::create_named(&audio_name(id))
  }

  /// a ring under any shared memory name (the DAW plugin's rings too)
  pub fn create_named(name: &str) -> windows::core::Result<AudioRing> {
    let size = std::mem::size_of::<AudioHeader>() + (AUDIO_CAPACITY * AUDIO_CHANNELS) as usize * 4;
    let map = Shm::create(name, size)?;
    let h = unsafe { &mut *(map.ptr() as *mut AudioHeader) };
    h.rate = AUDIO_RATE;
    h.channels = AUDIO_CHANNELS;
    h.capacity = AUDIO_CAPACITY;
    std::sync::atomic::fence(Ordering::Release);
    h.magic = AUDIO_MAGIC;
    Ok(AudioRing { map })
  }

  /// append interleaved stereo frames
  pub fn write(&self, samples: &[f32]) {
    let h = unsafe { &*(self.map.ptr() as *const AudioHeader) };
    unsafe {
      let data = self.map.ptr().add(std::mem::size_of::<AudioHeader>()) as *mut f32;
      ring_write(data, AUDIO_CAPACITY as u64, AUDIO_CHANNELS as usize, &h.written, &h.heartbeat_ms, samples);
    }
  }
}

static INDEX: Mutex<Option<Shm>> = Mutex::new(None);
static DAW_INDEX: Mutex<Option<Shm>> = Mutex::new(None);

/// the DAW plugin (daw-plugin/, CLAP): audio buses whose device is "Plugin DAW"
pub const DAW_INDEX_NAME: &str = r"Local\CueRider-DAW-index";
pub fn daw_audio_name(bus: &str) -> String {
  format!(r"Local\CueRider-DAW-{bus}-audio")
}

/// list the OBS buses (id, name) for the plugin's picker
pub fn publish_index(buses: &[(String, String)]) {
  publish(&INDEX, INDEX_NAME, buses)
}

/// list the audio buses for the DAW plugin's picker
pub fn publish_daw_index(buses: &[(String, String)]) {
  publish(&DAW_INDEX, DAW_INDEX_NAME, buses)
}

fn publish(index: &Mutex<Option<Shm>>, name: &str, buses: &[(String, String)]) {
  let mut slot = index.lock().unwrap();
  if slot.is_none() {
    match Shm::create(name, std::mem::size_of::<Index>()) {
      Ok(m) => *slot = Some(m),
      Err(e) => {
        log::warn!("OBS index: {e}");
        return;
      }
    }
  }
  let idx = unsafe { &mut *(slot.as_ref().unwrap().ptr() as *mut Index) };
  idx.count.store(0, Ordering::Release);
  for (i, (id, name)) in buses.iter().take(MAX_BUSES).enumerate() {
    put_wide(&mut idx.entries[i].id, id);
    put_wide(&mut idx.entries[i].name, name);
  }
  idx.magic = INDEX_MAGIC;
  idx.count.store(buses.len().min(MAX_BUSES) as u32, Ordering::Release);
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn layout_matches_the_plugin() {
    // obs-plugin/src/shared.rs asserts the same sizes
    assert_eq!(std::mem::size_of::<Header>(), 200);
    assert_eq!(std::mem::size_of::<Index>(), 8 + 32 * 224);
    assert_eq!(std::mem::size_of::<AudioHeader>(), 32);
  }
}
