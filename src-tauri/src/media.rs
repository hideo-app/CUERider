//! Media helpers for the frontend: waveform peaks (streaming decode with symphonia,
//! low memory even for hour-long files) and missing-file checks.

use std::fs::File;
use std::path::Path;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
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

fn decode_peaks(path: &str, buckets: usize) -> Result<Peaks, String> {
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
  let track = format
    .default_track()
    .ok_or_else(|| "no audio track".to_string())?
    .clone();
  let rate = track.codec_params.sample_rate.unwrap_or(44100) as f64;
  let mut decoder = symphonia::default::get_codecs()
    .make(&track.codec_params, &DecoderOptions::default())
    .map_err(|e| format!("unsupported codec: {e}"))?;

  let chunk_frames = ((rate / CHUNKS_PER_SECOND).max(1.0)) as usize;
  let mut chunks: Vec<f32> = Vec::new();
  let mut current = 0f32;
  let mut in_chunk = 0usize;
  let mut frames_total = 0usize;
  let mut buf: Option<SampleBuffer<f32>> = None;

  loop {
    let packet = match format.next_packet() {
      Ok(p) => p,
      Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
      Err(SymError::ResetRequired) => break,
      Err(_) => break,
    };
    if packet.track_id() != track.id {
      continue;
    }
    let decoded = match decoder.decode(&packet) {
      Ok(d) => d,
      Err(SymError::DecodeError(_)) => continue,
      Err(_) => break,
    };
    let spec = *decoded.spec();
    let channels = spec.channels.count().max(1);
    let sb = buf.get_or_insert_with(|| SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
    if sb.capacity() < decoded.capacity() * channels {
      *sb = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
    }
    sb.copy_interleaved_ref(decoded);
    for frame in sb.samples().chunks(channels) {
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

  // resample to the requested number of buckets (max of each range)
  let buckets = buckets.clamp(16, 20000);
  let mut peaks = vec![0f32; buckets];
  if !chunks.is_empty() {
    for (i, p) in peaks.iter_mut().enumerate() {
      let a = i * chunks.len() / buckets;
      let b = (((i + 1) * chunks.len()) / buckets).max(a + 1).min(chunks.len());
      *p = chunks[a..b].iter().cloned().fold(0.0, f32::max);
    }
  }
  Ok(Peaks { peaks, duration: frames_total as f64 / rate })
}

#[tauri::command]
pub async fn waveform_peaks(path: String, buckets: usize) -> Result<Peaks, String> {
  tauri::async_runtime::spawn_blocking(move || decode_peaks(&path, buckets))
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn files_exist(paths: Vec<String>) -> Vec<bool> {
  paths.iter().map(|p| Path::new(p).is_file()).collect()
}
