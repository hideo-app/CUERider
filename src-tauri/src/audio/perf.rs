//! Load figures of the audio engine, cheap enough for the audio callback: a few atomics
//! per callback, read by the Performance panel about once a second.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// one output stream (device or virtual device)
#[derive(Default)]
pub struct StreamStats {
  pub calls: AtomicU64,
  /// time spent mixing, and the time the blocks last (ns)
  pub busy_ns: AtomicU64,
  pub budget_ns: AtomicU64,
  /// the heaviest callback since the last read, in ‰ of its block
  pub peak_permille: AtomicU32,
  /// callbacks that took longer than their block (the device may have glitched)
  pub late: AtomicU64,
}

impl StreamStats {
  #[inline]
  pub fn record(&self, busy: Duration, frames: usize, rate: u32) {
    if rate == 0 || frames == 0 {
      return;
    }
    let budget = frames as u64 * 1_000_000_000 / rate as u64;
    let busy = busy.as_nanos() as u64;
    self.calls.fetch_add(1, Ordering::Relaxed);
    self.busy_ns.fetch_add(busy, Ordering::Relaxed);
    self.budget_ns.fetch_add(budget, Ordering::Relaxed);
    self.peak_permille.fetch_max((busy * 1000 / budget.max(1)).min(u32::MAX as u64) as u32, Ordering::Relaxed);
    if busy > budget {
      self.late.fetch_add(1, Ordering::Relaxed);
    }
  }
}

static STATS: Mutex<Option<HashMap<u32, Arc<StreamStats>>>> = Mutex::new(None);

/// the figures of stream `serial` (made on first use)
pub fn stream(serial: u32) -> Arc<StreamStats> {
  let mut m = STATS.lock().unwrap();
  m.get_or_insert_with(HashMap::new).entry(serial).or_default().clone()
}

/// streams no longer open
pub fn forget_except(open: &[u32]) {
  if let Some(m) = STATS.lock().unwrap().as_mut() {
    m.retain(|s, _| open.contains(s));
  }
}

pub fn get(serial: u32) -> Option<Arc<StreamStats>> {
  STATS.lock().unwrap().as_ref().and_then(|m| m.get(&serial).cloned())
}

/// a playing voice found no decoded sound ready (the decoder fell behind)
pub static UNDERRUNS: AtomicU64 = AtomicU64::new(0);
/// decoding threads alive
pub static DECODERS: AtomicU32 = AtomicU32::new(0);

/// counts a decoding thread while it lives
pub struct DecoderAlive;
impl DecoderAlive {
  pub fn new() -> DecoderAlive {
    DECODERS.fetch_add(1, Ordering::Relaxed);
    DecoderAlive
  }
}
impl Drop for DecoderAlive {
  fn drop(&mut self) {
    DECODERS.fetch_sub(1, Ordering::Relaxed);
  }
}
