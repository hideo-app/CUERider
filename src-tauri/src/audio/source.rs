//! A media file streamed into a lock-free ring buffer by its own decoder thread.
//!
//! The thread follows the cue's play plan (slices and loops, see `plan`), decodes with
//! symphonia, keeps its channels (up to `MAXC`), resamples it to the output rate (rubato, FFT)
//! and keeps the ring full, so the audio thread only copies samples. Loops are joined
//! sample-accurately inside the stream. A prepared (preloaded) source has its ring
//! already full: starting it costs nothing but the next audio block.

use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Indexing, Resampler};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

use super::matrix::MAXC;
use super::plan::{PlanSpec, SegmentPlan};

/// seconds of audio a source keeps decoded ahead
const RING_SECONDS: f64 = 2.0;
/// frames the audio thread waits for before a non-prepared source starts sounding
pub const START_FRAMES: usize = 2048;

/// where a source starts in its plan
#[derive(Clone)]
pub enum Start {
  /// the first pass, from the cue's start point
  Fresh,
  /// a file position (seek / load to time): counts restart there
  At(f64),
  /// carry on with a plan already under way (devamp): its next pass comes first
  Continue(SegmentPlan),
}

/// one pass of the plan in the output stream of a source
#[derive(Clone)]
pub struct PassMark {
  /// output frames of this source before / after the pass
  pub from: u64,
  pub to: Option<u64>,
  /// the plan segment it plays, and the file second its first frame comes from
  pub index: usize,
  pub begin_time: f64,
  /// plan state right after this pass was taken
  pub plan_after: SegmentPlan,
}

/// what the decoder thread tells the rest of the engine
#[derive(Default)]
pub struct SourceShared {
  /// everything has been decoded into the ring
  pub eof: AtomicBool,
  /// the owner is gone: the thread exits
  pub stop: AtomicBool,
  /// file length in seconds (f64 bits), 0 until known
  duration: AtomicU64,
  /// total play time of the plan in file seconds (f64 bits), negative = infinite / unknown
  total: AtomicU64,
  /// file seconds between the start of the first pass and where this source starts in it
  lead: AtomicU64,
  /// output frames the audio thread has read from this source
  pub read: AtomicU64,
  /// channels of each frame in the ring: set before the first frame is written
  channels: AtomicU32,
  pub marks: Mutex<Vec<PassMark>>,
  pub error: Mutex<Option<String>>,
}

fn load_f64(a: &AtomicU64) -> f64 {
  f64::from_bits(a.load(Ordering::Relaxed))
}
fn store_f64(a: &AtomicU64, v: f64) {
  a.store(v.to_bits(), Ordering::Relaxed);
}

impl SourceShared {
  pub fn duration(&self) -> f64 {
    load_f64(&self.duration)
  }
  /// total play time in file seconds; None = infinite (loops) or not known yet
  pub fn total(&self) -> Option<f64> {
    let t = load_f64(&self.total);
    (t >= 0.0).then_some(t)
  }
  pub fn lead(&self) -> f64 {
    load_f64(&self.lead)
  }
  /// channels per frame (2 until the file is open)
  pub fn channels(&self) -> usize {
    (self.channels.load(Ordering::Acquire) as usize).clamp(1, MAXC)
  }
  fn set_channels(&self, n: usize) {
    self.channels.store(n.clamp(1, MAXC) as u32, Ordering::Release);
  }
  /// the pass being heard
  /// the plan segment being heard and the file second at the frame being read (`rate`: the
  /// output rate the source is decoded to); None before the first pass is planned
  pub fn position(&self, rate: u32) -> Option<(usize, f64)> {
    let m = self.current_mark()?;
    let read = self.read.load(Ordering::Relaxed);
    Some((m.index, m.begin_time + read.saturating_sub(m.from) as f64 / rate.max(1) as f64))
  }

  pub fn current_mark(&self) -> Option<PassMark> {
    let read = self.read.load(Ordering::Relaxed);
    let marks = self.marks.lock().unwrap();
    marks.iter().find(|m| read >= m.from && m.to.is_none_or(|t| read < t)).or(marks.last()).cloned()
  }
}

pub struct Source {
  /// interleaved frames of `shared.channels()` samples at `rate`
  pub rx: rtrb::Consumer<f32>,
  pub shared: Arc<SourceShared>,
  pub rate: u32,
  /// an audio input (Mic cue): read straight from its tap, `rx` unused
  pub live: Option<Box<super::live::LiveSource>>,
}

