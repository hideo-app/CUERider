//! Media helpers for the frontend: waveform peaks (streaming decode with symphonia,
//! low memory even for hour-long files, kept in a disk cache) and missing-file checks.
//!
//! Waveform cache: `<app cache>/waveforms/<hash>.peaks`, one file per media file, holding
//! the fine peaks (200 per second) any bucket count is made from. The key is the file's
//! path, size and modification time: renaming, editing or replacing the file makes a new
//! entry. A hit refreshes the entry's date; entries unused for 60 days go, and the oldest
//! go first when the folder grows past 512 MB.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tauri::Manager;

use symphonia::core::audio::{AudioBufferRef, SampleBuffer};
use symphonia::core::codecs::{Decoder, DecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, FormatReader, Packet, Track};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// peaks resolution before resampling to the requested bucket count
const CHUNKS_PER_SECOND: f64 = 200.0;

#[derive(serde::Serialize)]
pub struct Peaks {
  /// max |sample| per bucket, 0..1
  pub peaks: Vec<f32>,
  pub duration: f64,
}

/// the sound of a media file: its first audio track (in a video the default track can be
/// the picture), else the default one
pub fn audio_track(format: &dyn symphonia::core::formats::FormatReader) -> Option<symphonia::core::formats::Track> {
  use symphonia::core::codecs::CODEC_TYPE_NULL;
  format
    .tracks()
    .iter()
    .find(|t| t.codec_params.codec != CODEC_TYPE_NULL && t.codec_params.sample_rate.is_some())
    .or_else(|| format.default_track())
    .cloned()
}

/// a media file opened for its sound: the format reader and the audio track
pub fn open_format(path: &str) -> Result<(Box<dyn FormatReader>, Track), String> {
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
  let track = audio_track(format.as_ref()).ok_or_else(|| "no audio track".to_string())?;
  Ok((format, track))
}

/// a decoder for `track`
pub fn make_decoder(track: &Track) -> Result<Box<dyn Decoder>, String> {
  symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()).map_err(|e| format!("unsupported codec: {e}"))
}

/// a media file opened for its sound: format reader, audio track, a decoder for it
pub type AudioFile = (Box<dyn FormatReader>, Track, Box<dyn Decoder>);

pub fn open_audio(path: &str) -> Result<AudioFile, String> {
  let (format, track) = open_format(path)?;
  let decoder = make_decoder(&track)?;
  Ok((format, track, decoder))
}

/// the next packet of track `track`, decoded (one that fails to decode is skipped);
/// None at the end of the stream
pub fn next_decoded<'a>(format: &mut dyn FormatReader, decoder: &'a mut dyn Decoder, track: u32) -> Result<Option<(Packet, AudioBufferRef<'a>)>, SymError> {
  loop {
    let packet = match format.next_packet() {
      Ok(p) => p,
      Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
      Err(SymError::ResetRequired) => return Ok(None),
      Err(e) => return Err(e),
    };
    if packet.track_id() != track {
      continue;
    }
    let ok = match decoder.decode(&packet) {
      Ok(_) => true,
      Err(SymError::DecodeError(_)) => false,
      Err(e) => return Err(e),
    };
    // read back here: the buffer decode returns, kept across the loop, would keep the
    // decoder borrowed
    if ok {
      return Ok(Some((packet, decoder.last_decoded())));
    }
  }
}

/// decoded packets as interleaved f32 samples, in one buffer kept from packet to packet
#[derive(Default)]
pub struct Interleaved(Option<SampleBuffer<f32>>);

