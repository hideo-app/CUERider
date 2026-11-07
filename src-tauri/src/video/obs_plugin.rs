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
