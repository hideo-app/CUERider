//! Installs the CueRider OBS plugin (built with the app, see build.rs) for this user's OBS:
//! %ProgramData%\obs-studio\plugins\cuerider-obs\bin\64bit\cuerider-obs.dll (no admin rights).

use serde::Serialize;
use std::path::PathBuf;

static PLUGIN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cuerider-obs.dll"));

fn target() -> PathBuf {
  let data = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| r"C:\ProgramData".into());
  data.join("obs-studio").join("plugins").join("cuerider-obs").join("bin").join("64bit").join("cuerider-obs.dll")
}

fn obs_installed() -> bool {
  let programs = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| r"C:\Program Files".into());
  programs.join("obs-studio").join("bin").join("64bit").join("obs64.exe").exists()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginStatus {
  /// the app carries the plugin
  pub available: bool,
  pub obs_found: bool,
  pub installed: bool,
  /// installed and the same as the app's
  pub current: bool,
  pub path: String,
}

#[tauri::command]
pub fn obs_plugin_status() -> PluginStatus {
  let path = target();
  let on_disk = std::fs::read(&path).ok();
  PluginStatus {
    available: !PLUGIN.is_empty(),
    obs_found: obs_installed(),
    installed: on_disk.is_some(),
    current: on_disk.as_deref() == Some(PLUGIN) && !PLUGIN.is_empty(),
    path: path.display().to_string(),
  }
}

/// copy the plugin into OBS's plugin folder (OBS must be restarted to load it)
#[tauri::command]
pub fn obs_plugin_install() -> Result<PluginStatus, String> {
  if PLUGIN.is_empty() {
    return Err("this CueRider build does not include the plugin for OBS".into());
  }
  let path = target();
  std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| format!("OBS plugin folder: {e}"))?;
  std::fs::write(&path, PLUGIN).map_err(|e| {
    if e.raw_os_error() == Some(32) {
      "the plugin is in use: close OBS and try again".to_string()
    } else {
      format!("plugin installation: {e}")
    }
  })?;
  Ok(obs_plugin_status())
}

// ------------------------------------------------------------------ DAW plugin (CLAP)

static CLAP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/CueRider.clap"));

/// the per-user CLAP folder every CLAP host scans (no admin rights)
fn clap_target() -> PathBuf {
  let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Users\Default\AppData\Local"));
  local.join("Programs").join("Common").join("CLAP").join("CueRider.clap")
}

#[tauri::command]
pub fn daw_plugin_status() -> PluginStatus {
  let path = clap_target();
  let on_disk = std::fs::read(&path).ok();
  PluginStatus {
    available: !CLAP.is_empty(),
    obs_found: true,
    installed: on_disk.is_some(),
    current: on_disk.as_deref() == Some(CLAP) && !CLAP.is_empty(),
    path: path.display().to_string(),
  }
}

/// copy the CLAP plugin where REAPER (and any CLAP host) finds it; rescan plugins in the DAW
#[tauri::command]
pub fn daw_plugin_install() -> Result<PluginStatus, String> {
  if CLAP.is_empty() {
    return Err("this CueRider build does not include the plugin for DAW".into());
  }
  let path = clap_target();
  std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| format!("CLAP folder: {e}"))?;
  std::fs::write(&path, CLAP).map_err(|e| {
    if e.raw_os_error() == Some(32) {
      "the plugin is in use: close REAPER and try again".to_string()
    } else {
      format!("plugin installation: {e}")
    }
  })?;
  Ok(daw_plugin_status())
}

/// the audio buses playing into the DAW plugin, for its "Bus" choice: (id, name)
#[tauri::command]
pub fn daw_index(buses: Vec<(String, String)>) {
  super::obs_share::publish_daw_index(&buses);
}
