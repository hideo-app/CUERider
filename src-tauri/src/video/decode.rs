//! Video decoding with Media Foundation (Windows' own decoders): one thread per playing
//! video. It follows the cue's play order (`Timeline`): loops and skips are jumps in the
//! file, and every frame carries its play time `p`. Frames are NV12 (luma + interleaved
//! chroma), the decoders' native layout, converted to RGB by the GPU.

use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TryRecvError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Once;
use std::thread;
use std::time::Duration;

use windows::core::{Interface, GUID, HSTRING};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::{D3D11CreateDevice, ID3D11Device, ID3D11Multithread, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::Variant::VT_I8;

use super::mp4;
use super::timeline::{Cursor, Timeline};
use crate::audio::plan::PlanSpec;

pub struct Frame {
  pub gen: u32,
  /// play time (file seconds played, see `Timeline`)
  pub p: f64,
  /// buffer size (NV12, rows of `w` bytes)
  pub w: u32,
  pub h: u32,
  /// visible part and its pixel aspect (width / height of one pixel)
  pub vw: u32,
  pub vh: u32,
  pub par: f64,
  pub bt709: bool,
  pub full_range: bool,
  pub data: Vec<u8>,
}

pub enum Item {
  /// playing from play time `p0` (start or seek); `total` = play time at the end (None = endless);
  /// `hardware`: decoded by the GPU
  Started { gen: u32, p0: f64, total: Option<f64>, hardware: bool },
  Frame(Frame),
  /// frames already sent from play time `from` on are wrong (a devamp changed the order)
  Cut { from: f64 },
  Total(Option<f64>),
  /// the pass a devamp left ends at this play time
  SliceEnd(f64),
  /// nothing after this play time
  End { gen: u32, p: f64 },
  Error(String),
}

pub enum Cmd {
  /// play from `time` cue seconds after the start point, new generation `gen`
  Seek { gen: u32, time: f64 },
  Devamp { p: f64, whole: bool },
  /// the cue's range or loops were edited at play time `p`: from where it is, under `spec`,
  /// its play time going on (as the sound, audio::Op::Replan)
  Replan { gen: u32, spec: PlanSpec, p: f64 },
}

pub struct Decoder {
  tx: Sender<Cmd>,
  pub rx: Receiver<Item>,
  recycle: Sender<Vec<u8>>,
}

impl Decoder {
  pub fn spawn(path: String, spec: PlanSpec, offset: f64, rate: f64) -> Decoder {
    let (tx, cmd_rx) = mpsc::channel();
    // a few frames ahead: enough to cross a loop point while the decoder seeks
    let (item_tx, rx) = mpsc::sync_channel(4);
    let (recycle, recycled) = mpsc::channel();
    let err_tx = item_tx.clone();
    thread::Builder::new()
      .name("cuerider-video-decode".into())
      .spawn(move || {
        let mut d = Worker { cmd: cmd_rx, out: item_tx, recycled, spec, rate, gen: 0, shift: 0.0, hw: None };
        if let Err(e) = d.run(&path, offset) {
          let _ = err_tx.send(Item::Error(e));
        }
      })
      .expect("video decode thread");
    Decoder { tx, rx, recycle }
  }

  pub fn send(&self, c: Cmd) {
    let _ = self.tx.send(c);
  }

  /// give a frame buffer back for reuse
  pub fn recycle(&self, data: Vec<u8>) {
    let _ = self.recycle.send(data);
  }
}

/// decoding threads alive, and those decoding on the GPU (Performance panel)
pub static DECODERS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static HW_DECODERS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

struct Counted(&'static std::sync::atomic::AtomicU32);
impl Counted {
  fn new(c: &'static std::sync::atomic::AtomicU32) -> Counted {
    c.fetch_add(1, Ordering::Relaxed);
    Counted(c)
  }
}
impl Drop for Counted {
  fn drop(&mut self) {
    self.0.fetch_sub(1, Ordering::Relaxed);
  }
}

/// use the GPU's video decoder when there is one (Settings → Video)
static HARDWARE: AtomicBool = AtomicBool::new(true);

pub fn set_hardware(on: bool) {
  HARDWARE.store(on, Ordering::Relaxed);
}

/**
 * Hardware decoding (DXVA): Media Foundation gets a Direct3D 11 device and uses the
 * GPU's decoder; the frames are read back to memory like software ones. One device per
 * decoding thread, shared by its readers.
 */
struct Hardware {
  _device: ID3D11Device,
  manager: IMFDXGIDeviceManager,
}

fn video_device() -> windows::core::Result<ID3D11Device> {
  let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0];
  let mut device = None;
  unsafe {
    D3D11CreateDevice(
      None,
      D3D_DRIVER_TYPE_HARDWARE,
      Default::default(),
      D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
      Some(&levels),
      D3D11_SDK_VERSION,
      Some(&mut device),
      None,
      None,
    )?;
  }
  device.ok_or_else(windows::core::Error::empty)
}

impl Hardware {
  fn new() -> windows::core::Result<Hardware> {
    let device = video_device()?;
    unsafe {
      // the decoder uses it from its own threads
      let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
      let mut token = 0u32;
      let mut manager = None;
      MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
      let manager = manager.ok_or_else(windows::core::Error::empty)?;
      manager.ResetDevice(&device, token)?;
      Ok(Hardware { _device: device, manager })
    }
  }
}

/// the GPU hardware decoding would use (None: no Direct3D 11 video device)
pub fn hardware_adapter() -> Option<String> {
  let device = video_device().ok()?;
  unsafe {
    let desc = device.cast::<IDXGIDevice>().ok()?.GetAdapter().ok()?.GetDesc().ok()?;
    let n = desc.Description.iter().position(|c| *c == 0).unwrap_or(desc.Description.len());
    Some(String::from_utf16_lossy(&desc.Description[..n]))
  }
}

fn mf_startup() {
  static START: Once = Once::new();
  START.call_once(|| unsafe {
    let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);
  });
}

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

#[derive(Clone, Copy)]
struct Format {
  w: u32,
  h: u32,
  vw: u32,
  vh: u32,
  par: f64,
  stride: i32,
  bt709: bool,
  full_range: bool,
}

