//! Live sources: audio inputs (a sound card's inputs, a DAW track through the CueRider
//! Send plugin) played by voices (Mic cues).
//!
//! Every input writes into a *tap*: a ring of interleaved f32 frames that one writer fills
//! and overwrites (no read index, so any number of voices read it). A sound card's tap is
//! in this process; a DAW's tap is a named shared memory the plugin writes (the layout is
//! shared with daw-plugin/src/shared.rs). A voice reads its tap straight from the output
//! callback with `LiveReader`: resampled to the output rate, a small margin behind the
//! writer, its speed nudged by at most ±0.3 % so two clocks never drift apart.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::matrix::MAXC;

/// "CRVT"
pub const TAP_MAGIC: u32 = 0x4352_5654;
/// frames a tap holds (a power of two): ~0.7 s at 48 kHz
pub const TAP_CAPACITY: u32 = 32_768;

/// the head of a tap; interleaved f32 frames follow it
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

pub const TAP_HEADER: usize = std::mem::size_of::<TapHeader>();

/// a millisecond clock every process agrees on (the DAW plugin writes it too)
#[cfg(windows)]
pub fn now_ms() -> u64 {
  unsafe { windows::Win32::System::SystemInformation::GetTickCount64() }
}

#[cfg(not(windows))]
pub fn now_ms() -> u64 {
  use std::time::{SystemTime, UNIX_EPOCH};
  SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// where a tap's memory lives
enum Mem {
  /// this process (a sound card's inputs): u64 words, so the header is aligned
  Local(Box<[u64]>),
  /// a named shared memory another process writes (the DAW plugin)
  #[cfg(windows)]
  Shared(SharedView),
}

pub struct Tap {
  mem: Mem,
}

unsafe impl Send for Tap {}
unsafe impl Sync for Tap {}

impl Tap {
  /// a tap of `channels` at `rate`, written by this process
  pub fn local(rate: u32, channels: usize) -> Arc<Tap> {
    let channels = channels.max(1);
    let bytes = TAP_HEADER + TAP_CAPACITY as usize * channels * 4;
    let mem = vec![0u64; bytes.div_ceil(8)].into_boxed_slice();
    let tap = Tap { mem: Mem::Local(mem) };
    let h = tap.header_mut();
    h.rate = rate;
    h.channels = channels as u32;
    h.capacity = TAP_CAPACITY;
    std::sync::atomic::fence(Ordering::Release);
    h.magic = TAP_MAGIC;
    Arc::new(tap)
  }

  /// a DAW's tap (read only), if its plugin has made it
  #[cfg(windows)]
  pub fn open_shared(name: &str) -> Option<Arc<Tap>> {
    SharedView::open(name).map(|v| Arc::new(Tap { mem: Mem::Shared(v) }))
  }

  fn ptr(&self) -> *const u8 {
    match &self.mem {
      Mem::Local(m) => m.as_ptr() as *const u8,
      #[cfg(windows)]
      Mem::Shared(v) => v.ptr(),
    }
  }

  pub fn header(&self) -> &TapHeader {
    unsafe { &*(self.ptr() as *const TapHeader) }
  }

  #[allow(clippy::mut_from_ref)]
  fn header_mut(&self) -> &mut TapHeader {
    unsafe { &mut *(self.ptr() as *mut TapHeader) }
  }

  fn data(&self) -> *mut f32 {
    unsafe { self.ptr().add(TAP_HEADER) as *mut f32 }
  }

  /// the header is a tap's and its writer is alive
  pub fn live(&self) -> bool {
    let h = self.header();
    h.magic == TAP_MAGIC && h.capacity > 0 && h.rate > 0 && h.channels > 0 && now_ms().saturating_sub(h.heartbeat_ms.load(Ordering::Acquire)) <= 500
  }

  /// the writer's name (DAW track)
  pub fn name(&self) -> String {
    let n = &self.header().name;
    let len = n.iter().position(|c| *c == 0).unwrap_or(n.len());
    String::from_utf16_lossy(&n[..len])
  }

  /// the loudest sample of channels `pick` over the last `frames` frames (meters)
  pub fn peak(&self, pick: &[usize], frames: u64) -> f32 {
    let h = self.header();
    if h.magic != TAP_MAGIC || h.capacity == 0 {
      return 0.0;
    }
    let (ch, cap) = (h.channels as usize, h.capacity as u64);
    let written = h.written.load(Ordering::Acquire);
    let data = self.data() as *const f32;
    let mut p = 0f32;
    for k in written.saturating_sub(frames.min(cap - 1))..written {
      for &c in pick.iter().filter(|c| **c < ch) {
        p = p.max(unsafe { *data.add(((k % cap) as usize) * ch + c) }.abs());
      }
    }
    p
  }

  /// channel `ch`'s samples from frame `from` to the last written (at most a ring's worth:
  /// a reader that fell further behind skips ahead); returns where to read next time
  pub fn read_channel(&self, from: u64, ch: usize, out: &mut Vec<f32>) -> u64 {
    let h = self.header();
    if h.magic != TAP_MAGIC || h.capacity == 0 || ch >= h.channels as usize {
      return from;
    }
    let (chs, cap) = (h.channels as usize, h.capacity as u64);
    let written = h.written.load(Ordering::Acquire);
    let start = from.max(written.saturating_sub(cap - 1)).min(written);
    let data = self.data() as *const f32;
    for k in start..written {
      out.push(unsafe { *data.add(((k % cap) as usize) * chs + ch) });
    }
    written
  }

  /// frames written so far
  pub fn written(&self) -> u64 {
    self.header().written.load(Ordering::Acquire)
  }

  /// appends interleaved frames (`channels` wide); the single writer only (local taps)
  pub fn write(&self, samples: &[f32]) {
    let Mem::Local(_) = &self.mem else { return };
    let h = self.header();
    let ch = h.channels as usize;
    let cap = h.capacity as u64;
    let data = self.data();
    let mut pos = h.written.load(Ordering::Relaxed);
    for frame in samples.chunks_exact(ch) {
      let at = ((pos % cap) * ch as u64) as usize;
      unsafe { std::ptr::copy_nonoverlapping(frame.as_ptr(), data.add(at), ch) };
      pos += 1;
    }
    h.written.store(pos, Ordering::Release);
    h.heartbeat_ms.store(now_ms(), Ordering::Release);
  }
}

/// a read-only view of a named shared memory (the DAW plugin's tap)
#[cfg(windows)]
struct SharedView {
  handle: windows::Win32::Foundation::HANDLE,
  view: windows::Win32::System::Memory::MEMORY_MAPPED_VIEW_ADDRESS,
}

#[cfg(windows)]
impl SharedView {
  fn open(name: &str) -> Option<SharedView> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Memory::{MapViewOfFile, OpenFileMappingW, FILE_MAP_READ};
    unsafe {
      let handle = OpenFileMappingW(FILE_MAP_READ.0, false, &HSTRING::from(name)).ok()?;
      let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, 0);
      if view.Value.is_null() {
        let _ = CloseHandle(handle);
        return None;
      }
      Some(SharedView { handle, view })
    }
  }

  fn ptr(&self) -> *const u8 {
    self.view.Value as *const u8
  }
}

