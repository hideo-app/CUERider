//! Audio inputs: a sound card's inputs (WASAPI, ASIO) and DAW tracks (CueRider Send
//! plugin), each written into a tap (see `live`) that Mic cue voices read.
//!
//! - one capture stream per device in use, opened when the inputs are configured (never
//!   when a cue starts: on ASIO adding an input restarts the driver for a moment)
//! - ASIO: inputs on the driver the outputs use (one driver per process); the input stream
//!   is made again whenever that driver's output stream is
//! - DAW: `virtual:daw-in:<n>` is the shared memory the plugin in slot n writes; looked
//!   for again every half second until the plugin is there

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use serde::{Deserialize, Serialize};

use super::live::Tap;
use super::{device_name, host_label, is_asio_device, Control, Ctl};

/// prefix of a DAW input's device id ("virtual:daw-in:3" = Send plugins in slot 3)
pub const DAW_IN_PREFIX: &str = "virtual:daw-in:";

/// the shared memory a CueRider Send plugin in slot `n` writes (daw-plugin/src/shared.rs)
pub fn daw_in_name(slot: &str) -> String {
  format!(r"Local\CueRider-DAW-in-{slot}-audio")
}

#[derive(Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct InputConfig {
  pub id: String,
  /// cpal device id ('' = system default input) or `virtual:daw-in:<n>`
  pub device: String,
  /// the device's channels it takes (0-based)
  pub channels: Vec<u32>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct InputStatus {
  pub id: String,
  pub device: String,
  /// "WASAPI", "ASIO", "DAW"
  pub host: String,
  /// the device is open (DAW: its plugin's memory is there)
  pub ok: bool,
  /// sound is arriving now
  pub active: bool,
  pub error: String,
  pub rate: u32,
  /// the device's channels
  pub device_channels: u32,
  /// DAW: the track's name
  pub name: String,
}

/// what the engine plays inputs from (written by the control thread)
#[derive(Default)]
pub struct InputTable {
  /// device id → its tap
  taps: HashMap<String, Arc<Tap>>,
  /// input id → device id, its channels
  map: HashMap<String, (String, Vec<usize>)>,
  errors: HashMap<String, String>,
}

pub type Inputs = Arc<Mutex<InputTable>>;

impl InputTable {
  /// an input's tap and channels
  pub fn get(&self, input: &str) -> Option<(Arc<Tap>, Vec<usize>)> {
    let (dev, pick) = self.map.get(input)?;
    Some((self.taps.get(dev)?.clone(), pick.clone()))
  }

  /// an input's tap and its `i`-th channel (None if it takes fewer), without the whole pick
  pub fn channel(&self, input: &str, i: usize) -> Option<(Arc<Tap>, Option<usize>)> {
    let (dev, pick) = self.map.get(input)?;
    Some((self.taps.get(dev)?.clone(), pick.get(i).copied()))
  }

  pub fn status(&self) -> Vec<InputStatus> {
    let mut out: Vec<InputStatus> = self
      .map
      .iter()
      .map(|(id, (dev, _))| {
        let tap = self.taps.get(dev);
        let h = tap.map(|t| t.header());
        InputStatus {
          id: id.clone(),
          device: dev.clone(),
          host: if dev.starts_with(DAW_IN_PREFIX) { "DAW".into() } else { host_label(dev) },
          ok: tap.is_some(),
          active: tap.is_some_and(|t| t.live()),
          error: self.errors.get(dev).cloned().unwrap_or_default(),
          rate: h.map_or(0, |h| h.rate),
          device_channels: h.map_or(0, |h| h.channels),
          name: tap.map(|t| t.name()).unwrap_or_default(),
        }
      })
      .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
  }

  /// the loudest sample of each input over the last ~40 ms (meters)
  pub fn peaks(&self) -> HashMap<String, f32> {
    self
      .map
      .iter()
      .filter_map(|(id, (dev, pick))| {
        let tap = self.taps.get(dev)?;
        Some((id.clone(), if tap.live() { tap.peak(pick, 2048) } else { 0.0 }))
      })
      .collect()
  }
}