impl Format {
  fn read(reader: &IMFSourceReader) -> Result<Format, String> {
    unsafe {
      let mt = reader.GetCurrentMediaType(VIDEO).map_err(|e| e.message())?;
      let size = mt.GetUINT64(&MF_MT_FRAME_SIZE).map_err(|e| e.message())?;
      let (w, h) = ((size >> 32) as u32, size as u32);
      let stride = mt.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or(w as i32);
      let (mut vw, mut vh) = (w, h);
      let mut area = MFVideoArea::default();
      let blob = std::slice::from_raw_parts_mut(&mut area as *mut _ as *mut u8, std::mem::size_of::<MFVideoArea>());
      if mt.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, blob, None).is_ok() && area.Area.cx > 0 && area.Area.cy > 0 {
        vw = (area.Area.cx as u32).min(w);
        vh = (area.Area.cy as u32).min(h);
      }
      let par = mt
        .GetUINT64(&MF_MT_PIXEL_ASPECT_RATIO)
        .ok()
        .map(|r| ((r >> 32) as f64, (r as u32) as f64))
        .filter(|(n, d)| *n > 0.0 && *d > 0.0)
        .map(|(n, d)| n / d)
        .unwrap_or(1.0);
      let bt709 = match mt.GetUINT32(&MF_MT_YUV_MATRIX) {
        Ok(m) => m == MFVideoTransferMatrix_BT709.0 as u32,
        Err(_) => h >= 720,
      };
      let full_range = mt.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE).map(|r| r == MFNominalRange_0_255.0 as u32).unwrap_or(false);
      Ok(Format { w, h, vw, vh, par, stride, bt709, full_range })
    }
  }
}

struct Worker {
  cmd: Receiver<Cmd>,
  out: SyncSender<Item>,
  recycled: Receiver<Vec<u8>>,
  spec: PlanSpec,
  rate: f64,
  gen: u32,
  /// reader time − presentation time (MP4 edit list the reader ignores)
  shift: f64,
  hw: Option<Hardware>,
}

/// frames the lookahead reader keeps ready at the start of the next pass
const AHEAD_FRAMES: usize = 3;

/// memory for the frames of a loop (≈ 7 s of 1080p): its repeats need no decoding
const CACHE_BYTES: usize = 512 << 20;

/**
 * The frames of a pass that loops, kept from its first time through: the repeats come
 * from memory, so a loop point far from a key frame costs nothing. Longer loops than
 * the budget are decoded again each time (helped by the lookahead reader).
 */
struct Cache {
  /// the segment it holds
  index: usize,
  /// `p` = seconds from the pass start
  frames: Vec<Frame>,
  bytes: usize,
  /// the whole pass is in
  complete: bool,
  /// the pass ended with the file
  eos: bool,
  /// frame duration
  dur: f64,
  /// the first frame after the pass (file time, frame): the start of a contiguous next pass
  after: Option<(f64, Frame)>,
}

impl Cache {
  fn new(index: usize) -> Cache {
    Cache { index, frames: Vec::new(), bytes: 0, complete: false, eos: false, dur: 1.0 / 30.0, after: None }
  }
}

/// one Media Foundation reader on the file, with what it last told about its frames
struct Reader {
  r: IMFSourceReader,
  fmt: Format,
  /// duration of the last frame (s)
  dur: f64,
  /// decoding on the GPU
  hardware: bool,
}

/// one step of a reader: a frame (or none) at presentation time `t`, or the end of the file
struct Read {
  sample: Option<IMFSample>,
  t: f64,
  eos: bool,
}

impl Reader {
  /// on the GPU when `hw` is given and it can, else in software
  fn open(path: &str, hw: Option<&Hardware>) -> Result<Reader, String> {
    if let Some(hw) = hw {
      match open(path, Some(&hw.manager)).map_err(|e| e.message()).and_then(|r| Format::read(&r).map(|f| (r, f))) {
        Ok((r, fmt)) => return Ok(Reader { r, fmt, dur: 1.0 / 30.0, hardware: true }),
        Err(e) => log::info!("video: hardware decoding not available for {path} ({e}), software"),
      }
    }
    let r = open(path, None).map_err(|e| format!("unreadable video: {e}"))?;
    let fmt = Format::read(&r)?;
    Ok(Reader { r, fmt, dur: 1.0 / 30.0, hardware: false })
  }

  fn read(&mut self, shift: f64) -> Result<Read, String> {
    let (mut flags, mut ts, mut sample) = (0u32, 0i64, None::<IMFSample>);
    unsafe { self.r.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample)) }.map_err(|e| format!("Video: {}", e.message()))?;
    if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
      self.fmt = Format::read(&self.r)?;
    }
    if let Some(d) = sample.as_ref().and_then(|s| unsafe { s.GetSampleDuration() }.ok()).filter(|d| *d > 0) {
      self.dur = d as f64 / 1e7;
    }
    Ok(Read { sample, t: ts as f64 / 1e7 - shift, eos: flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 })
  }

  fn seek(&self, t: f64, shift: f64) {
    seek(&self.r, t + shift);
  }
}

/**
 * A second reader that gets the next pass ready while this one plays: a loop or a skip
 * jumps to a point the decoder can only reach from the key frame before it, which may be
 * seconds of decoding away. The lookahead reader does that during the current pass, and
 * at the jump the two readers swap: no gap, however far apart the key frames are.
 */
struct Ahead {
  reader: Option<Reader>,
  /// the pass it is getting ready
  next: Option<Cursor>,
  frames: VecDeque<Frame>,
  done: bool,
  /// it failed once: plain seeks from then on
  broken: bool,
}

impl Ahead {
  fn same(a: &Cursor, b: &Cursor) -> bool {
    a.pass.index == b.pass.index && (a.acc - b.acc).abs() < 1e-9
  }
}