#[cfg(windows)]
impl Drop for SharedView {
  fn drop(&mut self) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Memory::UnmapViewOfFile;
    unsafe {
      let _ = UnmapViewOfFile(self.view);
      let _ = CloseHandle(self.handle);
    }
  }
}

/// how fast the speed follows the margin, and its limit (±0.3 %: inaudible)
const GAIN: f64 = 0.5;
const MAX_ADJUST: f64 = 0.003;
/// beyond the writer's largest write: scheduling jitter (seconds)
const JITTER_S: f64 = 0.003;

fn hermite(xm1: f32, x0: f32, x1: f32, x2: f32, t: f32) -> f32 {
  let c = (x1 - xm1) * 0.5;
  let v = x0 - x1;
  let w = c + v;
  let a = w + v + (x2 - x0) * 0.5;
  let b = w + a;
  ((a * t - b) * t + c) * t + x0
}

/// reads a tap at another rate, a margin behind its writer (see the module doc)
pub struct LiveReader {
  /// output rate
  rate: f64,
  /// frames read at once
  block: u32,
  /// read position in the tap's frame count (fractional)
  pos: f64,
  synced: bool,
  adjust: f64,
  last_written: u64,
  /// the writer's largest write lately (tap frames): the margin covers it
  chunk: f64,
}