impl Drop for Source {
  fn drop(&mut self) {
    self.shared.stop.store(true, Ordering::Relaxed);
  }
}

impl Source {
  /// plays `path` following `spec` from `start`, decoded at `rate`; `channels` = the file's
  /// channels if known (sizes the ring: 0 = assume stereo)
  pub fn open(path: &str, spec: &PlanSpec, start: Start, rate: u32, channels: usize) -> Source {
    let cap = ((rate as f64 * RING_SECONDS) as usize).max(START_FRAMES * 2) * channels.clamp(2, MAXC);
    let (tx, rx) = rtrb::RingBuffer::new(cap);
    let shared = Arc::new(SourceShared::default());
    store_f64(&shared.total, -1.0);
    shared.set_channels(2);
    let sh = shared.clone();
    let (p, spec) = (path.to_string(), spec.clone());
    let spawned = thread::Builder::new().name("cuerider-decode".into()).spawn(move || {
      let _alive = super::perf::DecoderAlive::new();
      if let Err(e) = decode(&p, &spec, start, rate, tx, &sh) {
        *sh.error.lock().unwrap() = Some(e);
      }
      sh.eof.store(true, Ordering::Release);
    });
    if let Err(e) = spawned {
      *shared.error.lock().unwrap() = Some(e.to_string());
      shared.eof.store(true, Ordering::Release);
    }
    Source { rx, shared, rate, live: None }
  }

  /// LTC timecode from frame `start` on, mono at `rate`, endless (Timecode cue)
  pub fn ltc(fps: f64, start: u64, rate: u32) -> Source {
    let cap = ((rate as f64 * 0.5) as usize).max(START_FRAMES * 2);
    let (mut tx, rx) = rtrb::RingBuffer::new(cap);
    let shared = Arc::new(SourceShared::default());
    store_f64(&shared.total, -1.0);
    shared.set_channels(1);
    let sh = shared.clone();
    let spawned = thread::Builder::new().name("cuerider-ltc".into()).spawn(move || {
      let mut enc = super::ltc::LtcEncoder::new(super::ltc::LtcRate(fps), start, rate);
      let mut block = vec![0f32; 1024];
      loop {
        enc.fill(&mut block);
        if !push_all(&mut tx, &block, 1, &sh) {
          return;
        }
      }
    });
    if let Err(e) = spawned {
      *shared.error.lock().unwrap() = Some(e.to_string());
      shared.eof.store(true, Ordering::Release);
    }
    Source { rx, shared, rate, live: None }
  }

  /// an audio input's channels `pick` (Mic cue), at the output `rate`, endless
  pub fn live(tap: Arc<super::live::Tap>, pick: &[usize], rate: u32) -> Source {
    let (_, rx) = rtrb::RingBuffer::new(1);
    let shared = Arc::new(SourceShared::default());
    store_f64(&shared.total, -1.0);
    let live = super::live::LiveSource::new(tap, pick, rate);
    shared.set_channels(live.channels());
    Source { rx, shared, rate, live: Some(Box::new(live)) }
  }

  /// frames ready to play
  pub fn frames_ready(&self) -> usize {
    if self.live.is_some() {
      return usize::MAX / 2;
    }
    self.rx.slots() / self.shared.channels()
  }

  /// frames the ring holds when full
  pub fn capacity_frames(&self) -> usize {
    self.rx.buffer().capacity() / self.shared.channels()
  }

  pub fn finished(&self) -> bool {
    self.shared.eof.load(Ordering::Acquire) && self.rx.slots() < self.shared.channels()
  }
}