impl Worker {
  /// send what fits; false while the player's queue is full
  fn flush(&self, outbox: &mut VecDeque<Item>) -> Result<bool, String> {
    while let Some(item) = outbox.pop_front() {
      match self.out.try_send(item) {
        Ok(()) => {}
        Err(mpsc::TrySendError::Full(item)) => {
          outbox.push_front(item);
          return Ok(false);
        }
        // the player is gone: stop quietly
        Err(mpsc::TrySendError::Disconnected(_)) => return Err(String::new()),
      }
    }
    Ok(true)
  }

  /// point the lookahead at the pass after `cur`, when getting there needs a jump
  fn plan_ahead(&self, path: &str, tl: &Timeline, cur: &Cursor, half: f64, ahead: &mut Ahead) {
    if ahead.broken {
      return;
    }
    let mut n = cur.clone();
    let wanted = (tl.advance(&mut n) && (n.pass.index == cur.pass.index || (n.pass.start - cur.pass.end).abs() >= half)).then_some(n);
    let same = match (&ahead.next, &wanted) {
      (Some(a), Some(b)) => Ahead::same(a, b),
      (None, None) => true,
      _ => false,
    };
    if same {
      return;
    }
    ahead.frames.clear();
    ahead.done = false;
    ahead.next = wanted;
    let Some(n) = &ahead.next else { return };
    if ahead.reader.is_none() {
      match Reader::open(path, self.hw.as_ref()) {
        Ok(r) => ahead.reader = Some(r),
        Err(_) => {
          ahead.broken = true;
          ahead.next = None;
          return;
        }
      }
    }
    ahead.reader.as_ref().unwrap().seek(n.pass.start, self.shift);
  }

  /// decode one more frame of the lookahead; false when it has nothing to do
  fn ahead_step(&self, ahead: &mut Ahead) -> bool {
    if ahead.done || ahead.broken {
      return false;
    }
    let (Some(n), Some(reader)) = (ahead.next.clone(), ahead.reader.as_mut()) else { return false };
    let read = match reader.read(self.shift) {
      Ok(r) => r,
      Err(_) => {
        ahead.broken = true;
        ahead.next = None;
        ahead.frames.clear();
        return false;
      }
    };
    if read.eos || read.sample.is_some() && read.t >= n.pass.end - 0.001 {
      // a pass shorter than the frames kept: the main loop sees its end
      ahead.done = true;
      return true;
    }
    let Some(sample) = read.sample else { return true };
    if read.t + reader.dur <= n.pass.start + 0.001 {
      return true;
    }
    let fmt = reader.fmt;
    match self.copy(&sample, &fmt, n.acc + (read.t - n.pass.start).max(0.0)) {
      Ok(f) => ahead.frames.push_back(f),
      Err(_) => {
        ahead.broken = true;
        return false;
      }
    }
    if ahead.frames.len() >= AHEAD_FRAMES {
      ahead.done = true;
    }
    true
  }

  /// a copy of a frame's pixels in a reused buffer
  fn dup(&self, f: &Frame, gen: u32, p: f64) -> Frame {
    let mut data = loop {
      match self.recycled.try_recv() {
        Ok(v) if v.capacity() >= f.data.len() => break v,
        Ok(_) => continue,
        Err(_) => break Vec::with_capacity(f.data.len()),
      }
    };
    data.clear();
    data.extend_from_slice(&f.data);
    Frame { gen, p, w: f.w, h: f.h, vw: f.vw, vh: f.vh, par: f.par, bt709: f.bt709, full_range: f.full_range, data }
  }

  /// the pass after `cur` repeats it (a loop)
  fn repeats(tl: &Timeline, cur: &Cursor) -> bool {
    let mut n = cur.clone();
    tl.advance(&mut n) && n.pass.index == cur.pass.index
  }