impl LiveReader {
  pub fn new(rate: u32, block: u32) -> LiveReader {
    LiveReader { rate: rate.max(1) as f64, block: block.clamp(16, 16384), pos: 0.0, synced: false, adjust: 0.0, last_written: 0, chunk: 0.0 }
  }

  /// the margin (tap frames) kept behind the writer
  fn target(&self, src_rate: f64, cap: f64) -> f64 {
    (self.block as f64 * src_rate / self.rate + self.chunk + JITTER_S * src_rate).min(cap / 4.0)
  }

  /// fills `out` (interleaved, `pick.len()` channels) with the tap's channels `pick`;
  /// silence while the tap is not there or its writer stopped
  pub fn render(&mut self, tap: &Tap, pick: &[usize], out: &mut [f32]) {
    let n = pick.len().max(1);
    if !tap.live() {
      self.synced = false;
      return out.fill(0.0);
    }
    let h = tap.header();
    let data = tap.data() as *const f32;
    let ch = h.channels as usize;
    let written = h.written.load(Ordering::Acquire);
    let cap = h.capacity as u64;
    let src_rate = h.rate as f64;
    // the writer's write size, followed (grows at once, shrinks slowly)
    if written > self.last_written {
      let jump = (written - self.last_written) as f64;
      if self.last_written > 0 && jump < cap as f64 / 4.0 {
        self.chunk = if jump > self.chunk { jump } else { self.chunk * 0.9995 + jump * 0.0005 };
      }
      self.last_written = written;
    }
    let target = self.target(src_rate, cap as f64);
    let w = written as f64;
    if !self.synced || self.pos > w || w - self.pos > cap as f64 / 2.0 {
      self.pos = (w - target - 2.0).max(0.0);
      self.adjust = 0.0;
      self.synced = true;
    }
    let err = (w - self.pos - target) / src_rate;
    let want = (err * GAIN).clamp(-MAX_ADJUST, MAX_ADJUST);
    self.adjust += (want - self.adjust) * 0.02;
    let step = src_rate / self.rate * (1.0 + self.adjust);
    let oldest = written.saturating_sub(cap - 1);
    let at = |k: u64, c: usize| -> f32 {
      let k = k.max(oldest);
      if c >= ch {
        return 0.0;
      }
      unsafe { *data.add(((k % cap) as usize) * ch + c) }
    };
    for (f, frame) in out.chunks_exact_mut(n).enumerate() {
      let i = self.pos.floor() as u64;
      if i + 2 >= written {
        // ran dry: silence, and start again with the margin next time
        out[f * n..].fill(0.0);
        self.synced = false;
        return;
      }
      let t = (self.pos - i as f64) as f32;
      let im1 = i.saturating_sub(1);
      for (o, &c) in frame.iter_mut().zip(pick) {
        *o = hermite(at(im1, c), at(i, c), at(i + 1, c), at(i + 2, c), t);
      }
      self.pos += step;
    }
  }

  #[cfg(test)]
  fn margin(&self, tap: &Tap) -> f64 {
    (tap.header().written.load(Ordering::Relaxed) as f64 - self.pos) / tap.header().rate as f64
  }
}

/// frames a live source reads from its tap at once
pub const LIVE_BLOCK: usize = 64;

/// what a voice playing an input reads from (inside `Source`)
pub struct LiveSource {
  tap: Arc<Tap>,
  pick: Vec<usize>,
  reader: LiveReader,
  buf: Box<[f32]>,
  len: usize,
  at: usize,
}

