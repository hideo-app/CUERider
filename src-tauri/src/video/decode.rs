//! Video decoding with Media Foundation (Windows' own decoders): one thread per playing
//! video. It follows the cue's play order (`Timeline`): loops and skips are seeks in the
//! file, and every frame carries its play time `p`. Frames are NV12 (luma + interleaved
//! chroma), the decoders' native layout, converted to RGB by the GPU.

use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TryRecvError};
use std::sync::Once;
use std::thread;
use std::time::Duration;

use windows::core::{Interface, GUID, HSTRING};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::Variant::VT_I8;

use super::mp4;
use super::timeline::Timeline;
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
  /// playing from play time `p0` (start or seek); `total` = play time at the end (None = endless)
  Started { gen: u32, p0: f64, total: Option<f64> },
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
        let mut d = Worker { cmd: cmd_rx, out: item_tx, recycled, spec, rate, gen: 0, shift: 0.0 };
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
}

/// what the read loop does with the next sample
enum Want {
  /// frames before this file time are only decoded (after a seek)
  From(f64),
  Any,
}

impl Worker {
  fn send(&self, item: Item) -> Result<(), String> {
    // the player is gone: stop quietly
    self.out.send(item).map_err(|_| String::new())
  }

  fn run(&mut self, path: &str, offset: f64) -> Result<(), String> {
    unsafe {
      let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    mf_startup();
    let reader = open(path).map_err(|e| format!("unreadable video: {e}"))?;
    let duration = unsafe {
      reader
        .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
        .map(|v| v.Anonymous.Anonymous.Anonymous.uhVal as f64 / 1e7)
        .unwrap_or(0.0)
    };
    let mut fmt = Format::read(&reader)?;
    self.shift = edit_shift(path, &reader);
    let mut tl = Timeline::new(self.spec.clone(), duration, Some(self.spec.start_at + offset.max(0.0)));
    let (mut cur, p0) = tl.start().ok_or_else(|| "Video: nothing to play between start and end".to_string())?;
    self.send(Item::Started { gen: 0, p0, total: tl.total(&cur) })?;
    let mut want = Want::From(cur.file_time(p0));
    self.seek(&reader, cur.file_time(p0));
    let mut ended = false;
    let mut last_dur = 1.0 / 30.0;

    loop {
      // commands from the player
      loop {
        let c = if ended {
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
            self.send(Item::Started { gen, p0, total: tl.total(&cur) })?;
            want = Want::From(cur.file_time(p0));
            self.seek(&reader, cur.file_time(p0));
            ended = false;
          }
          Cmd::Devamp { p, whole } => {
            let slice_end = tl.devamp(p, whole);
            self.send(Item::SliceEnd(slice_end))?;
            if p >= cur.acc {
              // still decoding that pass: the plan just changes from here on
              tl.sync(&mut cur);
            } else if !ended {
              // already past that pass: go back to where it ends now
              self.send(Item::Cut { from: slice_end })?;
              match tl.locate(slice_end) {
                Ok(c) => {
                  cur = c;
                  want = Want::From(cur.pass.start);
                  self.seek(&reader, cur.pass.start);
                }
                Err(end) => {
                  self.send(Item::End { gen: self.gen, p: end })?;
                  ended = true;
                }
              }
            }
            self.send(Item::Total(tl.total(&cur)))?;
          }
        }
      }
      if ended {
        continue;
      }

      // next sample
      let mut flags = 0u32;
      let mut ts = 0i64;
      let mut sample: Option<IMFSample> = None;
      unsafe { reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample)) }.map_err(|e| format!("Video: {}", e.message()))?;
      if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
        fmt = Format::read(&reader)?;
      }
      let eos = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
      let t = ts as f64 / 1e7 - self.shift;
      if let Some(s) = &sample {
        if let Ok(d) = unsafe { s.GetSampleDuration() } {
          if d > 0 {
            last_dur = d as f64 / 1e7;
          }
        }
      }
      let half = last_dur * 0.5;
      // end of this pass (or of the file): a frame that starts before the end is shown
      if eos || sample.is_some() && t >= cur.pass.end - 0.001 {
        let prev = cur.pass;
        if !tl.advance(&mut cur) {
          self.send(Item::End { gen: self.gen, p: cur.end() })?;
          ended = true;
          continue;
        }
        let contiguous = !eos && cur.pass.index != prev.index && (cur.pass.start - prev.end).abs() < half;
        if !contiguous {
          want = Want::From(cur.pass.start);
          self.seek(&reader, cur.pass.start);
          continue;
        }
      }
      let Some(sample) = sample else { continue };
      if let Want::From(from) = want {
        // the frame on screen at `from` started before it
        if t + last_dur <= from + 0.001 {
          continue;
        }
        want = Want::Any;
      }
      let p = cur.acc + (t - cur.pass.start).max(0.0);
      let frame = self.copy(&sample, &fmt, p)?;
      self.send(Item::Frame(frame))?;
    }
  }

  fn seek(&self, reader: &IMFSourceReader, t: f64) {
    seek(reader, t + self.shift);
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
      if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
        let mut ptr = std::ptr::null_mut();
        let mut pitch = 0i32;
        b2.Lock2D(&mut ptr, &mut pitch).map_err(|e| e.message())?;
        copy_planes(ptr, pitch as isize, w, h, &mut data);
        let _ = b2.Unlock2D();
      } else {
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        buf.Lock(&mut ptr, None, Some(&mut len)).map_err(|e| e.message())?;
        let pitch = f.stride.unsigned_abs().max(f.w) as usize;
        if len as usize >= pitch * h + pitch * (h / 2) {
          copy_planes(ptr, pitch as isize, w, h, &mut data);
        } else {
          data.resize(size, 128);
        }
        let _ = buf.Unlock();
      }
    }
    Ok(Frame { gen: self.gen, p, w: f.w, h: f.h, vw: f.vw, vh: f.vh, par: f.par, bt709: f.bt709, full_range: f.full_range, data })
  }
}

/// NV12 with rows of `pitch` bytes → tightly packed rows of `w` bytes
unsafe fn copy_planes(ptr: *const u8, pitch: isize, w: usize, h: usize, out: &mut Vec<u8>) {
  for y in 0..h {
    out.extend_from_slice(std::slice::from_raw_parts(ptr.offset(y as isize * pitch), w));
  }
  let uv = ptr.offset(h as isize * pitch);
  for y in 0..h / 2 {
    out.extend_from_slice(std::slice::from_raw_parts(uv.offset(y as isize * pitch), w));
  }
}

fn open(path: &str) -> windows::core::Result<IMFSourceReader> {
  unsafe {
    let mut attrs: Option<IMFAttributes> = None;
    MFCreateAttributes(&mut attrs, 2)?;
    let attrs = attrs.ok_or_else(windows::core::Error::empty)?;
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