  fn run(&mut self, path: &str, offset: f64) -> Result<(), String> {
    unsafe {
      let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    mf_startup();
    if HARDWARE.load(Ordering::Relaxed) {
      self.hw = Hardware::new().map_err(|e| log::info!("video: no hardware decoding ({e})")).ok();
    }
    let _alive = Counted::new(&DECODERS);
    let mut reader = Reader::open(path, self.hw.as_ref())?;
    let _gpu = reader.hardware.then(|| Counted::new(&HW_DECODERS));
    let duration = unsafe {
      reader
        .r
        .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
        .map(|v| v.Anonymous.Anonymous.Anonymous.uhVal as f64 / 1e7)
        .unwrap_or(0.0)
    };
    self.shift = edit_shift(path, &reader.r);
    let mut tl = Timeline::new(self.spec.clone(), duration, Some(self.spec.start_at + offset.max(0.0)));
    let (mut cur, p0) = tl.start().ok_or_else(|| "Video: nothing to play between start and end".to_string())?;
    let mut outbox: VecDeque<Item> = VecDeque::new();
    let mut ahead = Ahead { reader: None, next: None, frames: VecDeque::new(), done: false, broken: false };
    let mut cache: Option<Cache> = None;
    // frames of the current pass go to the cache (it started at the pass start)
    let mut recording = false;
    // repeating the cached pass: next cached frame
    let mut replay: Option<usize> = None;
    outbox.push_back(Item::Started { gen: 0, p0, total: tl.total(&cur), hardware: reader.hardware });
    // frames before this file time are only decoded (after a jump)
    let mut from: Option<f64> = Some(cur.file_time(p0));
    reader.seek(cur.file_time(p0), self.shift);
    if p0 < 1e-6 && Self::repeats(&tl, &cur) {
      cache = Some(Cache::new(cur.pass.index));
      recording = true;
    }
    let mut ended = false;
    // play time just after the last frame decoded
    let mut last_p = p0;

    loop {
      // commands from the player
      loop {
        let c = if ended && outbox.is_empty() {
          match self.cmd.recv_timeout(Duration::from_millis(50)) {
            Ok(c) => c,
            Err(mpsc::RecvTimeoutError::Timeout) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
          }
        } else {
          match self.cmd.try_recv() {
            Ok(c) => c,
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => return Ok(()),
          }
        };
        match c {
          Cmd::Seek { gen, time } => {
            self.gen = gen;
            let end = self.spec.end(duration);
            let mut t = self.spec.start_at + time.max(0.0) * self.rate;
            if end > 0.0 {
              t = t.min((end - 0.05).max(self.spec.start_at));
            }
            tl = Timeline::new(self.spec.clone(), duration, Some(t));
            let Some((c, p0)) = tl.start() else { continue };
            cur = c;
            // nothing queued here is wanted any more
            outbox.clear();
            outbox.push_back(Item::Started { gen, p0, total: tl.total(&cur), hardware: reader.hardware });
            replay = None;
            recording = false;
            if cache.as_ref().is_some_and(|c| c.complete && c.index == cur.pass.index) {
              // inside the cached loop: play it from memory from there (the reader stays put)
              let c = cache.as_ref().unwrap();
              replay = Some(c.frames.iter().position(|f| f.p + c.dur > p0 + 0.001).unwrap_or(c.frames.len()));
            } else {
              cache = None;
              from = Some(cur.file_time(p0));
              reader.seek(cur.file_time(p0), self.shift);
            }
            ended = false;
          }
          Cmd::Replan { gen, spec, p } => {
            // the layer dropped everything of the old generation: whatever happens, what it
            // gets from here on carries the new one (else it waits for frames that never come)
            self.gen = gen;
            // where it is now: the pass's segment and file time (past the end: it ends there)
            let Ok(c) = tl.locate(p) else {
              outbox.clear();
              outbox.push_back(Item::End { gen, p: cur.end() });
              ended = true;
              continue;
            };
            let (index, file) = (c.pass.index, c.file_time(p));
            let old = self.spec.build(duration);
            self.spec = spec;
            let time = self.spec.build(duration).resume_point(&old, index, file);
            tl = Timeline::new(self.spec.clone(), duration, Some(time)).at_play_time(p);
            let Some((c, p0)) = tl.start() else {
              // nothing left to play under the new plan: it ends where it is
              outbox.clear();
              outbox.push_back(Item::End { gen, p });
              ended = true;
              continue;
            };
            cur = c;
            outbox.clear();
            outbox.push_back(Item::Started { gen, p0, total: tl.total(&cur), hardware: reader.hardware });
            replay = None;
            recording = false;
            cache = None;
            from = Some(cur.file_time(p0));
            reader.seek(cur.file_time(p0), self.shift);
            ended = false;
          }
          Cmd::Devamp { p, whole } => {
            let slice_end = tl.devamp(p, whole);
            outbox.push_back(Item::SliceEnd(slice_end));
            if p >= cur.acc {
              // still decoding that pass: the plan just changes from here on
              tl.sync(&mut cur);
            } else if !ended {
              // already past that pass: go back to where it ends now
              outbox.retain(|i| !matches!(i, Item::Frame(f) if f.p >= slice_end));
              outbox.push_back(Item::Cut { from: slice_end });
              replay = None;
              recording = false;
              cache = None;
              match tl.locate(slice_end) {
                Ok(c) => {
                  cur = c;
                  from = Some(cur.pass.start);
                  reader.seek(cur.pass.start, self.shift);
                }
                Err(end) => {
                  outbox.push_back(Item::End { gen: self.gen, p: end });
                  ended = true;
                }
              }
            }
            outbox.push_back(Item::Total(tl.total(&cur)));
          }
        }
      }

      if !self.flush(&mut outbox)? {
        // the player has enough frames: use the time to get the next jump ready
        if replay.is_none() || !Self::repeats(&tl, &cur) {
          self.plan_ahead(path, &tl, &cur, reader.dur * 0.5, &mut ahead);
        }
        if !self.ahead_step(&mut ahead) {
          thread::sleep(Duration::from_millis(3));
        }
        continue;
      }
      if ended {
        continue;
      }

      // a loop pass played again from memory
      if let Some(i) = replay {
        let c = cache.as_ref().unwrap();
        if let Some(f) = c.frames.get(i) {
          let frame = self.dup(f, self.gen, cur.acc + f.p);
          outbox.push_back(Item::Frame(frame));
          replay = Some(i + 1);
          continue;
        }
        replay = None;
        let prev = cur.pass;
        if !tl.advance(&mut cur) {
          outbox.push_back(Item::End { gen: self.gen, p: cur.end() });
          ended = true;
          continue;
        }
        if cur.pass.index == c.index {
          replay = Some(0);
          continue;
        }
        // out of the loop
        let c = cache.take().unwrap();
        let contiguous = !c.eos && (cur.pass.start - prev.end).abs() < reader.dur * 0.5;
        if contiguous && c.after.is_some() {
          // the reader is right after the first frame of this pass, kept for this moment
          let (t, f) = c.after.unwrap();
          outbox.push_back(Item::Frame(Frame { gen: self.gen, p: cur.acc + (t - cur.pass.start).max(0.0), ..f }));
          from = None;
          continue;
        }
        for f in self.jump(&mut reader, &mut ahead, &cur, &mut from) {
          outbox.push_back(Item::Frame(f));
        }
        continue;
      }

      if replay.is_none() && !(recording && Self::repeats(&tl, &cur)) {
        self.plan_ahead(path, &tl, &cur, reader.dur * 0.5, &mut ahead);
      }

      // next frame
      let read = match reader.read(self.shift) {
        Ok(r) => r,
        Err(e) if reader.hardware => {
          // the GPU decoder gave up (device lost, out of sessions): software from here
          log::warn!("video: hardware decoding failed ({e}), software from here");
          self.hw = None;
          ahead = Ahead { reader: None, next: None, frames: VecDeque::new(), done: false, broken: false };
          reader = Reader::open(path, None)?;
          let at = cur.file_time(last_p.max(cur.acc));
          from = Some(at);
          reader.seek(at, self.shift);
          continue;
        }
        Err(e) => return Err(e),
      };
      let half = reader.dur * 0.5;
      // end of this pass (or of the file): a frame that starts before the end is shown
      if read.eos || read.sample.is_some() && read.t >= cur.pass.end - 0.001 {
        let prev = cur.pass;
        if recording {
          recording = false;
          if let Some(c) = cache.as_mut() {
            c.complete = true;
            c.eos = read.eos;
            c.dur = reader.dur;
            // the first frame past the end: where a contiguous next pass starts
            if let Some(s) = &read.sample {
              let fmt = reader.fmt;
              c.after = self.copy(s, &fmt, 0.0).ok().map(|f| (read.t, f));
            }
          }
        }
        if !tl.advance(&mut cur) {
          outbox.push_back(Item::End { gen: self.gen, p: cur.end() });
          ended = true;
          continue;
        }
        if cache.as_ref().is_some_and(|c| c.complete && c.index == cur.pass.index) {
          replay = Some(0);
          continue;
        }
        let contiguous = !read.eos && cur.pass.index != prev.index && (cur.pass.start - prev.end).abs() < half;
        let entering = !contiguous;
        // a loop starts with this pass: keep it in memory for the repeats
        if Self::repeats(&tl, &cur) && cache.as_ref().is_none_or(|c| c.index != cur.pass.index) {
          cache = Some(Cache::new(cur.pass.index));
          recording = true;
        }
        if entering {
          for f in self.jump(&mut reader, &mut ahead, &cur, &mut from) {
            if recording {
              Self::record(&mut cache, &mut recording, self.dup(&f, 0, f.p - cur.acc));
            }
            outbox.push_back(Item::Frame(f));
          }
          continue;
        }
      }
      let Some(sample) = read.sample else { continue };
      if let Some(f) = from {
        // the frame on screen at `from` started before it
        if read.t + reader.dur <= f + 0.001 {
          continue;
        }
        from = None;
      }
      let rel = (read.t - cur.pass.start).max(0.0);
      let fmt = reader.fmt;
      let frame = self.copy(&sample, &fmt, cur.acc + rel)?;
      last_p = frame.p + reader.dur;
      if recording {
        Self::record(&mut cache, &mut recording, self.dup(&frame, 0, rel));
      }
      outbox.push_back(Item::Frame(frame));
    }
  }

  /// keep a frame of a looping pass (`p` from the pass start), within the memory budget
  fn record(cache: &mut Option<Cache>, recording: &mut bool, f: Frame) {
    let Some(c) = cache.as_mut() else { return };
    if c.bytes + f.data.len() <= CACHE_BYTES {
      c.bytes += f.data.len();
      c.frames.push(f);
    } else {
      // too long to keep: repeats are decoded again (with the lookahead's help)
      *recording = false;
      *cache = None;
    }
  }

  /// go to the start of the pass `cur`: the lookahead's reader if it has it ready (its
  /// frames returned), a seek if not
  fn jump(&self, reader: &mut Reader, ahead: &mut Ahead, cur: &Cursor, from: &mut Option<f64>) -> Vec<Frame> {
    if ahead.next.as_ref().is_some_and(|n| Ahead::same(n, cur)) && ahead.reader.is_some() {
      // the lookahead is there (or nearly): finish it and take its place
      while self.ahead_step(ahead) {}
      if !ahead.broken {
        std::mem::swap(reader, ahead.reader.as_mut().unwrap());
        ahead.next = None;
        *from = None;
        return ahead
          .frames
          .drain(..)
          .map(|mut f| {
            f.gen = self.gen;
            f
          })
          .collect();
      }
    }
    *from = Some(cur.pass.start);
    reader.seek(cur.pass.start, self.shift);
    Vec::new()
  }

  fn copy(&self, sample: &IMFSample, f: &Format, p: f64) -> Result<Frame, String> {
    let (w, h) = (f.w as usize, f.h as usize);
    let size = w * h + w * (h / 2);
    let mut data = loop {
      match self.recycled.try_recv() {
        Ok(v) if v.capacity() >= size => break v,
        Ok(_) => continue,
        Err(_) => break Vec::with_capacity(size),
      }
    };
    data.clear();
    unsafe {
      let buf = sample.ConvertToContiguousBuffer().map_err(|e| e.message())?;
      if let Ok(b2) = buf.cast::<IMF2DBuffer2>() {
        // the buffer's length tells where the chroma plane starts (see `luma_rows`)
        let (mut ptr, mut start) = (std::ptr::null_mut(), std::ptr::null_mut());
        let (mut pitch, mut len) = (0i32, 0u32);
        b2.Lock2DSize(MF2DBuffer_LockFlags_Read, &mut ptr, &mut pitch, &mut start, &mut len).map_err(|e| e.message())?;
        let pitch_u = pitch.unsigned_abs() as usize;
        let rows = luma_rows(len as usize, pitch_u, h);
        if pitch > 0 && pitch_u >= w && len as usize >= pitch_u * (rows + h / 2) {
          copy_planes(ptr, pitch as isize, w, h, rows, &mut data);
        } else {
          data.resize(size, 128);
        }
        let _ = b2.Unlock2D();
      } else if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
        let mut ptr = std::ptr::null_mut();
        let mut pitch = 0i32;
        b2.Lock2D(&mut ptr, &mut pitch).map_err(|e| e.message())?;
        let len = b2.GetContiguousLength().unwrap_or(0) as usize;
        let rows = luma_rows(len, pitch.unsigned_abs() as usize, h);
        copy_planes(ptr, pitch as isize, w, h, rows, &mut data);
        let _ = b2.Unlock2D();
      } else {
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        buf.Lock(&mut ptr, None, Some(&mut len)).map_err(|e| e.message())?;
        let pitch = f.stride.unsigned_abs().max(f.w) as usize;
        let rows = luma_rows(len as usize, pitch, h);
        if len as usize >= pitch * (rows + h / 2) {
          copy_planes(ptr, pitch as isize, w, h, rows, &mut data);
        } else {
          data.resize(size, 128);
        }
        let _ = buf.Unlock();
      }
    }
    Ok(Frame { gen: self.gen, p, w: f.w, h: f.h, vw: f.vw, vh: f.vh, par: f.par, bt709: f.bt709, full_range: f.full_range, data })
  }
}

