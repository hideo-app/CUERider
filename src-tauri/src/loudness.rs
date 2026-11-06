//! Integrated loudness (EBU R128 / ITU-R BS.1770-4) and sample peak of a media file.
//!
//! K-weighting (two biquads, coefficients computed for the file's sample rate), mean
//! square per 100 ms, 400 ms gating blocks with 75 % overlap, absolute gate at -70 LUFS
//! and relative gate at -10 LU.

use std::fs::File;
use std::path::Path;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

#[derive(Clone, Copy)]
struct Biquad {
  b0: f64,
  b1: f64,
  b2: f64,
  a1: f64,
  a2: f64,
  z1: f64,
  z2: f64,
}

impl Biquad {
  fn process(&mut self, x: f64) -> f64 {
    // transposed direct form II
    let y = self.b0 * x + self.z1;
    self.z1 = self.b1 * x - self.a1 * y + self.z2;
    self.z2 = self.b2 * x - self.a2 * y;
    y
  }
}

/// the two K-weighting stages for a sample rate (same formulas as libebur128)
fn k_weighting(rate: f64) -> [Biquad; 2] {
  let pi = std::f64::consts::PI;
  // stage 1: high shelf
  let (f0, g, q) = (1681.974450955533, 3.999843853973347, 0.7071752369554196);
  let k = (pi * f0 / rate).tan();
  let vh = 10f64.powf(g / 20.0);
  let vb = vh.powf(0.4996667741545416);
  let a0 = 1.0 + k / q + k * k;
  let shelf = Biquad {
    b0: (vh + vb * k / q + k * k) / a0,
    b1: 2.0 * (k * k - vh) / a0,
    b2: (vh - vb * k / q + k * k) / a0,
    a1: 2.0 * (k * k - 1.0) / a0,
    a2: (1.0 - k / q + k * k) / a0,
    z1: 0.0,
    z2: 0.0,
  };
  // stage 2: high pass
  let (f0, q) = (38.13547087602444, 0.5003270373238773);
  let k = (pi * f0 / rate).tan();
  let a0 = 1.0 + k / q + k * k;
  let hp = Biquad {
    b0: 1.0,
    b1: -2.0,
    b2: 1.0,
    a1: 2.0 * (k * k - 1.0) / a0,
    a2: (1.0 - k / q + k * k) / a0,
    z1: 0.0,
    z2: 0.0,
  };
  [shelf, hp]
}

pub struct Meter {
  channels: usize,
  filters: Vec<[Biquad; 2]>,
  weights: Vec<f64>,
  /// frames per 100 ms segment
  seg_len: usize,
  in_seg: usize,
  /// per-channel sum of squares in the current segment
  acc: Vec<f64>,
  /// weighted mean square of every complete 100 ms segment
  segments: Vec<f64>,
  peak: f32,
}

impl Meter {
  pub fn new(rate: u32, channels: usize) -> Self {
    let channels = channels.max(1);
    // BS.1770 channel weights: L R C = 1, LFE ignored, surrounds 1.41 (5.1 order L R C LFE Ls Rs)
    let weights = (0..channels)
      .map(|i| if channels >= 6 && i == 3 { 0.0 } else if channels >= 5 && i >= 4 { 1.41 } else { 1.0 })
      .collect();
    Meter {
      channels,
      filters: vec![k_weighting(rate as f64); channels],
      weights,
      seg_len: ((rate as f64) / 10.0).round().max(1.0) as usize,
      in_seg: 0,
      acc: vec![0.0; channels],
      segments: Vec::new(),
      peak: 0.0,
    }
  }

