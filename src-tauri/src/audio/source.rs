//! A media file streamed into a lock-free ring buffer by its own decoder thread.
//!
//! The thread decodes with symphonia, turns the audio into stereo, resamples it to the
//! output rate (rubato, FFT) and keeps the ring full, so the audio thread only copies
//! samples. A prepared (preloaded) source has its ring already full: starting it costs
//! nothing but the next audio block.

use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Indexing, Resampler};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

/// seconds of audio a source keeps decoded ahead
const RING_SECONDS: f64 = 2.0;
/// frames the audio thread waits for before a non-prepared source starts sounding
pub const START_FRAMES: usize = 2048;

/// what the decoder thread tells the rest of the engine
#[derive(Default)]
pub struct SourceShared {
  /// everything has been decoded into the ring
  pub eof: AtomicBool,
  /// the owner is gone: the thread exits
  pub stop: AtomicBool,
  /// file length in seconds (f64 bits), 0 until known
  duration: AtomicU64,
  pub error: Mutex<Option<String>>,
}

impl SourceShared {
  pub fn duration(&self) -> f64 {
    f64::from_bits(self.duration.load(Ordering::Relaxed))
  }
}

pub struct Source {
  /// interleaved stereo at `rate`
  pub rx: rtrb::Consumer<f32>,
  pub shared: Arc<SourceShared>,
  pub rate: u32,
  /// file position (seconds) of the first frame in the ring
  pub start: f64,
}

impl Drop for Source {
  fn drop(&mut self) {
    self.shared.stop.store(true, Ordering::Relaxed);
  }
}

impl Source {
  /// opens `path` from `start` to `end` seconds (0 = file end), decoded at `rate`
  pub fn open(path: &str, start: f64, end: f64, rate: u32) -> Source {
    let cap = ((rate as f64 * RING_SECONDS) as usize).max(START_FRAMES * 2) * 2;
    let (tx, rx) = rtrb::RingBuffer::new(cap);
    let shared = Arc::new(SourceShared::default());
    let sh = shared.clone();
    let p = path.to_string();
    let spawned = thread::Builder::new().name("cuerider-decode".into()).spawn(move || {
      if let Err(e) = decode(&p, start.max(0.0), end, rate, tx, &sh) {
        *sh.error.lock().unwrap() = Some(e);
      }
      sh.eof.store(true, Ordering::Release);
    });
    if let Err(e) = spawned {
      *shared.error.lock().unwrap() = Some(e.to_string());
      shared.eof.store(true, Ordering::Release);
    }
    Source { rx, shared, rate, start: start.max(0.0) }
  }

  /// stereo frames ready to play
  pub fn frames_ready(&self) -> usize {
    self.rx.slots() / 2
  }

  pub fn finished(&self) -> bool {
    self.shared.eof.load(Ordering::Acquire) && self.rx.slots() < 2
  }
}

/// writes all of `data` to the ring, waiting while it is full; false = source dropped
fn push_all(tx: &mut rtrb::Producer<f32>, mut data: &[f32], sh: &SourceShared) -> bool {
  while !data.is_empty() {
    if sh.stop.load(Ordering::Relaxed) {
      return false;
    }
    // whole frames only, so the reader never sees half a frame
    let n = (tx.slots().min(data.len())) & !1;
    if n == 0 {
      thread::sleep(Duration::from_millis(8));
      continue;
    }
    let (_, rest) = tx.push_partial_slice(&data[..n]);
    debug_assert!(rest.is_empty());
    data = &data[n..];
  }
  true
}

/// streaming FFT resampler (stereo), with its delay trimmed off and its tail flushed
struct Stream {
  rs: Fft<f32>,
  pending: Vec<f32>,
  out: Vec<f32>,
  trim: usize,
  frames_in: u64,
  frames_out: u64,
}

impl Stream {
  fn new(from: u32, to: u32) -> Result<Self, String> {
    let rs = Fft::<f32>::new(from as usize, to as usize, 1024, 2, 2, FixedSync::Input).map_err(|e| e.to_string())?;
    let out = vec![0.0; rs.output_frames_max() * 2];
    let trim = rs.output_delay();
    Ok(Stream { rs, pending: Vec::with_capacity(8192), out, trim, frames_in: 0, frames_out: 0 })
  }