/// rows of the luma plane in a decoder's NV12 buffer: often more than the picture's `h`, the
/// surface padded to the codec's blocks (1080 → 1088 for H.264), and the chroma plane starts
/// after them. Taken from the buffer's length (luma + half as much chroma); `h` when that
/// does not say
fn luma_rows(len: usize, pitch: usize, h: usize) -> usize {
  if pitch == 0 {
    return h;
  }
  let rows = len / pitch * 2 / 3;
  // padding is a few rows (block alignment); anything else is not this layout
  if rows > h && rows <= h + 64 {
    rows
  } else {
    h
  }
}

/// NV12 with rows of `pitch` bytes, the chroma plane after `rows` luma rows → tightly packed
/// rows of `w` bytes, `h` luma rows then `h / 2` chroma rows
unsafe fn copy_planes(ptr: *const u8, pitch: isize, w: usize, h: usize, rows: usize, out: &mut Vec<u8>) {
  for y in 0..h {
    out.extend_from_slice(std::slice::from_raw_parts(ptr.offset(y as isize * pitch), w));
  }
  let uv = ptr.offset(rows as isize * pitch);
  for y in 0..h / 2 {
    out.extend_from_slice(std::slice::from_raw_parts(uv.offset(y as isize * pitch), w));
  }
}