  /// interleaved samples
  pub fn push(&mut self, samples: &[f32]) {
    for frame in samples.chunks_exact(self.channels) {
      for (c, &s) in frame.iter().enumerate() {
        let a = s.abs();
        if a > self.peak {
          self.peak = a;
        }
        let [f1, f2] = &mut self.filters[c];
        let y = f2.process(f1.process(s as f64));
        self.acc[c] += y * y;
      }
      self.in_seg += 1;
      if self.in_seg == self.seg_len {
        let n = self.seg_len as f64;
        let z = self.acc.iter().zip(&self.weights).map(|(sum, w)| w * sum / n).sum();
        self.segments.push(z);
        self.acc.iter_mut().for_each(|a| *a = 0.0);
        self.in_seg = 0;
      }
    }
  }

  /// integrated loudness in LUFS; None for silence or less than 400 ms
  pub fn integrated(&self) -> Option<f64> {
    let lufs = |z: f64| -0.691 + 10.0 * z.log10();
    let blocks: Vec<f64> = self.segments.windows(4).map(|w| w.iter().sum::<f64>() / 4.0).collect();
    let gated: Vec<f64> = blocks.into_iter().filter(|&z| z > 0.0 && lufs(z) > -70.0).collect();
    if gated.is_empty() {
      return None;
    }
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let relative = lufs(mean(&gated)) - 10.0;
    let kept: Vec<f64> = gated.into_iter().filter(|&z| lufs(z) > relative).collect();
    if kept.is_empty() {
      return None;
    }
    Some(lufs(mean(&kept)))
  }

  /// sample peak in dBFS (-inf for silence)
  pub fn peak_db(&self) -> f64 {
    20.0 * (self.peak as f64).log10()
  }
}

#[derive(serde::Serialize)]
pub struct Loudness {
  /// None = silent / too short
  pub lufs: Option<f64>,
  /// dBFS; None = silent
  pub peak: Option<f64>,
}