  fn run(&mut self, partial: Option<usize>, emit: &mut dyn FnMut(&[f32]) -> bool) -> Result<bool, String> {
    let frames = partial.unwrap_or_else(|| self.rs.input_frames_next());
    let input = InterleavedSlice::new(&self.pending[..frames * 2], 2, frames).map_err(|e| e.to_string())?;
    let out_frames = self.out.len() / 2;
    let mut output = InterleavedSlice::new_mut(&mut self.out[..], 2, out_frames).map_err(|e| e.to_string())?;
    let idx = Indexing { input_offset: 0, output_offset: 0, partial_len: partial, active_channels_mask: None };
    let (nin, nout) = self.rs.process_into_buffer(&input, &mut output, Some(&idx)).map_err(|e| e.to_string())?;
    self.pending.drain(..nin.min(frames) * 2);
    let skip = self.trim.min(nout);
    self.trim -= skip;
    // never emit more than the input length calls for (the flush pads with silence)
    let want = (self.frames_in as f64 * self.rs.resample_ratio()).ceil() as u64;
    let n = ((nout - skip) as u64).min(want.saturating_sub(self.frames_out)) as usize;
    self.frames_out += n as u64;
    Ok(emit(&self.out[skip * 2..(skip + n) * 2]))
  }

  fn push(&mut self, stereo: &[f32], emit: &mut dyn FnMut(&[f32]) -> bool) -> Result<bool, String> {
    self.pending.extend_from_slice(stereo);
    self.frames_in += (stereo.len() / 2) as u64;
    while self.pending.len() / 2 >= self.rs.input_frames_next() {
      if !self.run(None, emit)? {
        return Ok(false);
      }
    }
    Ok(true)
  }

  fn finish(&mut self, emit: &mut dyn FnMut(&[f32]) -> bool) -> Result<(), String> {
    let left = self.pending.len() / 2;
    if left > 0 && !self.run(Some(left), emit)? {
      return Ok(());
    }
    let want = (self.frames_in as f64 * self.rs.resample_ratio()).ceil() as u64;
    let mut guard = 0;
    while self.frames_out < want && guard < 64 {
      if !self.run(Some(0), emit)? {
        return Ok(());
      }
      guard += 1;
    }
    Ok(())
  }
}