fn open(path: &str, manager: Option<&IMFDXGIDeviceManager>) -> windows::core::Result<IMFSourceReader> {
  unsafe {
    let mut attrs: Option<IMFAttributes> = None;
    MFCreateAttributes(&mut attrs, 3)?;
    let attrs = attrs.ok_or_else(windows::core::Error::empty)?;
    if let Some(m) = manager {
      attrs.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, m)?;
      attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
    }
    // let the reader convert whatever the decoder gives to NV12
    attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
    let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), &attrs)?;
    reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
    reader.SetStreamSelection(VIDEO, true)?;
    let mt = MFCreateMediaType()?;
    mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
    mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
    reader.SetCurrentMediaType(VIDEO, None, &mt)?;
    Ok(reader)
  }
}

/**
 * Media Foundation's MP4 reader ignores the edit list: H.264 with B-frames (most
 * encoders) starts at the encoder delay (2 frames with ffmpeg) instead of 0, and the
 * picture would run late against the sound. The shift is taken from the file's `elst`
 * when the first frame really comes at that time (a reader that applies it gives 0).
 */
fn edit_shift(path: &str, reader: &IMFSourceReader) -> f64 {
  let Some(edit) = mp4::video_edit(path) else { return 0.0 };
  if edit.abs() < 0.0005 {
    return 0.0;
  }
  let mut first = None;
  for _ in 0..4 {
    let (mut flags, mut ts, mut sample) = (0u32, 0i64, None::<IMFSample>);
    if unsafe { reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample)) }.is_err() || flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
      break;
    }
    if sample.is_some() {
      first = Some(ts as f64 / 1e7);
      break;
    }
  }
  seek(reader, 0.0);
  match first {
    Some(t) if edit > 0.0 && (t - edit).abs() < 0.02 => edit,
    // an empty edit (the picture starts later) the reader left out
    Some(t) if edit < 0.0 && t.abs() < 0.02 => edit,
    _ => 0.0,
  }
}