/// measures `path` between `start` and `end` seconds (end 0 = end of file)
fn measure(path: &str, start: f64, end: f64) -> Result<Loudness, String> {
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
  let track = crate::media::audio_track(format.as_ref()).ok_or_else(|| "no audio track".to_string())?;
  let rate = track.codec_params.sample_rate.unwrap_or(44100);
  let mut decoder = symphonia::default::get_codecs()
    .make(&track.codec_params, &DecoderOptions::default())
    .map_err(|e| format!("unsupported codec: {e}"))?;

  // start a little early and skip frames precisely (seeks land on packet boundaries)
  let mut frame_pos: u64 = 0;
  if start > 0.0 {
    let to = SeekTo::Time { time: Time::from(start), track_id: Some(track.id) };
    if let Ok(seeked) = format.seek(SeekMode::Accurate, to) {
      frame_pos = seeked.actual_ts;
      decoder.reset();
    }
  }
  let first = (start * rate as f64) as u64;
  let last = if end > 0.0 { (end * rate as f64) as u64 } else { u64::MAX };

  let mut meter: Option<Meter> = None;
  let mut buf: Option<SampleBuffer<f32>> = None;
  while frame_pos < last {
    let Ok(packet) = format.next_packet() else { break };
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
    let frames = decoded.frames() as u64;
    let sb = buf.get_or_insert_with(|| SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
    if sb.capacity() < decoded.capacity() * channels {
      *sb = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
    }
    sb.copy_interleaved_ref(decoded);
    let m = meter.get_or_insert_with(|| Meter::new(spec.rate, channels));
    // the part of this packet inside [first, last)
    let from = first.saturating_sub(frame_pos).min(frames) as usize;
    let to = (last.saturating_sub(frame_pos)).min(frames) as usize;
    if to > from {
      m.push(&sb.samples()[from * channels..to * channels]);
    }
    frame_pos += frames;
  }
  let m = meter.ok_or_else(|| "no audio".to_string())?;
  let peak = m.peak_db();
  Ok(Loudness { lufs: m.integrated(), peak: peak.is_finite().then_some(peak) })
}

#[tauri::command]
pub async fn measure_loudness(path: String, start: f64, end: f64) -> Result<Loudness, String> {
  tauri::async_runtime::spawn_blocking(move || measure(&path, start, end))
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
  use super::*;

  fn sine(rate: u32, channels: usize, secs: f64, freq: f64, amp_db: f64) -> Vec<f32> {
    let amp = 10f64.powf(amp_db / 20.0);
    let n = (rate as f64 * secs) as usize;
    let mut out = Vec::with_capacity(n * channels);
    for i in 0..n {
      let v = (amp * (2.0 * std::f64::consts::PI * freq * i as f64 / rate as f64).sin()) as f32;
      for _ in 0..channels {
        out.push(v);
      }
    }
    out
  }

  fn measure_samples(rate: u32, channels: usize, s: &[f32]) -> Meter {
    let mut m = Meter::new(rate, channels);
    // in uneven pieces, like decoded packets
    for chunk in s.chunks(1153 * channels) {
      m.push(chunk);
    }
    m
  }

  #[test]
  fn ebu_3341_stereo_sine_minus_23() {
    // EBU Tech 3341 case 1: stereo 1 kHz sine at -23 dBFS → -23.0 LUFS (±0.1)
    for rate in [44100, 48000] {
      let m = measure_samples(rate, 2, &sine(rate, 2, 20.0, 1000.0, -23.0));
      let l = m.integrated().unwrap();
      assert!((l + 23.0).abs() < 0.1, "{rate}: {l}");
      assert!((m.peak_db() + 23.0).abs() < 0.01);
    }
  }

  #[test]
  fn mono_is_3_db_lower_than_the_same_on_two_channels() {
    let l = measure_samples(48000, 1, &sine(48000, 1, 10.0, 1000.0, -23.0)).integrated().unwrap();
    assert!((l + 26.01).abs() < 0.1, "{l}");
  }

  #[test]
  fn gating_ignores_silence() {
    // 10 s of tone then 10 s of silence: same loudness as the tone alone
    let mut s = sine(48000, 2, 10.0, 1000.0, -20.0);
    s.extend(std::iter::repeat(0.0).take(48000 * 2 * 10));
    let l = measure_samples(48000, 2, &s).integrated().unwrap();
    assert!((l + 20.0).abs() < 0.1, "{l}");
    assert!(measure_samples(48000, 2, &vec![0.0; 48000 * 2 * 3]).integrated().is_none());
    assert!(measure_samples(48000, 2, &sine(48000, 2, 0.2, 1000.0, -20.0)).integrated().is_none());
  }

  #[test]
  fn measures_a_wav_file_and_a_trimmed_part() {
    // 3 s at -30 dBFS then 3 s at -10 dBFS, 16-bit stereo WAV
    let rate = 48000u32;
    let mut s = sine(rate, 2, 3.0, 1000.0, -30.0);
    s.extend(sine(rate, 2, 3.0, 1000.0, -10.0));
    let mut bytes = Vec::new();
    let data_len = (s.len() * 2) as u32;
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
    for v in &s {
      bytes.extend(((v * 32767.0).round() as i16).to_le_bytes());
    }
    let p = std::env::temp_dir().join(format!("cuerider-lufs-{}.wav", std::process::id()));
    std::fs::write(&p, bytes).unwrap();
    let path = p.to_string_lossy().to_string();

    let whole = measure(&path, 0.0, 0.0).unwrap();
    let quiet = measure(&path, 0.0, 3.0).unwrap();
    let loud = measure(&path, 3.0, 0.0).unwrap();
    std::fs::remove_file(&p).ok();
    assert!((quiet.lufs.unwrap() + 30.0).abs() < 0.2, "{:?}", quiet.lufs);
    assert!((loud.lufs.unwrap() + 10.0).abs() < 0.2, "{:?}", loud.lufs);
    // the relative gate drops the quiet half (-20 LU below)
    assert!((whole.lufs.unwrap() + 10.0).abs() < 0.3, "{:?}", whole.lufs);
    assert!((whole.peak.unwrap() + 10.0).abs() < 0.05);
    assert!((quiet.peak.unwrap() + 30.0).abs() < 0.05);
  }
}