fn decode(path: &str, start: f64, end: f64, rate: u32, mut tx: rtrb::Producer<f32>, sh: &SourceShared) -> Result<(), String> {
  let file = File::open(path).map_err(|e| e.to_string())?;
  let mss = MediaSourceStream::new(Box::new(file), Default::default());
  let mut hint = Hint::new();
  if let Some(ext) = Path::new(path).extension().and_then(|e| e.to_str()) {
    hint.with_extension(ext);
  }
  let probed = symphonia::default::get_probe()
    .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
    .map_err(|e| format!("unsupported format: {e}"))?;
  let mut format = probed.format;
  let track = format.default_track().ok_or_else(|| "no audio track".to_string())?.clone();
  let src_rate = track.codec_params.sample_rate.unwrap_or(44100);
  if let Some(n) = track.codec_params.n_frames {
    sh.duration.store((n as f64 / src_rate as f64).to_bits(), Ordering::Relaxed);
  }
  let mut decoder = symphonia::default::get_codecs()
    .make(&track.codec_params, &DecoderOptions::default())
    .map_err(|e| format!("unsupported codec: {e}"))?;

  // seeks land on packet boundaries: decode from there and drop frames before `start`
  let mut frame_pos: u64 = 0;
  if start > 0.0 {
    let to = SeekTo::Time { time: Time::from(start), track_id: Some(track.id) };
    if let Ok(seeked) = format.seek(SeekMode::Accurate, to) {
      frame_pos = seeked.actual_ts;
      decoder.reset();
    }
  }
  let first = (start * src_rate as f64).round() as u64;
  let last = if end > 0.0 { (end * src_rate as f64).round() as u64 } else { u64::MAX };

  let mut resampler = if src_rate != rate { Some(Stream::new(src_rate, rate)?) } else { None };
  let mut emit = |s: &[f32]| push_all(&mut tx, s, sh);
  let mut buf: Option<SampleBuffer<f32>> = None;
  let mut stereo: Vec<f32> = Vec::with_capacity(8192);

  while frame_pos < last {
    if sh.stop.load(Ordering::Relaxed) {
      return Ok(());
    }
    let packet = match format.next_packet() {
      Ok(p) => p,
      Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
      Err(SymError::ResetRequired) => break,
      Err(e) => return Err(e.to_string()),
    };
    if packet.track_id() != track.id {
      continue;
    }
    let decoded = match decoder.decode(&packet) {
      Ok(d) => d,
      Err(SymError::DecodeError(_)) => continue,
      Err(e) => return Err(e.to_string()),
    };
    let spec = *decoded.spec();
    let channels = spec.channels.count().max(1);
    let frames = decoded.frames() as u64;
    let sb = buf.get_or_insert_with(|| SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
    if sb.capacity() < decoded.capacity() * channels {
      *sb = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
    }
    sb.copy_interleaved_ref(decoded);
    let from = first.saturating_sub(frame_pos).min(frames) as usize;
    let to = last.saturating_sub(frame_pos).min(frames) as usize;
    frame_pos += frames;
    if to <= from {
      continue;
    }
    // to stereo: mono is doubled, more channels keep the front pair
    stereo.clear();
    for f in sb.samples()[from * channels..to * channels].chunks_exact(channels) {
      let (l, r) = if channels == 1 { (f[0], f[0]) } else { (f[0], f[1]) };
      stereo.push(l);
      stereo.push(r);
    }
    let alive = match &mut resampler {
      Some(r) => r.push(&stereo, &mut emit)?,
      None => emit(&stereo),
    };
    if !alive {
      return Ok(());
    }
  }
  if let Some(r) = &mut resampler {
    r.finish(&mut emit)?;
  }
  if sh.duration() == 0.0 {
    sh.duration.store((frame_pos as f64 / src_rate as f64).to_bits(), Ordering::Relaxed);
  }
  Ok(())
}

#[cfg(test)]
pub mod tests {
  use super::*;

  /// 16-bit stereo WAV of a 1 kHz sine
  pub fn write_wav(rate: u32, secs: f64) -> String {
    let n = (rate as f64 * secs) as usize;
    let mut bytes = Vec::new();
    let data_len = (n * 4) as u32;
    bytes.extend(b"RIFF");
    bytes.extend((36 + data_len).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(2u16.to_le_bytes());
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * 4).to_le_bytes());
    bytes.extend(4u16.to_le_bytes());
    bytes.extend(16u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend(data_len.to_le_bytes());
    for i in 0..n {
      let v = ((2.0 * std::f64::consts::PI * 1000.0 * i as f64 / rate as f64).sin() * 0.5 * 32767.0) as i16;
      bytes.extend(v.to_le_bytes());
      bytes.extend(v.to_le_bytes());
    }
    let p = std::env::temp_dir().join(format!("cuerider-src-{}-{rate}-{n}.wav", std::process::id()));
    std::fs::write(&p, bytes).unwrap();
    p.to_string_lossy().to_string()
  }

  /// reads the whole source (the test is the consumer)
  fn drain(mut s: Source) -> Vec<f32> {
    let mut out = Vec::new();
    loop {
      while let Ok(v) = s.rx.pop() {
        out.push(v);
      }
      if s.finished() {
        break;
      }
      thread::sleep(Duration::from_millis(2));
    }
    out
  }

  #[test]
  fn plays_a_range_at_the_file_rate() {
    let p = write_wav(48000, 3.0);
    let s = drain(Source::open(&p, 1.0, 2.5, 48000));
    assert_eq!(s.len() / 2, 72000);
  }

  #[test]
  fn resamples_to_the_output_rate() {
    let p = write_wav(44100, 2.0);
    let src = Source::open(&p, 0.0, 0.0, 48000);
    let sh = src.shared.clone();
    let s = drain(src);
    assert!((sh.duration() - 2.0).abs() < 1e-6);
    let frames = s.len() / 2;
    assert!((frames as i64 - 96000).abs() <= 1, "{frames}");
    // the sine keeps its level (no gain change, no silence at the start)
    let peak = s[2000..4000].iter().fold(0f32, |a, v| a.max(v.abs()));
    assert!((peak - 0.5).abs() < 0.02, "{peak}");
  }

  #[test]
  fn reports_a_missing_file() {
    let src = Source::open("does-not-exist.wav", 0.0, 0.0, 48000);
    let sh = src.shared.clone();
    drain(src);
    assert!(sh.error.lock().unwrap().is_some());
  }
}