/// a capture stream the control thread keeps
pub struct InStream {
  device: String,
  tap: Arc<Tap>,
  /// ASIO: the output stream of the driver it was made with (made again with it)
  out_serial: u32,
  _stream: cpal::Stream,
}

fn build_input<T>(device: &cpal::Device, config: &cpal::StreamConfig, tap: Arc<Tap>, ctl: std::sync::mpsc::Sender<Ctl>, dev: String) -> Result<cpal::Stream, String>
where
  T: SizedSample,
  f32: FromSample<T>,
{
  let channels = config.channels as usize;
  // converted samples; whole frames, a block at a time (never reallocated in the callback)
  let mut scratch = vec![0f32; 4096 * channels];
  let data = move |data: &[T], _: &cpal::InputCallbackInfo| {
    for chunk in data.chunks(scratch.len()) {
      let n = chunk.len() / channels * channels;
      for (o, s) in scratch[..n].iter_mut().zip(chunk) {
        *o = s.to_sample::<f32>();
      }
      tap.write(&scratch[..n]);
    }
  };
  let err = move |e: cpal::StreamError| {
    log::warn!("audio input {dev}: {e}");
    let _ = ctl.send(Ctl::InputFailed(dev.clone()));
  };
  device.build_input_stream::<T, _, _>(config, data, err, None).map_err(|e| e.to_string())
}

impl Control {
  /// '' = the system's default input; ASIO only on the driver the outputs use
  fn input_device(&mut self, id: &str) -> Result<cpal::Device, String> {
    if id.is_empty() {
      return self.host(cpal::default_host().id()).and_then(|h| h.default_input_device()).ok_or_else(|| "no input device".to_string());
    }
    if is_asio_device(id) {
      if let Some((kept, dev)) = &self.asio_device {
        if kept != id {
          return Err("ASIO: inputs must be on the driver the outputs use".into());
        }
        return Ok(dev.clone());
      }
      return self.find_device(id).ok_or_else(|| "device not found".to_string());
    }
    let did = cpal::DeviceId::from_str(id).map_err(|_| "device not found".to_string())?;
    self.host(did.0).and_then(|h| h.device_by_id(&did)).ok_or_else(|| "device not found".to_string())
  }

  /// serial of the output stream an ASIO device has open (0 = none / not ASIO)
  fn asio_out_serial(&self, dev: &str) -> u32 {
    if !is_asio_device(dev) {
      return 0;
    }
    self.streams.iter().find(|s| s.resolved == dev).map_or(0, |s| s.serial)
  }

