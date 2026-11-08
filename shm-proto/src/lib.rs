//! What CueRider shares with its other processes through named shared memory: the
//! `#[repr(C)]` layouts, their magics and the names they go by. One copy for the app
//! (src-tauri), the plugin host (fx-host), the OBS plugin (obs-plugin) and the DAW plugin
//! (daw-plugin): a layout changed here changes for all of them. No dependencies; mapping
//! the memory is each crate's own business.

use std::sync::atomic::{AtomicU32, AtomicU64};

/// a millisecond clock every process agrees on (heartbeats)
#[cfg(windows)]
pub fn now_ms() -> u64 {
  #[link(name = "kernel32")]
  extern "system" {
    fn GetTickCount64() -> u64;
  }
  unsafe { GetTickCount64() }
}

#[cfg(not(windows))]
pub fn now_ms() -> u64 {
  use std::time::{SystemTime, UNIX_EPOCH};
  SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// `s` into a 0-terminated UTF-16 field (cut to fit)
pub fn put_wide(dst: &mut [u16], s: &str) {
  let n = dst.len() - 1;
  let mut i = 0;
  for c in s.encode_utf16().take(n) {
    dst[i] = c;
    i += 1;
  }
  dst[i..].iter_mut().for_each(|c| *c = 0);
}

/// a 0-terminated UTF-16 field as a string
pub fn wide(s: &[u16]) -> String {
  let n = s.iter().position(|c| *c == 0).unwrap_or(s.len());
  String::from_utf16_lossy(&s[..n])
}

// ------------------------------------------------------------------ bus lists and sound

/// "CRVI"
pub const INDEX_MAGIC: u32 = 0x4352_5649;
/// "CRVA"
pub const AUDIO_MAGIC: u32 = 0x4352_5641;
pub const MAX_BUSES: usize = 32;

#[repr(C)]
pub struct IndexEntry {
  pub id: [u16; 48],
  pub name: [u16; 64],
}

/// the buses of the running CueRider, for a plugin's picker (OBS or DAW)
#[repr(C)]
pub struct Index {
  pub magic: u32,
  pub count: AtomicU32,
  pub entries: [IndexEntry; MAX_BUSES],
}

/// a bus's sound for a plugin: a ring of interleaved f32 frames follows it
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

/// the OBS plugin's "CueRider" source: a video bus's frames (shared textures) and sound
pub mod obs {
  use std::sync::atomic::{AtomicU32, AtomicU64};

  /// "CRVB"
  pub const MAGIC: u32 = 0x4352_5642;
  pub const VERSION: u32 = 1;
  pub const BUFFERS: usize = 3;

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
    /// `now_ms` of the last frame: the plugin shows nothing when it gets old
    pub heartbeat_ms: AtomicU64,
    /// the graphics card (LUID) the textures live on
    pub adapter_luid: u64,
    /// the bus name, UTF-16, 0-terminated
    pub name: [u16; 64],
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
}

/// the DAW plugin (CLAP): audio buses played into a track, and tracks sent into CueRider
pub mod daw {
  use std::sync::atomic::AtomicU64;

  pub const INDEX_NAME: &str = r"Local\CueRider-DAW-index";
  pub fn audio_name(bus: &str) -> String {
    format!(r"Local\CueRider-DAW-{bus}-audio")
  }

  /// "CRVT"
  pub const TAP_MAGIC: u32 = 0x4352_5654;
  /// frames a tap holds (a power of two): ~0.7 s at 48 kHz
  pub const TAP_CAPACITY: u32 = 32_768;
  /// slots a Send can write ("DAW 1"…)
  pub const SLOTS: u32 = 16;

  /// a Send's ring: the plugin writes the track into it, CueRider reads it as an audio
  /// input (a sound card's input is the same ring in CueRider's own memory); interleaved
  /// f32 frames follow it
  #[repr(C)]
  pub struct TapHeader {
    pub magic: u32,
    pub rate: u32,
    pub channels: u32,
    /// frames in the ring
    pub capacity: u32,
    /// frames written so far (position = written % capacity)
    pub written: AtomicU64,
    /// `now_ms` of the last write: the reader gives silence when it gets old
    pub heartbeat_ms: AtomicU64,
    /// what the writer is (a DAW track's name), UTF-16, 0-terminated
    pub name: [u16; 64],
  }

  /// the ring the Sends in slot `slot` write
  pub fn send_name(slot: impl std::fmt::Display) -> String {
    format!(r"Local\CueRider-DAW-in-{slot}-audio")
  }
}

/// the plugin host: one segment per run of plugins, a header then the input ring CueRider
/// writes and the output ring the host writes (interleaved f32, `capacity` frames each)
pub mod fx {
  use std::sync::atomic::{AtomicU32, AtomicU64};

  /// "CRFX"
  pub const SEG_MAGIC: u32 = 0x4352_4658;
  pub const AUTO_SLOTS: usize = 32;

  #[repr(C)]
  pub struct SegHeader {
    pub magic: u32,
    pub channels: u32,
    pub rate: u32,
    pub capacity: u32,
    /// frames written into the input ring (by CueRider)
    pub in_written: AtomicU64,
    /// frames of output done (by the host)
    pub out_written: AtomicU64,
    /// the host has its plugins running
    pub ready: AtomicU32,
    /// the plugins' own latency, frames (written by the host)
    pub latency: AtomicU32,
    /// parameters faded from CueRider's audio thread: the host turns each changed one into
    /// a parameter event before processing
    pub auto: [AutoSlot; AUTO_SLOTS],
  }

  #[repr(C)]
  pub struct AutoSlot {
    /// plugin of the run, parameter id
    pub sub: AtomicU32,
    pub id: AtomicU32,
    /// f64 bits
    pub value: AtomicU64,
    /// bumped after each new value
    pub seq: AtomicU32,
    pub _pad: u32,
  }

  /// segment `id` of CueRider process `pid`
  pub fn seg_name(pid: u32, id: u64) -> String {
    format!(r"Local\CueRider-fx-{pid}-{id}")
  }
  /// the event that wakes the host's audio thread
  pub fn wake_name(pid: u32) -> String {
    format!(r"Local\CueRider-fx-{pid}-wake")
  }
}

// the sizes every side was built with: a mismatch does not compile
const _: () = assert!(std::mem::size_of::<Index>() == 8 + 32 * 224);
const _: () = assert!(std::mem::size_of::<AudioHeader>() == 32);
const _: () = assert!(std::mem::size_of::<obs::Header>() == 200);
const _: () = assert!(std::mem::size_of::<daw::TapHeader>() == 160);
const _: () = assert!(std::mem::size_of::<fx::SegHeader>() == 808);

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn wide_fields_round_trip_and_cut() {
    let mut f = [7u16; 6];
    put_wide(&mut f, "abc");
    assert_eq!(wide(&f), "abc");
    put_wide(&mut f, "abcdefgh");
    assert_eq!(wide(&f), "abcde");
    assert_eq!(f[5], 0);
  }
}