/// move the reader to the key frame before `t` (reader seconds)
fn seek(reader: &IMFSourceReader, t: f64) {
  unsafe {
    let mut v = PROPVARIANT::default();
    let inner = &mut v.Anonymous.Anonymous;
    inner.vt = VT_I8;
    inner.Anonymous.hVal = (t.max(0.0) * 1e7) as i64;
    let _ = reader.SetCurrentPosition(&GUID::zeroed(), &v);
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::audio::plan::Slice;

  /// a 2 s, 25 fps test video; None without ffmpeg
  fn video(name: &str) -> Option<String> {
    let out = std::env::temp_dir().join(format!("cuerider-dec-{}-{name}.mp4", std::process::id()));
    for codec in ["libx264", "mpeg4"] {
      let ok = std::process::Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc=s=320x180:r=25:d=2", "-c:v", codec, "-pix_fmt", "yuv420p", "-g", "10"])
        .arg(&out)
        .status()
        .is_ok_and(|s| s.success());
      if ok {
        return Some(out.to_string_lossy().into_owned());
      }
    }
    eprintln!("ffmpeg not available: skipped");
    None
  }

  /// play times of the frames until the end; Started p0s
  fn run(dec: &Decoder, mut on_frame: impl FnMut(&Decoder, &Frame)) -> (Vec<f64>, Vec<f64>, Option<f64>) {
    let (mut ps, mut starts) = (Vec::new(), Vec::new());
    loop {
      match dec.rx.recv_timeout(Duration::from_secs(10)).expect("decoder stalled") {
        Item::Started { p0, .. } => starts.push(p0),
        Item::Frame(f) => {
          assert!(f.w >= 320 && f.h >= 180 && f.vw == 320 && f.vh == 180, "{}x{} ({}x{})", f.w, f.h, f.vw, f.vh);
          assert_eq!(f.data.len(), (f.w * f.h * 3 / 2) as usize);
          on_frame(dec, &f);
          ps.push(f.p);
          dec.recycle(f.data);
        }
        Item::End { p, .. } => return (ps, starts, Some(p)),
        Item::Error(e) => panic!("{e}"),
        _ => {}
      }
    }
  }

  fn plain(count: i32) -> PlanSpec {
    PlanSpec { start_at: 0.0, end_at: 0.0, slices: vec![], first_slice_play_count: 1, play_count: count }
  }

  #[test]
  fn chroma_plane_found_past_the_padded_rows() {
    // 180 rows: the decoder pads the surface to 192, the chroma plane comes after those
    let out = std::env::temp_dir().join(format!("cuerider-dec-{}-red.mp4", std::process::id()));
    let ok = std::process::Command::new("ffmpeg")
      .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=red:s=320x180:r=25:d=1", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
      .arg(&out)
      .status()
      .is_ok_and(|s| s.success());
    if !ok {
      eprintln!("ffmpeg not available: skipped");
      return;
    }
    let dec = Decoder::spawn(out.to_string_lossy().into_owned(), plain(1), 0.0, 1.0);
    let f = loop {
      match dec.rx.recv_timeout(Duration::from_secs(10)).expect("decoder stalled") {
        Item::Frame(f) => break f,
        Item::Error(e) => panic!("{e}"),
        Item::End { .. } => panic!("no frame"),
        _ => {}
      }
    };
    let (w, h) = (f.w as usize, f.h as usize);
    // every chroma row of the picture is red: U low, V high (no rows of luma read as colour)
    for y in 0..(f.vh as usize) / 2 {
      let row = &f.data[w * h + y * w..][..f.vw as usize];
      for px in row.chunks(2) {
        assert!(px[0] < 128 && px[1] > 200, "chroma row {y}: U {} V {}", px[0], px[1]);
      }
    }
  }

  #[test]
  fn luma_rows_from_the_buffer_length() {
    assert_eq!(luma_rows(1920 * 1088 * 3 / 2, 1920, 1080), 1088);
    assert_eq!(luma_rows(2048 * 1088 * 3 / 2, 2048, 1080), 1088);
    assert_eq!(luma_rows(1920 * 1080 * 3 / 2, 1920, 1080), 1080);
    // unknown or not this layout: the picture's rows
    assert_eq!(luma_rows(0, 1920, 1080), 1080);
    assert_eq!(luma_rows(1920 * 4000, 1920, 1080), 1080);
  }

  #[test]
  fn decodes_every_frame_in_order() {
    let Some(path) = video("plain") else { return };
    let (ps, starts, end) = run(&Decoder::spawn(path.clone(), plain(1), 0.0, 1.0), |_, _| {});
    assert_eq!(starts, vec![0.0]);
    assert!((49..=51).contains(&ps.len()), "{} frames {ps:?}", ps.len());
    assert!(ps[0] < 0.05 && ps.windows(2).all(|w| w[1] > w[0]));
    assert!((end.unwrap() - 2.0).abs() < 0.05, "{end:?}");
    let _ = std::fs::remove_file(path);
  }

  #[test]
  fn loops_on_one_time_axis() {
    let Some(path) = video("loop") else { return };
    let spec = PlanSpec { start_at: 0.5, end_at: 1.5, ..plain(3) };
    let (ps, _, end) = run(&Decoder::spawn(path.clone(), spec, 0.0, 1.0), |_, _| {});
    // 3 × 1 s at 25 fps, play time running on across the loop points
    // a pass shows the frame on screen at its start and at its end: 26 frames each
    assert!((75..=78).contains(&ps.len()), "{} frames", ps.len());
    assert!(ps.windows(2).all(|w| w[1] > w[0] && w[1] - w[0] < 0.045), "{ps:?}");
    assert!((end.unwrap() - 3.0).abs() < 0.05);
    let _ = std::fs::remove_file(path);
  }

  #[test]
  fn an_edited_loop_goes_on_without_a_jump() {
    let Some(path) = video("replan") else { return };
    // an endless loop on 0..1, edited at about 1.3 s of play time to play 0..1 once: the
    // picture goes on from where it is (play time 1.3, file 0.3) and ends at that pass's end
    let spec = PlanSpec { end_at: 1.0, ..plain(0) };
    let mut at: Option<f64> = None;
    let mut after: Vec<f64> = Vec::new();
    let (_, starts, end) = run(&Decoder::spawn(path.clone(), spec, 0.0, 1.0), |d, f| {
      if at.is_none() && f.p > 1.3 {
        at = Some(f.p);
        d.send(Cmd::Replan { gen: 1, spec: PlanSpec { end_at: 1.0, ..plain(1) }, p: f.p });
      } else if f.gen == 1 {
        after.push(f.p);
      }
    });
    let at = at.expect("never reached 1.3 s");
    assert!(starts.len() == 2 && (starts[1] - at).abs() < 1e-9, "{starts:?} at {at}");
    assert!(after.first().is_some_and(|p| *p >= at - 0.05 && *p < at + 0.1), "{after:?}");
    assert!(after.windows(2).all(|w| w[1] > w[0]));
    // the pass it was in (1..2 of play time) is its last
    assert!((end.unwrap() - 2.0).abs() < 0.05, "{end:?}");
    let _ = std::fs::remove_file(path);
  }

  #[test]
  fn seeks_and_devamps() {
    let Some(path) = video("seek") else { return };
    // starts 0.4 s in, jumps to 1.2 s
    let mut seeked = false;
    let (ps, starts, _) = run(&Decoder::spawn(path.clone(), plain(1), 0.4, 1.0), |d, f| {
      if !seeked && f.p > 0.6 {
        seeked = true;
        d.send(Cmd::Seek { gen: 1, time: 1.2 });
      }
    });
    assert!((starts[0] - 0.4).abs() < 1e-9 && (starts[1] - 1.2).abs() < 1e-9, "{starts:?}");
    assert!(ps[0] >= 0.39 && ps[0] < 0.45, "{}", ps[0]);
    assert!(ps.iter().any(|p| (*p - 1.2).abs() < 0.03));

    // endless loop on the second half, left by a devamp
    let spec = PlanSpec { slices: vec![Slice { time: 1.0, play_count: -1 }], ..plain(1) };
    let mut sent = false;
    let (ps, _, end) = run(&Decoder::spawn(path.clone(), spec, 0.0, 1.0), |d, f| {
      if !sent && f.p > 2.3 {
        sent = true;
        d.send(Cmd::Devamp { p: f.p, whole: false });
      }
    });
    assert!(*ps.last().unwrap() > 2.3 && (end.unwrap() - 3.0).abs() < 0.05, "{end:?}");
    let _ = std::fs::remove_file(path);
  }
}

#[cfg(test)]
mod realtime {
  use super::*;
  use std::time::Instant;

  /// a loop 17 s after the only key frame (1080p) plays without a gap: frames taken at
  /// 25 fps never wait. Heavy: `cargo test -- --ignored loops_far`
  #[test]
  #[ignore]
  fn loops_far_from_key_frames_without_a_gap() {
    let out = std::env::temp_dir().join(format!("cuerider-gop-{}.mp4", std::process::id()));
    let made = std::process::Command::new("ffmpeg")
      .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=s=1920x1080:r=25:d=20,noise=alls=30:allf=t"])
      .args(["-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p", "-g", "1000", "-keyint_min", "1000", "-sc_threshold", "0"])
      .arg(&out)
      .status()
      .is_ok_and(|s| s.success());
    if !made {
      eprintln!("ffmpeg/libx264 not available: skipped");
      return;
    }
    let spec = PlanSpec { start_at: 17.0, end_at: 19.0, slices: vec![], first_slice_play_count: 1, play_count: 3 };
    let dec = Decoder::spawn(out.to_string_lossy().into_owned(), spec, 0.0, 1.0);
    let (mut frames, mut worst, mut first) = (0, Duration::ZERO, true);
    let started = Instant::now();
    loop {
      let asked = Instant::now();
      match dec.rx.recv_timeout(Duration::from_secs(20)).expect("stalled") {
        Item::Frame(f) => {
          let waited = asked.elapsed();
          // the repeats (the first pass is decoded live, from the far key frame)
          if !first && f.p >= 2.0 - 0.1 {
            worst = worst.max(waited);
          }
          first = false;
          frames += 1;
          dec.recycle(f.data);
          thread::sleep(Duration::from_millis(40));
        }
        Item::End { .. } => break,
        Item::Error(e) => panic!("{e}"),
        _ => {}
      }
    }
    let _ = std::fs::remove_file(&out);
    eprintln!("{frames} frames in {:?}, longest wait at a loop point {worst:?}", started.elapsed());
    assert!(frames >= 150, "{frames}");
    assert!(worst < Duration::from_millis(30), "a loop point waited {worst:?}");
  }

  /// a skipped slice jumps 5 s past the next key frame: the lookahead reader has the
  /// landing point ready. `cargo test -- --ignored skips_far`
  #[test]
  #[ignore]
  fn skips_far_from_key_frames_without_a_gap() {
    let out = std::env::temp_dir().join(format!("cuerider-skip-{}.mp4", std::process::id()));
    let made = std::process::Command::new("ffmpeg")
      .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=s=1280x720:r=25:d=10"])
      .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "1000", "-keyint_min", "1000", "-sc_threshold", "0"])
      .arg(&out)
      .status()
      .is_ok_and(|s| s.success());
    if !made {
      return;
    }
    use crate::audio::plan::Slice;
    let spec = PlanSpec { start_at: 0.0, end_at: 8.0, slices: vec![Slice { time: 2.0, play_count: 0 }, Slice { time: 7.0, play_count: 1 }], first_slice_play_count: 1, play_count: 1 };
    let dec = Decoder::spawn(out.to_string_lossy().into_owned(), spec, 0.0, 1.0);
    let (mut ps, mut worst) = (Vec::new(), Duration::ZERO);
    loop {
      let asked = Instant::now();
      match dec.rx.recv_timeout(Duration::from_secs(20)).expect("stalled") {
        Item::Frame(f) => {
          if !ps.is_empty() {
            worst = worst.max(asked.elapsed());
          }
          ps.push(f.p);
          dec.recycle(f.data);
          thread::sleep(Duration::from_millis(40));
        }
        Item::End { .. } => break,
        Item::Error(e) => panic!("{e}"),
        _ => {}
      }
    }
    let _ = std::fs::remove_file(&out);
    eprintln!("{} frames, longest wait {worst:?}", ps.len());
    assert!((75..=77).contains(&ps.len()), "{}", ps.len());
    assert!(ps.windows(2).all(|w| w[1] > w[0]));
    assert!(worst < Duration::from_millis(30), "the jump waited {worst:?}");
  }

  /// the GPU decodes the same pictures as the software decoder, faster
  /// (`cargo test -- --ignored --test-threads=1 gpu_decodes`)
  #[test]
  #[ignore]
  fn gpu_decodes_like_software() {
    let out = std::env::temp_dir().join(format!("cuerider-hw-{}.mp4", std::process::id()));
    let made = std::process::Command::new("ffmpeg")
      .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=s=1920x1080:r=25:d=8,noise=alls=20:allf=t"])
      .args(["-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p"])
      .arg(&out)
      .status()
      .is_ok_and(|s| s.success());
    if !made {
      return;
    }
    let mut runs = Vec::new();
    for hw in [true, false] {
      set_hardware(hw);
      let t0 = Instant::now();
      let dec = Decoder::spawn(out.to_string_lossy().into_owned(), PlanSpec { start_at: 0.0, end_at: 0.0, slices: vec![], first_slice_play_count: 1, play_count: 1 }, 0.0, 1.0);
      let (mut used_hw, mut n, mut sample) = (false, 0, Vec::new());
      loop {
        match dec.rx.recv_timeout(Duration::from_secs(30)).expect("stalled") {
          Item::Started { hardware, .. } => used_hw = hardware,
          Item::Frame(f) => {
            if n == 100 {
              // visible luma rows of one frame
              sample = f.data[..(f.w * f.vh) as usize].chunks(f.w as usize).flat_map(|r| r[..f.vw as usize].to_vec()).collect();
            }
            n += 1;
            dec.recycle(f.data);
          }
          Item::End { .. } => break,
          Item::Error(e) => panic!("{e}"),
          _ => {}
        }
      }
      let secs = t0.elapsed().as_secs_f64();
      eprintln!("hardware asked {hw}, used {used_hw}: {n} frames in {secs:.2} s ({:.0} fps)", n as f64 / secs);
      runs.push((used_hw, n, sample));
    }
    set_hardware(true);
    let _ = std::fs::remove_file(&out);
    assert!(!runs[1].0, "software run used the GPU");
    assert_eq!(runs[0].1, runs[1].1, "frame counts");
    let (a, b) = (&runs[0].2, &runs[1].2);
    assert_eq!(a.len(), b.len());
    let diff = a.iter().zip(b).map(|(x, y)| (*x as i32 - *y as i32).abs() as f64).sum::<f64>() / a.len() as f64;
    eprintln!("mean luma difference {diff:.3}");
    assert!(diff < 2.0, "{diff}");
  }
}