impl LiveSource {
  /// the tap's channels `pick` at `rate` (allocates: made off the audio thread)
  pub fn new(tap: Arc<Tap>, pick: &[usize], rate: u32) -> LiveSource {
    let pick: Vec<usize> = pick.iter().copied().take(MAXC).collect();
    let pick = if pick.is_empty() { vec![0] } else { pick };
    let n = pick.len();
    LiveSource { tap, pick, reader: LiveReader::new(rate, LIVE_BLOCK as u32), buf: vec![0.0; LIVE_BLOCK * n].into_boxed_slice(), len: 0, at: 0 }
  }

  pub fn channels(&self) -> usize {
    self.pick.len()
  }

  /// the next frame (its first `channels()` samples)
  #[inline]
  pub fn next_frame(&mut self) -> [f32; MAXC] {
    let n = self.pick.len();
    if self.at >= self.len {
      self.reader.render(&self.tap, &self.pick, &mut self.buf);
      self.len = LIVE_BLOCK;
      self.at = 0;
    }
    let mut f = [0f32; MAXC];
    f[..n].copy_from_slice(&self.buf[self.at * n..self.at * n + n]);
    self.at += 1;
    f
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// a sound card at 44.1 kHz writing 10 ms blocks of a 1 kHz tone on channel 2 of 4,
  /// with a clock 0.05 % fast; the output at 48 kHz pulls 64 frames at a time: a minute
  /// later no gap, the margin small, the tone right
  #[test]
  fn follows_another_clock_without_gaps() {
    run(44100, 48000.0, 1.0005, 441);
  }

  /// the other way round, with the big blocks a DAW writes (1024 at 48 kHz)
  #[test]
  fn follows_a_slower_clock_and_big_writes() {
    run(48000, 44100.0, 0.9995, 1024);
  }

  fn run(src_rate: u32, out_rate: f64, drift: f64, write_block: usize) {
    let tap = Tap::local(src_rate, 4);
    let mut src = LiveSource::new(tap.clone(), &[1], out_rate as u32);
    let writer_rate = src_rate as f64 * drift;
    let (mut written_t, mut phase) = (0.0f64, 0.0f64);
    let mut out = Vec::new();
    let mut gaps = 0;
    let frames = (60.0 * out_rate) as usize;
    let mut block = vec![0f32; write_block * 4];
    for k in 0..frames {
      let now = (k + 1) as f64 / out_rate;
      while written_t + write_block as f64 / writer_rate <= now + 0.002 {
        for f in block.chunks_exact_mut(4) {
          f.fill(0.0);
          f[1] = (phase * std::f64::consts::TAU).sin() as f32 * 0.5;
          phase += 1000.0 / src_rate as f64;
        }
        tap.write(&block);
        written_t += write_block as f64 / writer_rate;
      }
      let was = src.reader.synced;
      let f = src.next_frame();
      if k > 48000 && src.at == 1 && was && !src.reader.synced {
        gaps += 1;
      }
      if k + 100_000 > frames {
        out.push(f[0]);
      }
    }
    assert_eq!(gaps, 0, "ran dry");
    let ups = out.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f64;
    let secs = out.len() as f64 / out_rate;
    assert!((ups / secs - 1000.0 * drift).abs() < 3.0, "{} Hz", ups / secs);
    let margin = src.reader.margin(&tap);
    // about one write plus a little: low latency
    let most = write_block as f64 / src_rate as f64 + 0.012;
    assert!(margin > 0.0 && margin < most, "margin {margin} s");
  }

  #[test]
  fn silence_without_a_writer() {
    let tap = Tap::local(48000, 2);
    let mut src = LiveSource::new(tap, &[0, 1], 48000);
    for _ in 0..200 {
      assert_eq!(src.next_frame()[..2], [0.0, 0.0]);
    }
  }

  #[test]
  fn layout_matches_the_plugin() {
    // daw-plugin/src/shared.rs asserts the same size
    assert_eq!(TAP_HEADER, 160);
  }
}