/// writes all of `data` (frames of `ch` samples) to the ring, waiting while it is full;
/// false = source dropped
fn push_all(tx: &mut rtrb::Producer<f32>, mut data: &[f32], ch: usize, sh: &SourceShared) -> bool {
  while !data.is_empty() {
    if sh.stop.load(Ordering::Relaxed) {
      return false;
    }
    // whole frames only, so the reader never sees half a frame
    let n = tx.slots().min(data.len()) / ch * ch;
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

/// streaming FFT resampler (`ch` channels), with its delay trimmed off and its tail flushed
struct Stream {
  rs: Fft<f32>,
  ch: usize,
  pending: Vec<f32>,
  out: Vec<f32>,
  trim: usize,
  frames_in: u64,
  frames_out: u64,
}

impl Stream {
  fn new(from: u32, to: u32, ch: usize) -> Result<Self, String> {
    let rs = Fft::<f32>::new(from as usize, to as usize, 1024, 2, ch, FixedSync::Input).map_err(|e| e.to_string())?;
    let out = vec![0.0; rs.output_frames_max() * ch];
    let trim = rs.output_delay();
    Ok(Stream { rs, ch, pending: Vec::with_capacity(8192), out, trim, frames_in: 0, frames_out: 0 })
  }

  fn run(&mut self, partial: Option<usize>, emit: &mut dyn FnMut(&[f32]) -> bool) -> Result<bool, String> {
    let frames = partial.unwrap_or_else(|| self.rs.input_frames_next());
    let ch = self.ch;
    let input = InterleavedSlice::new(&self.pending[..frames * ch], ch, frames).map_err(|e| e.to_string())?;
    let out_frames = self.out.len() / ch;
    let mut output = InterleavedSlice::new_mut(&mut self.out[..], ch, out_frames).map_err(|e| e.to_string())?;
    let idx = Indexing { input_offset: 0, output_offset: 0, partial_len: partial, active_channels_mask: None };
    let (nin, nout) = self.rs.process_into_buffer(&input, &mut output, Some(&idx)).map_err(|e| e.to_string())?;
    self.pending.drain(..nin.min(frames) * ch);
    let skip = self.trim.min(nout);
    self.trim -= skip;
    // never emit more than the input length calls for (the flush pads with silence)
    let want = (self.frames_in as f64 * self.rs.resample_ratio()).ceil() as u64;
    let n = ((nout - skip) as u64).min(want.saturating_sub(self.frames_out)) as usize;
    self.frames_out += n as u64;
    Ok(emit(&self.out[skip * ch..(skip + n) * ch]))
  }

  fn push(&mut self, frames: &[f32], emit: &mut dyn FnMut(&[f32]) -> bool) -> Result<bool, String> {
    self.pending.extend_from_slice(frames);
    self.frames_in += (frames.len() / self.ch) as u64;
    while self.pending.len() / self.ch >= self.rs.input_frames_next() {
      if !self.run(None, emit)? {
        return Ok(false);
      }
    }
    Ok(true)
  }

  fn finish(&mut self, emit: &mut dyn FnMut(&[f32]) -> bool) -> Result<(), String> {
    let left = self.pending.len() / self.ch;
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

/// decoded frames of the file, read range by range (with seeks for loops)
struct Reader {
  format: Box<dyn FormatReader>,
  decoder: Box<dyn Decoder>,
  track: u32,
  rate: u32,
  /// seconds per timestamp unit
  ts_secs: f64,
  sb: Option<SampleBuffer<f32>>,
  /// channels kept per frame (the file's, at most MAXC); 0 = not known before the first packet
  ch: usize,
  /// decoded frames not used yet, and the file frame of the first one
  buf: Vec<f32>,
  buf_at: u64,
  used: usize,
  /// the rate the decoder really gives was checked against the first packet (see `fill`)
  rate_checked: bool,
}

impl Reader {
  fn pos(&self) -> u64 {
    self.buf_at + self.used as u64
  }

  fn buf_end(&self) -> u64 {
    self.buf_at + (self.buf.len() / self.ch.max(1)) as u64
  }

  fn avail(&self) -> usize {
    self.buf.len() / self.ch.max(1) - self.used
  }

  /// decodes the next packet after what is buffered; false at the end of the file
  fn fill(&mut self) -> Result<bool, String> {
    loop {
      let packet = match self.format.next_packet() {
        Ok(p) => p,
        Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
        Err(SymError::ResetRequired) => return Ok(false),
        Err(e) => return Err(e.to_string()),
      };
      if packet.track_id() != self.track {
        continue;
      }
      let decoded = match self.decoder.decode(&packet) {
        Ok(d) => d,
        Err(SymError::DecodeError(_)) => continue,
        Err(e) => return Err(e.to_string()),
      };
      let spec = *decoded.spec();
      if !self.rate_checked {
        self.rate_checked = true;
        self.rate = real_rate(self.rate, decoded.frames() as u64, packet.dur as f64 * self.ts_secs);
      }
      let channels = spec.channels.count().max(1);
      let sb = self.sb.get_or_insert_with(|| SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
      if sb.capacity() < decoded.capacity() * channels {
        *sb = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
      }
      sb.copy_interleaved_ref(decoded);
      if self.ch == 0 {
        self.ch = channels.min(MAXC);
      }
      let ch = self.ch;
      // drop what has been used, keep the rest in front of the new frames
      self.buf.drain(..self.used * ch);
      self.buf_at += self.used as u64;
      self.used = 0;
      // the file's channels (a packet with fewer is padded with silence)
      for f in sb.samples().chunks_exact(channels) {
        for c in 0..ch {
          self.buf.push(f.get(c).copied().unwrap_or(0.0));
        }
      }
      return Ok(true);
    }
  }

  /// positions the reader on file frame `frame`
  fn seek(&mut self, frame: u64) -> Result<(), String> {
    if frame >= self.buf_at && frame < self.buf_end() {
      self.used = (frame - self.buf_at) as usize;
      return Ok(());
    }
    self.buf.clear();
    self.used = 0;
    let to = SeekTo::Time { time: Time::from(frame as f64 / self.rate as f64), track_id: Some(self.track) };
    match self.format.seek(SeekMode::Accurate, to) {
      Ok(seeked) => {
        self.decoder.reset();
        self.buf_at = (seeked.actual_ts as f64 * self.ts_secs * self.rate as f64).round() as u64;
      }
      // a stream that cannot seek is only usable from its start
      Err(e) if frame > 0 => return Err(format!("seek: {e}")),
      Err(_) => self.buf_at = 0,
    }
    // seeks land on packet boundaries: decode up to the frame
    while self.buf_end() <= frame {
      if !self.fill()? {
        break;
      }
    }
    self.used = (frame.saturating_sub(self.buf_at) as usize).min(self.buf.len() / self.ch.max(1));
    Ok(())
  }

  /// hands the frames up to file frame `until` to `out`; Ok(false) = stop (file ended or source dropped)
  fn read_until(&mut self, until: u64, out: &mut dyn FnMut(&[f32]) -> bool) -> Result<bool, String> {
    while self.pos() < until {
      if self.avail() == 0 && !self.fill()? {
        return Ok(false);
      }
      let n = self.avail().min((until - self.pos()) as usize);
      let ch = self.ch;
      let from = self.used * ch;
      self.used += n;
      if !out(&self.buf[from..from + n * ch]) {
        return Ok(false);
      }
    }
    Ok(true)
  }
}

/// the rate a decoder's frames really are at. HE-AAC (Instagram, TikTok…) carries its sound
/// in two halves: an AAC core at half the rate plus SBR for the highs. symphonia decodes the
/// core only and labels it with the file's rate: 1024 frames for a packet that lasts 2048,
/// heard twice as fast and an octave up. Then the rate is the core's (the highs are missing,
/// the speed and pitch are right). `secs`: the packet's length from the container
fn real_rate(labelled: u32, frames: u64, secs: f64) -> u32 {
  if frames == 0 || !(secs > 0.0) {
    return labelled;
  }
  let expected = secs * labelled as f64;
  if ((frames * 2) as f64 - expected).abs() <= 1.0 {
    labelled / 2
  } else {
    labelled
  }
}

fn decode(path: &str, spec: &PlanSpec, start: Start, rate: u32, mut tx: rtrb::Producer<f32>, sh: &SourceShared) -> Result<(), String> {
  let file = File::open(path).map_err(|e| e.to_string())?;
  let mss = MediaSourceStream::new(Box::new(file), Default::default());
  let mut hint = Hint::new();
  if let Some(ext) = Path::new(path).extension().and_then(|e| e.to_str()) {
    hint.with_extension(ext);
  }
  let probed = symphonia::default::get_probe()
    .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
    .map_err(|e| format!("unsupported format: {e}"))?;
  let format = probed.format;
  let track = crate::media::audio_track(format.as_ref()).ok_or_else(|| "no audio track".to_string())?;
  let src_rate = track.codec_params.sample_rate.unwrap_or(44100);
  let ts_secs = track.codec_params.time_base.map_or(1.0 / src_rate as f64, |tb| tb.numer as f64 / tb.denom as f64);
  let file_duration = track.codec_params.n_frames.map_or(0.0, |n| n as f64 * ts_secs);
  store_f64(&sh.duration, file_duration);
  let decoder = symphonia::default::get_codecs()
    .make(&track.codec_params, &DecoderOptions::default())
    .map_err(|e| format!("unsupported codec: {e}"))?;
  let ch = track.codec_params.channels.map_or(0, |c| c.count().min(MAXC));
  let mut reader = Reader { format, decoder, track: track.id, rate: src_rate, ts_secs, sb: None, ch, buf: Vec::with_capacity(16384), buf_at: 0, used: 0, rate_checked: false };
  // the channels are only known once a packet is decoded, and so is the rate the decoder
  // really gives (HE-AAC: half the file's, see `real_rate`)
  reader.fill()?;
  reader.ch = reader.ch.max(1);
  let src_rate = reader.rate;
  let ch = reader.ch;
  sh.set_channels(ch);

  // the plan; a file of unknown length plays to the end of its stream
  let plan_end = if file_duration > 0.0 { file_duration } else { f64::MAX / 4.0 };
  let (mut plan, first, mut from) = match start {
    Start::Fresh => {
      let mut plan = spec.build(plan_end);
      let first = plan.next();
      (plan, first, None)
    }
    Start::At(t) => {
      let mut plan = spec.build(plan_end);
      let first = plan.restart_at(t);
      (plan, first, Some(t))
    }
    Start::Continue(mut plan) => {
      let first = plan.next();
      (plan, first, None)
    }
  };
  if let (Some(p), Some(f)) = (first, from) {
    store_f64(&sh.lead, (f - p.start).max(0.0));
  }

  let ratio = rate as f64 / src_rate as f64;
  let mut resampler = if src_rate != rate { Some(Stream::new(src_rate, rate, ch)?) } else { None };
  let mut emit = |s: &[f32]| push_all(&mut tx, s, ch, sh);
  let mut frames_in: u64 = 0;
  let to_frame = |t: f64| (t * src_rate as f64).round().max(0.0) as u64;

  let mut pass = first;
  while let Some(p) = pass {
    if sh.stop.load(Ordering::Relaxed) {
      return Ok(());
    }
    store_f64(&sh.total, plan.total_time().unwrap_or(-1.0));
    let begin = to_frame(from.take().unwrap_or(p.start));
    let end = if p.end >= plan_end { u64::MAX } else { to_frame(p.end) };
    {
      // forget passes already heard (an endless loop would grow the list forever)
      let read = sh.read.load(Ordering::Relaxed);
      let mut marks = sh.marks.lock().unwrap();
      marks.retain(|m| m.to.is_none_or(|t| t > read));
      // its end is known before it is decoded (a devamp may need it while it plays)
      let from_out = (frames_in as f64 * ratio).round() as u64;
      let to = (end != u64::MAX).then(|| ((frames_in + end.saturating_sub(begin)) as f64 * ratio).round() as u64);
      marks.push(PassMark { from: from_out, to, index: p.index, begin_time: begin as f64 / src_rate as f64, plan_after: plan.clone() });
    }
    if end > begin {
      if reader.pos() != begin {
        reader.seek(begin)?;
      }
      let mut alive = true;
      let mut out = |s: &[f32]| -> bool {
        frames_in += (s.len() / ch) as u64;

        alive = match &mut resampler {
          Some(r) => r.push(s, &mut emit).unwrap_or(false),
          None => emit(s),
        };
        alive
      };
      let complete = reader.read_until(end, &mut out)?;
      if !alive || sh.stop.load(Ordering::Relaxed) {
        return Ok(());
      }
      if !complete && file_duration <= 0.0 {
        // the real end of a file of unknown length
        store_f64(&sh.duration, reader.pos() as f64 / src_rate as f64);
      }
    }
    if let Some(m) = sh.marks.lock().unwrap().last_mut() {
      m.to = Some((frames_in as f64 * ratio).round() as u64);
    }
    pass = plan.next();
  }
  store_f64(&sh.total, plan.total_time().unwrap_or(-1.0));
  if let Some(r) = &mut resampler {
    r.finish(&mut emit)?;
  }
  Ok(())
}

#[cfg(test)]
pub mod tests {
  use super::super::plan::Slice;
  use super::*;

  /// 16-bit PCM WAV of `n` frames, `ch` channels; `sample(frame, channel)`
  fn wav_frames(rate: u32, ch: u16, n: usize, sample: impl Fn(usize, usize) -> i16) -> Vec<u8> {
    let mut bytes = Vec::new();
    let block = 2 * ch as u32;
    let data_len = n as u32 * block;
    bytes.extend(b"RIFF");
    bytes.extend((36 + data_len).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(ch.to_le_bytes());
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * block).to_le_bytes());
    bytes.extend((block as u16).to_le_bytes());
    bytes.extend(16u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend(data_len.to_le_bytes());
    for i in 0..n {
      for c in 0..ch as usize {
        bytes.extend(sample(i, c).to_le_bytes());
      }
    }
    bytes
  }

  /// stereo WAV, the same sample on both channels
  fn wav_bytes(rate: u32, samples: impl Iterator<Item = i16>, n: usize) -> Vec<u8> {
    let v: Vec<i16> = samples.take(n).collect();
    wav_frames(rate, 2, n, |i, _| v[i])
  }

  /// a WAV with one channel per level, each holding that constant level (easy to trace through a matrix)
  pub fn write_dc(rate: u32, secs: f64, levels: &[f32]) -> String {
    let n = (rate as f64 * secs) as usize;
    let lv: Vec<i16> = levels.iter().map(|l| (l * 32768.0).round() as i16).collect();
    save(&format!("dc-{}ch", levels.len()), wav_frames(rate, levels.len() as u16, n, |_, c| lv[c]))
  }

  fn save(name: &str, bytes: Vec<u8>) -> String {
    // one file per call: tests run in parallel
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let p = std::env::temp_dir().join(format!("cuerider-{name}-{}-{n}.wav", std::process::id()));
    std::fs::write(&p, bytes).unwrap();
    p.to_string_lossy().to_string()
  }

  /// 16-bit stereo WAV of a 1 kHz sine
  pub fn write_wav(rate: u32, secs: f64) -> String {
    let n = (rate as f64 * secs) as usize;
    let sine = (0..).map(move |i| ((2.0 * std::f64::consts::PI * 1000.0 * i as f64 / rate as f64).sin() * 0.5 * 32767.0) as i16);
    save(&format!("sine-{rate}-{n}"), wav_bytes(rate, sine, n))
  }

  /// every sample holds its own frame number (mod 30000): seams are easy to check
  pub fn write_ramp(rate: u32, n: usize) -> String {
    save(&format!("ramp-{rate}-{n}"), wav_bytes(rate, (0..).map(|i: usize| (i % 30000) as i16), n))
  }

  pub fn frame_no(v: f32) -> i64 {
    (v * 32768.0).round() as i64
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
  fn keeps_every_channel_also_when_resampling() {
    let p = write_dc(44100, 1.0, &[0.1, 0.2, 0.3, 0.4, 0.5, 0.6]);
    let src = Source::open(&p, &PlanSpec::plain(0.0, 0.0), Start::Fresh, 48000, 0);
    let sh = src.shared.clone();
    let s = drain(src);
    assert_eq!(sh.channels(), 6);
    assert!(((s.len() / 6) as i64 - 48000).abs() <= 1, "{}", s.len() / 6);
    // the middle of the stream: every channel keeps its level
    let f = &s[24000 * 6..24001 * 6];
    for (c, v) in f.iter().enumerate() {
      assert!((v - 0.1 * (c + 1) as f32).abs() < 0.01, "{f:?}");
    }
  }

  #[test]
  fn plays_a_range_at_the_file_rate() {
    let p = write_wav(48000, 3.0);
    let s = drain(Source::open(&p, &PlanSpec::plain(1.0, 2.5), Start::Fresh, 48000, 0));
    assert_eq!(s.len() / 2, 72000);
  }

  #[test]
  fn resamples_to_the_output_rate() {
    let p = write_wav(44100, 2.0);
    let src = Source::open(&p, &PlanSpec::plain(0.0, 0.0), Start::Fresh, 48000, 0);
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
    let src = Source::open("does-not-exist.wav", &PlanSpec::plain(0.0, 0.0), Start::Fresh, 48000, 0);
    let sh = src.shared.clone();
    drain(src);
    assert!(sh.error.lock().unwrap().is_some());
  }

  #[test]
  fn loops_are_sample_accurate() {
    // 1 s file, slice at 0.25 s played 3 times, then the rest once
    let p = write_ramp(48000, 48000);
    let spec = PlanSpec { start_at: 0.0, end_at: 0.5, slices: vec![Slice { time: 0.25, play_count: 1 }], first_slice_play_count: 3, play_count: 1 };
    let src = Source::open(&p, &spec, Start::Fresh, 48000, 0);
    let sh = src.shared.clone();
    let s: Vec<i64> = drain(src).iter().step_by(2).map(|v| frame_no(*v)).collect();
    assert_eq!(s.len(), 12000 * 3 + 12000);
    let expect: Vec<i64> = (0..3).flat_map(|_| 0..12000).chain(12000..24000).collect();
    assert_eq!(s, expect);
    assert_eq!(sh.total(), Some(1.0));
  }

  #[test]
  fn starts_at_a_position_and_carries_a_plan_on() {
    let p = write_ramp(48000, 48000);
    let spec = PlanSpec { play_count: 2, ..PlanSpec::plain(0.0, 0.25) };
    // seek to 0.2 s: the rest of this pass, then the second pass
    let s: Vec<i64> = drain(Source::open(&p, &spec, Start::At(0.2), 48000, 0)).iter().step_by(2).map(|v| frame_no(*v)).collect();
    assert_eq!(s.len(), 2400 + 12000);
    assert_eq!((s[0], s[2400]), (9600, 0));
    // devamp after the first pass: nothing else to play
    let mut plan = spec.build(1.0);
    plan.next();
    plan.devamp(false);
    assert!(drain(Source::open(&p, &spec, Start::Continue(plan), 48000, 0)).is_empty());
  }

  /// the sound of a video file (the picture is the first track); skipped without ffmpeg
  #[test]
  fn plays_the_audio_track_of_a_video() {
    let out = std::env::temp_dir().join(format!("cuerider-video-{}.mp4", std::process::id()));
    let made = std::process::Command::new("ffmpeg")
      .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=black:s=64x36:d=1", "-f", "lavfi", "-i", "sine=f=1000:d=1:sample_rate=48000"])
      .args(["-map", "0:v", "-map", "1:a", "-c:v", "mpeg4", "-c:a", "aac", "-shortest"])
      .arg(&out)
      .status()
      .is_ok_and(|s| s.success());
    if !made {
      eprintln!("ffmpeg not available: skipped");
      return;
    }
    let src = Source::open(&out.to_string_lossy(), &PlanSpec::plain(0.0, 0.0), Start::Fresh, 48000, 0);
    let sh = src.shared.clone();
    let s = drain(src);
    assert!(sh.error.lock().unwrap().is_none(), "{:?}", sh.error.lock().unwrap());
    let secs = s.len() as f64 / sh.channels() as f64 / 48000.0;
    assert!((secs - 1.0).abs() < 0.1, "{secs}");
    assert!(s.iter().fold(0f32, |a, v| a.max(v.abs())) > 0.1, "silent");
    let _ = std::fs::remove_file(&out);
  }

  #[test]
  fn he_aac_plays_at_its_core_rate() {
    // 1024 frames for a packet of 2048 at 48 kHz: the core at 24 kHz
    assert_eq!(real_rate(48000, 1024, 2048.0 / 48000.0), 24000);
    assert_eq!(real_rate(44100, 1024, 2048.0 / 44100.0), 22050);
    // plain AAC, mp3, an unknown packet length: as labelled
    assert_eq!(real_rate(48000, 1024, 1024.0 / 48000.0), 48000);
    assert_eq!(real_rate(44100, 1152, 1152.0 / 44100.0), 44100);
    assert_eq!(real_rate(48000, 1024, 0.0), 48000);
  }

  /// a real HE-AAC file (an Instagram reel): `CUERIDER_HEAAC=path cargo test -- --ignored he_aac_file`
  #[test]
  #[ignore]
  fn he_aac_file_lasts_as_long_as_it_says() {
    let Ok(path) = std::env::var("CUERIDER_HEAAC") else { return };
    let src = Source::open(&path, &PlanSpec::plain(0.0, 0.0), Start::Fresh, 48000, 0);
    let sh = src.shared.clone();
    let s = drain(src);
    assert!(sh.error.lock().unwrap().is_none(), "{:?}", sh.error.lock().unwrap());
    let heard = s.len() as f64 / sh.channels() as f64 / 48000.0;
    let said = load_f64(&sh.duration);
    assert!((heard - said).abs() < 0.5, "heard {heard} s, file says {said} s");
  }
}