impl Interleaved {
  /// `decoded`'s samples and its channels (the buffer grows for a larger packet)
  pub fn copy(&mut self, decoded: AudioBufferRef) -> (&[f32], usize) {
    let spec = *decoded.spec();
    let channels = spec.channels.count().max(1);
    let sb = self.0.get_or_insert_with(|| SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
    if sb.capacity() < decoded.capacity() * channels {
      *sb = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
    }
    sb.copy_interleaved_ref(decoded);
    (sb.samples(), channels)
  }
}

/// fine peaks (CHUNKS_PER_SECOND per second, max |sample| of each) and the duration
fn decode_chunks(path: &str) -> Result<(Vec<f32>, f64), String> {
  let (mut format, track, mut decoder) = open_audio(path)?;
  let rate = track.codec_params.sample_rate.unwrap_or(44100) as f64;

  let chunk_frames = ((rate / CHUNKS_PER_SECOND).max(1.0)) as usize;
  let mut chunks: Vec<f32> = Vec::new();
  let mut current = 0f32;
  let mut in_chunk = 0usize;
  let mut frames_total = 0usize;
  let mut buf = Interleaved::default();

  // a read or decode error ends the waveform there
  while let Ok(Some((_, decoded))) = next_decoded(format.as_mut(), decoder.as_mut(), track.id) {
    let (samples, channels) = buf.copy(decoded);
    for frame in samples.chunks(channels) {
      let mut m = 0f32;
      for s in frame {
        let a = s.abs();
        if a > m {
          m = a;
        }
      }
      if m > current {
        current = m;
      }
      in_chunk += 1;
      frames_total += 1;
      if in_chunk >= chunk_frames {
        chunks.push(current.min(1.0));
        current = 0.0;
        in_chunk = 0;
      }
    }
  }
  if in_chunk > 0 {
    chunks.push(current.min(1.0));
  }
  Ok((chunks, frames_total as f64 / rate))
}

/// the requested number of buckets from the fine peaks (max of each range)
fn to_buckets(chunks: &[f32], duration: f64, buckets: usize) -> Peaks {
  let buckets = buckets.clamp(16, 20000);
  let mut peaks = vec![0f32; buckets];
  if !chunks.is_empty() {
    for (i, p) in peaks.iter_mut().enumerate() {
      let a = i * chunks.len() / buckets;
      let b = (((i + 1) * chunks.len()) / buckets).max(a + 1).min(chunks.len());
      *p = chunks[a..b].iter().cloned().fold(0.0, f32::max);
    }
  }
  Peaks { peaks, duration }
}

// ------------------------------------------------------------------ waveform cache

const CACHE_MAGIC: &[u8; 8] = b"CRPEAKS1";
const CACHE_MAX_AGE: Duration = Duration::from_secs(60 * 24 * 3600);
const CACHE_MAX_BYTES: u64 = 512 * 1024 * 1024;
/// eviction runs at most this often (seconds since the epoch of the last run)
const EVICT_EVERY: u64 = 3600;
static LAST_EVICT: AtomicU64 = AtomicU64::new(0);

/// what identifies a version of a media file: path, size and modification time
fn signature(path: &str) -> Option<String> {
  let meta = fs::metadata(path).ok()?;
  let mtime = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos();
  Some(format!("{path}|{}|{mtime}", meta.len()))
}

/// FNV-1a: stable across builds (the file name of an entry)
fn fnv1a(s: &str) -> u64 {
  let mut h: u64 = 0xcbf29ce484222325;
  for b in s.as_bytes() {
    h ^= *b as u64;
    h = h.wrapping_mul(0x100000001b3);
  }
  h
}

fn entry_path(dir: &Path, sig: &str) -> PathBuf {
  dir.join(format!("{:016x}.peaks", fnv1a(sig)))
}

/// layout: magic · u32 signature length · signature · f64 duration · u32 count · count × u8 peaks
fn read_entry(file: &Path, sig: &str) -> Option<(Vec<f32>, f64)> {
  let mut bytes = Vec::new();
  File::open(file).ok()?.read_to_end(&mut bytes).ok()?;
  let mut at = 0usize;
  let mut take = |n: usize| -> Option<&[u8]> {
    let s = bytes.get(at..at + n)?;
    at += n;
    Some(s)
  };
  if take(8)? != CACHE_MAGIC {
    return None;
  }
  let sig_len = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
  // the stored signature must match: a hash collision is not a hit
  if take(sig_len)? != sig.as_bytes() {
    return None;
  }
  let duration = f64::from_le_bytes(take(8)?.try_into().ok()?);
  let count = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
  let peaks = take(count)?.iter().map(|b| *b as f32 / 255.0).collect();
  Some((peaks, duration))
}

fn write_entry(file: &Path, sig: &str, chunks: &[f32], duration: f64) -> std::io::Result<()> {
  let mut out = Vec::with_capacity(32 + sig.len() + chunks.len());
  out.extend_from_slice(CACHE_MAGIC);
  out.extend_from_slice(&(sig.len() as u32).to_le_bytes());
  out.extend_from_slice(sig.as_bytes());
  out.extend_from_slice(&duration.to_le_bytes());
  out.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
  out.extend(chunks.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
  // written aside, then moved in: a reader never sees half an entry
  let tmp = file.with_extension("tmp");
  File::create(&tmp)?.write_all(&out)?;
  fs::rename(&tmp, file)
}

/// marks an entry as just used (its modification date is its last use)
fn touch(file: &Path) {
  if let Ok(f) = File::options().write(true).open(file) {
    let _ = f.set_modified(SystemTime::now());
  }
}

/// drops entries unused for too long, then the least recently used while over the size cap
fn evict(dir: &Path, max_age: Duration, max_bytes: u64) {
  let Ok(read) = fs::read_dir(dir) else { return };
  let now = SystemTime::now();
  let mut kept: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
  for e in read.flatten() {
    let path = e.path();
    let Ok(meta) = e.metadata() else { continue };
    if !meta.is_file() {
      continue;
    }
    let used = meta.modified().unwrap_or(now);
    let stale_tmp = path.extension().is_some_and(|x| x == "tmp") && now.duration_since(used).unwrap_or_default() > Duration::from_secs(3600);
    if stale_tmp || now.duration_since(used).unwrap_or_default() > max_age {
      let _ = fs::remove_file(&path);
    } else if path.extension().is_some_and(|x| x == "peaks") {
      kept.push((used, meta.len(), path));
    }
  }
  let mut total: u64 = kept.iter().map(|k| k.1).sum();
  kept.sort_by_key(|k| k.0);
  for (_, size, path) in kept {
    if total <= max_bytes {
      break;
    }
    if fs::remove_file(&path).is_ok() {
      total -= size;
    }
  }
}

fn maybe_evict(dir: &Path) {
  let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
  let last = LAST_EVICT.load(Ordering::Relaxed);
  if now.saturating_sub(last) < EVICT_EVERY || LAST_EVICT.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
    return;
  }
  let dir = dir.to_path_buf();
  std::thread::spawn(move || evict(&dir, CACHE_MAX_AGE, CACHE_MAX_BYTES));
}

/// peaks of `path`, from the cache in `dir` when it holds this version of the file
fn peaks_cached(dir: Option<&Path>, path: &str, buckets: usize) -> Result<Peaks, String> {
  let sig = signature(path);
  let entry = match (dir, &sig) {
    (Some(d), Some(sig)) => Some(entry_path(d, sig)),
    _ => None,
  };
  if let (Some(file), Some(sig)) = (&entry, &sig) {
    if let Some((chunks, duration)) = read_entry(file, sig) {
      touch(file);
      return Ok(to_buckets(&chunks, duration, buckets));
    }
  }
  let (chunks, duration) = decode_chunks(path)?;
  if let (Some(dir), Some(file), Some(sig)) = (dir, &entry, &sig) {
    if fs::create_dir_all(dir).is_ok() {
      if let Err(e) = write_entry(file, sig, &chunks, duration) {
        log::warn!("waveform cache: {e}");
      }
      maybe_evict(dir);
    }
  }
  Ok(to_buckets(&chunks, duration, buckets))
}

#[tauri::command]
pub async fn waveform_peaks(path: String, buckets: usize, app: tauri::AppHandle) -> Result<Peaks, String> {
  let dir = app.path().app_cache_dir().ok().map(|d| d.join("waveforms"));
  tauri::async_runtime::spawn_blocking(move || peaks_cached(dir.as_deref(), &path, buckets))
    .await
    .map_err(|e| e.to_string())?
}

/// channels of the sound of a media file (from its header, or its first packet)
fn channels_of(path: &str) -> Result<u32, String> {
  let (mut format, track) = open_format(path)?;
  if let Some(c) = track.codec_params.channels {
    return Ok(c.count() as u32);
  }
  // a decoder only when the header does not say (its codec may not be supported)
  let mut decoder = make_decoder(&track)?;
  for _ in 0..64 {
    let Ok(packet) = format.next_packet() else { break };
    if packet.track_id() != track.id {
      continue;
    }
    if let Ok(d) = decoder.decode(&packet) {
      return Ok(d.spec().channels.count() as u32);
    }
  }
  Err("no audio".into())
}

/// channels of a media file's sound (the crosspoint matrix of its cue has one row each)
#[tauri::command]
pub async fn media_channels(path: String) -> Result<u32, String> {
  tauri::async_runtime::spawn_blocking(move || channels_of(&path)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn files_exist(paths: Vec<String>) -> Vec<bool> {
  paths.iter().map(|p| Path::new(p).is_file()).collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  fn wav(dir: &Path, name: &str, secs: f64) -> String {
    let rate = 8000u32;
    let n = (rate as f64 * secs) as usize;
    let mut b = Vec::new();
    b.extend(b"RIFF");
    b.extend((36 + n as u32 * 2).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(rate.to_le_bytes());
    b.extend((rate * 2).to_le_bytes());
    b.extend(2u16.to_le_bytes());
    b.extend(16u16.to_le_bytes());
    b.extend(b"data");
    b.extend((n as u32 * 2).to_le_bytes());
    for i in 0..n {
      let v = ((i as f64 / n as f64) * 30000.0) as i16;
      b.extend(v.to_le_bytes());
    }
    let p = dir.join(name);
    fs::write(&p, b).unwrap();
    p.to_string_lossy().to_string()
  }

  fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cuerider-wcache-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
  }

  fn entries(dir: &Path) -> usize {
    fs::read_dir(dir).map_or(0, |r| r.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "peaks")).count())
  }

  #[test]
  fn caches_and_reuses_the_peaks() {
    let media = temp("media");
    let cache = media.join("cache");
    let f = wav(&media, "a.wav", 2.0);
    let first = peaks_cached(Some(&cache), &f, 100).unwrap();
    assert_eq!(entries(&cache), 1);
    // a hit gives the same peaks (8-bit stored) and any bucket count
    let again = peaks_cached(Some(&cache), &f, 100).unwrap();
    assert!((again.duration - first.duration).abs() < 1e-9);
    assert!(first.peaks.iter().zip(&again.peaks).all(|(a, b)| (a - b).abs() < 0.01));
    assert_eq!(peaks_cached(Some(&cache), &f, 37).unwrap().peaks.len(), 37);
    assert_eq!(entries(&cache), 1);
  }

  #[test]
  fn a_changed_or_renamed_file_is_a_new_entry() {
    let media = temp("change");
    let cache = media.join("cache");
    let f = wav(&media, "a.wav", 1.0);
    peaks_cached(Some(&cache), &f, 50).unwrap();
    // other size (and date): the old entry no longer matches
    let f2 = wav(&media, "a.wav", 1.5);
    let p = peaks_cached(Some(&cache), &f2, 50).unwrap();
    assert!((p.duration - 1.5).abs() < 0.01);
    assert_eq!(entries(&cache), 2);
    // renamed: another key too
    let renamed = media.join("b.wav");
    fs::rename(&f2, &renamed).unwrap();
    peaks_cached(Some(&cache), &renamed.to_string_lossy(), 50).unwrap();
    assert_eq!(entries(&cache), 3);
  }

  #[test]
  fn evicts_old_entries_then_the_least_recently_used() {
    let dir = temp("evict");
    let now = SystemTime::now();
    let mk = |name: &str, age_days: u64, size: usize| {
      let p = dir.join(name);
      fs::write(&p, vec![0u8; size]).unwrap();
      File::options().write(true).open(&p).unwrap().set_modified(now - Duration::from_secs(age_days * 86400)).unwrap();
    };
    mk("old.peaks", 90, 10);
    mk("a.peaks", 5, 400);
    mk("b.peaks", 3, 400);
    mk("c.peaks", 1, 400);
    evict(&dir, CACHE_MAX_AGE, 900);
    let left: Vec<String> = fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    assert!(!left.contains(&"old.peaks".to_string()));
    // over 900 bytes: the least recently used (a) goes
    assert!(!left.contains(&"a.peaks".to_string()));
    assert!(left.contains(&"b.peaks".to_string()) && left.contains(&"c.peaks".to_string()));
  }
}
