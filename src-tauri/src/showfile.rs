//! Crash-safe show files.
//!
//! - Saving writes a temporary file next to the show, flushes it to disk and renames it
//!   over the show, so a crash or a full disk never leaves a half-written show behind.
//!   The previous version is kept as `<show>.bak`.
//! - The autosave (the current state, restored on the next start) and periodic snapshots
//!   live in the app data folder, not in the WebView's localStorage.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use tauri::Manager;

/// snapshots kept in the backup folder (oldest removed first)
const MAX_SNAPSHOTS: usize = 30;

/// write `data` to `path` atomically: temp file in the same folder → fsync → rename
pub fn atomic_write(path: &Path, data: &[u8]) -> std::io::Result<()> {
  let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
  let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "show".into());
  // a name of its own per write: saves run on worker threads, two may overlap
  static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
  let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
  let tmp = dir.join(format!(".{name}.{}.{seq}.tmp", std::process::id()));
  let result = (|| {
    let mut f = fs::File::create(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    // replaces an existing file (MoveFileEx with REPLACE_EXISTING on Windows)
    fs::rename(&tmp, path)
  })();
  if result.is_err() {
    let _ = fs::remove_file(&tmp);
  }
  result
}

fn bak_path(path: &Path) -> PathBuf {
  let mut s = path.as_os_str().to_owned();
  s.push(".bak");
  PathBuf::from(s)
}

/// save a show: the file on disk (if any, and if different) becomes `<path>.bak`, then the
/// new content replaces it atomically
pub fn save_with_backup(path: &Path, json: &str) -> std::io::Result<()> {
  if let Ok(old) = fs::read(path) {
    if old != json.as_bytes() {
      atomic_write(&bak_path(path), &old)?;
    }
  }
  atomic_write(path, json.as_bytes())
}

/// remove the oldest `.cuerider` files beyond `keep` (names start with a sortable timestamp)
fn prune(dir: &Path, keep: usize) {
  let Ok(rd) = fs::read_dir(dir) else { return };
  let mut files: Vec<PathBuf> = rd
    .filter_map(|e| e.ok().map(|e| e.path()))
    .filter(|p| p.extension().is_some_and(|x| x == "cuerider"))
    .collect();
  if files.len() <= keep {
    return;
  }
  files.sort();
  for p in &files[..files.len() - keep] {
    let _ = fs::remove_file(p);
  }
}

/// keep only characters that are safe in a file name on every OS
fn safe_name(s: &str) -> String {
  let cleaned: String = s
    .chars()
    .map(|c| if c.is_alphanumeric() || " -_.()".contains(c) { c } else { '_' })
    .collect();
  let trimmed = cleaned.trim().trim_matches('.').trim();
  let short: String = trimmed.chars().take(60).collect();
  if short.is_empty() { "show".into() } else { short }
}

fn data_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
  app.path().app_data_dir().map_err(|e| e.to_string())
}

fn backup_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
  Ok(data_dir(app)?.join("backups"))
}

fn autosave_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
  Ok(data_dir(app)?.join("autosave.json"))
}

/// file writes with fsync: on a worker thread, not the UI one (sync commands run there)
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
  tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn save_show(path: String, json: String) -> Result<(), String> {
  blocking(move || save_with_backup(Path::new(&path), &json).map_err(|e| e.to_string())).await
}

/// `<path>.bak` if it exists
#[tauri::command]
pub fn show_backup_of(path: String) -> Option<String> {
  let p = bak_path(Path::new(&path));
  p.is_file().then(|| p.to_string_lossy().into_owned())
}

/// the autosave record (JSON written by the UI: path, show, dirty flag)
#[tauri::command]
pub async fn autosave_write(app: tauri::AppHandle, data: String) -> Result<(), String> {
  let p = autosave_path(&app)?;
  blocking(move || {
    if let Some(dir) = p.parent() {
      fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    atomic_write(&p, data.as_bytes()).map_err(|e| e.to_string())
  })
  .await
}

#[tauri::command]
pub fn autosave_read(app: tauri::AppHandle) -> Option<String> {
  fs::read_to_string(autosave_path(&app).ok()?).ok()
}

/// a timestamped copy of the show in the backup folder; `stamp` is "YYYYMMDD-HHMMSS"
#[tauri::command]
pub async fn snapshot_write(app: tauri::AppHandle, stamp: String, name: String, json: String) -> Result<String, String> {
  let dir = backup_dir(&app)?;
  blocking(move || {
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let p = dir.join(format!("{} {}.cuerider", safe_name(&stamp), safe_name(&name)));
    atomic_write(&p, json.as_bytes()).map_err(|e| e.to_string())?;
    prune(&dir, MAX_SNAPSHOTS);
    Ok(p.to_string_lossy().into_owned())
  })
  .await
}

/// show the backup folder in the system file manager
#[tauri::command]
pub fn open_backup_folder(app: tauri::AppHandle) -> Result<(), String> {
  let dir = backup_dir(&app)?;
  fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
  #[cfg(windows)]
  let cmd = "explorer";
  #[cfg(target_os = "macos")]
  let cmd = "open";
  #[cfg(all(unix, not(target_os = "macos")))]
  let cmd = "xdg-open";
  std::process::Command::new(cmd).arg(&dir).spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
  use super::*;

  fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cuerider-test-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
  }

  #[test]
  fn save_replaces_and_keeps_previous_as_bak() {
    let d = temp_dir("save");
    let p = d.join("a.cuerider");
    save_with_backup(&p, "one").unwrap();
    assert_eq!(fs::read_to_string(&p).unwrap(), "one");
    assert!(!bak_path(&p).exists());
    save_with_backup(&p, "two").unwrap();
    assert_eq!(fs::read_to_string(&p).unwrap(), "two");
    assert_eq!(fs::read_to_string(bak_path(&p)).unwrap(), "one");
    // saving the same content again keeps the older backup
    save_with_backup(&p, "two").unwrap();
    assert_eq!(fs::read_to_string(bak_path(&p)).unwrap(), "one");
    // no temp files left behind
    let leftovers = fs::read_dir(&d).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".tmp")).count();
    assert_eq!(leftovers, 0);
    let _ = fs::remove_dir_all(&d);
  }

  #[test]
  fn failed_write_leaves_original_intact() {
    let d = temp_dir("fail");
    let p = d.join("a.cuerider");
    save_with_backup(&p, "good").unwrap();
    // target is a directory now: rename fails, original file elsewhere untouched
    let bad = d.join("dir.cuerider");
    fs::create_dir_all(bad.join("x")).unwrap();
    assert!(atomic_write(&bad, b"data").is_err());
    assert_eq!(fs::read_to_string(&p).unwrap(), "good");
    let _ = fs::remove_dir_all(&d);
  }

  #[test]
  fn prune_keeps_newest() {
    let d = temp_dir("prune");
    for i in 0..5 {
      fs::write(d.join(format!("2026010{i}-000000 s.cuerider")), "x").unwrap();
    }
    fs::write(d.join("other.txt"), "x").unwrap();
    prune(&d, 2);
    let mut left: Vec<String> = fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    left.sort();
    assert_eq!(left, vec!["20260103-000000 s.cuerider", "20260104-000000 s.cuerider", "other.txt"]);
    let _ = fs::remove_dir_all(&d);
  }

  #[test]
  fn safe_names() {
    assert_eq!(safe_name("GR 12:00 / news?"), "GR 12_00 _ news_");
    assert_eq!(safe_name("..."), "show");
  }
}
