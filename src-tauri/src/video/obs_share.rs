//! Video buses for the CueRider OBS plugin (obs-plugin/): the frames stay on the graphics
//! card. Each bus draws into three shared textures in turn and says, in a small named
//! shared memory, which one holds the latest frame; the plugin's "CueRider" source opens
//! them in OBS (same GPU) and draws them with no copy. An index lists the buses for the
//! source's picker. The layouts and names are shm-proto's (one copy for both sides).

use std::sync::atomic::Ordering;
use std::sync::Mutex;

pub use shm_proto::obs::*;
pub use shm_proto::{AudioHeader, Index, AUDIO_MAGIC, INDEX_MAGIC, MAX_BUSES};
use shm_proto::{now_ms, put_wide};

use crate::audio::live::ring_write;
use crate::shm::Shm;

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
pub use shm_proto::daw::{audio_name as daw_audio_name, INDEX_NAME as DAW_INDEX_NAME};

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
