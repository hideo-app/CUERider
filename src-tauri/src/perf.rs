//! The Performance panel's figures: the process (CPU, memory), the audio engine (load of
//! each output stream, voices, gaps) and the video buses (frames, drawing time, late
//! frames, decoders). Counters are cumulative: the panel shows the change since its last
//! read, about once a second.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::audio::AudioEngine;
use crate::video::{VideoOutput, VideoPerf};

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProcessPerf {
  /// CPU time used so far, all threads (ns)
  pub cpu_ns: u64,
  pub cpus: u32,
  /// memory in use (bytes): the working set and the private (committed) memory
  pub working_set: u64,
  pub private: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PerfStats {
  /// when it was read (ms since 1970), to turn counters into rates
  pub at_ms: f64,
  pub process: ProcessPerf,
  pub audio: crate::audio::AudioPerf,
  pub video: VideoPerf,
}

#[cfg(windows)]
fn process() -> ProcessPerf {
  use windows::Win32::Foundation::FILETIME;
  use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
  use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
  let ft = |f: FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) * 100;
  let mut out = ProcessPerf { cpus: std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(1), ..Default::default() };
  unsafe {
    let me = GetCurrentProcess();
    let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    if GetProcessTimes(me, &mut c, &mut e, &mut k, &mut u).is_ok() {
      out.cpu_ns = ft(k) + ft(u);
    }
    let mut m = PROCESS_MEMORY_COUNTERS_EX { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
    if GetProcessMemoryInfo(me, &mut m as *mut _ as *mut PROCESS_MEMORY_COUNTERS, m.cb).is_ok() {
      out.working_set = m.WorkingSetSize as u64;
      out.private = m.PrivateUsage as u64;
    }
  }
  out
}

#[cfg(not(windows))]
fn process() -> ProcessPerf {
  ProcessPerf::default()
}

#[tauri::command]
pub fn perf_stats(audio: tauri::State<'_, Arc<AudioEngine>>, video: tauri::State<'_, VideoOutput>) -> PerfStats {
  PerfStats {
    at_ms: SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0),
    process: process(),
    audio: audio.perf(),
    video: video.perf(),
  }
}