  fn open_input(&mut self, dev: &str) -> Result<InStream, String> {
    let device = self.input_device(dev)?;
    let def = device.default_input_config().map_err(|e| e.to_string())?;
    let mut config = def.config();
    // ASIO: one rate and one block size for the whole driver (the outputs')
    if let Some(out) = self.streams.iter().find(|s| s.resolved == dev) {
      config.sample_rate = out.rate;
      let b = out.buffer.load(std::sync::atomic::Ordering::Relaxed);
      if b > 0 {
        config.buffer_size = cpal::BufferSize::Fixed(b);
      }
    }
    let tap = Tap::local(config.sample_rate, config.channels as usize);
    let (t, tx, d) = (tap.clone(), self.tx.clone(), dev.to_string());
    let stream = match def.sample_format() {
      cpal::SampleFormat::F32 => build_input::<f32>(&device, &config, t, tx, d),
      cpal::SampleFormat::F64 => build_input::<f64>(&device, &config, t, tx, d),
      cpal::SampleFormat::I16 => build_input::<i16>(&device, &config, t, tx, d),
      cpal::SampleFormat::I32 => build_input::<i32>(&device, &config, t, tx, d),
      cpal::SampleFormat::U16 => build_input::<u16>(&device, &config, t, tx, d),
      cpal::SampleFormat::I24 => build_input::<cpal::I24>(&device, &config, t, tx, d),
      f => Err(format!("unsupported sample format {f}")),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    log::info!("audio: input {} open, {} Hz, {} ch", device_name(&device), config.sample_rate, config.channels);
    Ok(InStream { device: dev.to_string(), tap, out_serial: self.asio_out_serial(dev), _stream: stream })
  }

  /// opens / closes the capture streams and DAW taps the inputs need (after the outputs)
  pub(super) fn apply_inputs(&mut self) {
    let enabled = self.config.enabled;
    let inputs = if enabled { self.config.inputs.clone() } else { Vec::new() };
    let mut wanted: Vec<String> = Vec::new();
    for i in &inputs {
      if !wanted.contains(&i.device) {
        wanted.push(i.device.clone());
      }
    }
    // gone, or an ASIO input whose driver's outputs were made again
    let outs: Vec<(String, u32)> = self.in_streams.iter().map(|s| (s.device.clone(), self.asio_out_serial(&s.device))).collect();
    let mut keep = Vec::new();
    for (s, (dev, out)) in std::mem::take(&mut self.in_streams).into_iter().zip(outs) {
      if wanted.contains(&dev) && s.out_serial == out {
        keep.push(s);
      }
    }
    self.in_streams = keep;
    let old: HashMap<String, Arc<Tap>> = self.inputs.lock().unwrap().taps.clone();
    let mut taps = HashMap::new();
    let mut errors = HashMap::new();
    for dev in &wanted {
      if let Some(slot) = dev.strip_prefix(DAW_IN_PREFIX) {
        #[cfg(windows)]
        let tap = old.get(dev).cloned().or_else(|| Tap::open_shared(&daw_in_name(slot)));
        #[cfg(not(windows))]
        let tap: Option<Arc<Tap>> = {
          let _ = slot;
          None
        };
        match tap {
          Some(t) => {
            taps.insert(dev.clone(), t);
          }
          None => {
            errors.insert(dev.clone(), "waiting for the CueRider Send plugin".to_string());
          }
        }
        continue;
      }
      if let Some(s) = self.in_streams.iter().find(|s| &s.device == dev) {
        taps.insert(dev.clone(), s.tap.clone());
        continue;
      }
      match self.open_input(dev) {
        Ok(s) => {
          taps.insert(dev.clone(), s.tap.clone());
          self.in_streams.push(s);
        }
        Err(e) => {
          log::warn!("audio: input {dev:?}: {e}");
          errors.insert(dev.clone(), e);
        }
      }
    }
    let map = inputs.iter().map(|i| (i.id.clone(), (i.device.clone(), i.channels.iter().map(|c| *c as usize).collect()))).collect();
    *self.inputs.lock().unwrap() = InputTable { taps, map, errors };
  }

  /// some inputs are not there yet (a DAW plugin, a device that failed): try again
  pub(super) fn inputs_missing(&self) -> bool {
    !self.inputs.lock().unwrap().errors.is_empty()
  }

  pub(super) fn input_failed(&mut self, dev: &str) {
    self.in_streams.retain(|s| s.device != dev);
    let mut t = self.inputs.lock().unwrap();
    t.taps.remove(dev);
    t.errors.insert(dev.to_string(), "device lost".into());
  }

  /// input devices of a host (capture; WASAPI also lists outputs, as loopback)
  pub(super) fn list_inputs(&mut self, hid: cpal::HostId, default_host: cpal::HostId) -> Vec<super::DeviceInfo> {
    let mut out = Vec::new();
    let Some(host) = self.host(hid) else { return out };
    let def = if hid == default_host { host.default_input_device().and_then(|d| d.id().ok()).map(|i| i.to_string()) } else { None };
    let Ok(devices) = host.input_devices() else { return out };
    for d in devices {
      let Ok(id) = d.id().map(|i| i.to_string()) else { continue };
      let (channels, rate) = d.default_input_config().map(|c| (c.channels(), c.sample_rate())).unwrap_or((0, 0));
      out.push(super::DeviceInfo { is_default: def.as_deref() == Some(id.as_str()), id, name: device_name(&d), channels, rate, host: hid.name().to_string(), input: true });
    }
    out
  }
}

#[cfg(test)]
impl InputTable {
  /// an input on a tap, without a device (tests)
  pub fn insert(&mut self, input: &str, tap: Arc<Tap>, pick: Vec<usize>) {
    self.taps.insert(format!("test:{input}"), tap);
    self.map.insert(input.to_string(), (format!("test:{input}"), pick));
  }
}
