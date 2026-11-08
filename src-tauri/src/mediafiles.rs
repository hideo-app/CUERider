//! Finding moved media files (relink) and copying a show's media into one folder (collect).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::Emitter;

/// stop walking huge trees (a whole drive) after this many entries
const MAX_ENTRIES: usize = 300_000;
const MAX_DEPTH: usize = 12;
/// candidates kept per file name
const MAX_HITS: usize = 8;

/// file name (lower case) → paths under `root` with that name
pub fn find_by_name(root: &Path, names: &[String]) -> HashMap<String, Vec<String>> {
  let wanted: std::collections::HashSet<String> = names.iter().map(|n| n.to_lowercase()).collect();
  let mut out: HashMap<String, Vec<String>> = HashMap::new();
  let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
  let mut seen = 0usize;
  while let Some((dir, depth)) = stack.pop() {
    let Ok(rd) = fs::read_dir(&dir) else { continue };
    for entry in rd.flatten() {
      seen += 1;
      if seen > MAX_ENTRIES {
        return out;
      }
      let name = entry.file_name().to_string_lossy().into_owned();
      // hidden / system folders ($RECYCLE.BIN, .git, …)
      if name.starts_with('.') || name.starts_with('$') {
        continue;
      }
      let Ok(ft) = entry.file_type() else { continue };
      if ft.is_dir() {
        if depth < MAX_DEPTH {
          stack.push((entry.path(), depth + 1));
        }
      } else if ft.is_file() {
        let key = name.to_lowercase();
        if wanted.contains(&key) {
          let hits = out.entry(key).or_default();
          if hits.len() < MAX_HITS {
            hits.push(entry.path().to_string_lossy().into_owned());
          }
        }
      }
    }
  }
  out
}

#[tauri::command]
pub async fn find_files(root: String, names: Vec<String>) -> Result<HashMap<String, Vec<String>>, String> {
  tauri::async_runtime::spawn_blocking(move || find_by_name(Path::new(&root), &names))
    .await
    .map_err(|e| e.to_string())
}

#[derive(Deserialize)]
pub struct CopyJob {
  from: String,
  to: String,
}

#[derive(Serialize, Clone)]
struct CopyProgress {
  done: usize,
  total: usize,
  file: String,
}

/// copy one file; an existing copy with the same size is kept (collecting again is fast)
fn copy_one(from: &Path, to: &Path) -> std::io::Result<()> {
  let src_len = fs::metadata(from)?.len();
  if let Ok(m) = fs::metadata(to) {
    if m.len() == src_len {
      return Ok(());
    }
  }
  if let Some(dir) = to.parent() {
    fs::create_dir_all(dir)?;
  }
  // via a temp name: an interrupted copy never looks complete
  let tmp = to.with_extension(format!("{}.part", to.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default()));
  let result = fs::copy(from, &tmp).and_then(|_| fs::rename(&tmp, to));
  if result.is_err() {
    let _ = fs::remove_file(&tmp);
  }
  result
}

/// copies the files, reporting progress as "collect-progress" events; returns one error
/// message per job ('' = copied)
#[tauri::command]
pub async fn copy_media(app: tauri::AppHandle, jobs: Vec<CopyJob>) -> Result<Vec<String>, String> {
  tauri::async_runtime::spawn_blocking(move || {
    let total = jobs.len();
    jobs
      .iter()
      .enumerate()
      .map(|(i, j)| {
        let r = copy_one(Path::new(&j.from), Path::new(&j.to));
        let name = Path::new(&j.from).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let _ = app.emit("collect-progress", CopyProgress { done: i + 1, total, file: name });
        r.err().map(|e| e.to_string()).unwrap_or_default()
      })
      .collect()
  })
  .await
  .map_err(|e| e.to_string())
}

/// show a folder in the system file manager
#[tauri::command]
pub fn open_folder(path: String) -> Result<(), String> {
  show_folder(Path::new(&path))
}

/// `dir` opened in the system file manager
pub fn show_folder(dir: &Path) -> Result<(), String> {
  #[cfg(windows)]
  let cmd = "explorer";
  #[cfg(target_os = "macos")]
  let cmd = "open";
  #[cfg(all(unix, not(target_os = "macos")))]
  let cmd = "xdg-open";
  std::process::Command::new(cmd).arg(dir).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// a web page in the default browser (a downloaded cue's source). Only http(s) links, and
/// nothing a command line could read as more than one argument
#[tauri::command]
pub fn open_web_link(url: String) -> Result<(), String> {
  if !is_web_link(&url) {
    return Err("not a web address".into());
  }
  #[cfg(windows)]
  let mut cmd = {
    let mut c = std::process::Command::new("rundll32");
    c.arg("url.dll,FileProtocolHandler");
    c
  };
  #[cfg(target_os = "macos")]
  let mut cmd = std::process::Command::new("open");
  #[cfg(all(unix, not(target_os = "macos")))]
  let mut cmd = std::process::Command::new("xdg-open");
  cmd.arg(&url).spawn().map(|_| ()).map_err(|e| e.to_string())
}

fn is_web_link(url: &str) -> bool {
  let lower = url.to_ascii_lowercase();
  (lower.starts_with("https://") || lower.starts_with("http://")) && url.len() < 4096 && !url.chars().any(|c| c.is_whitespace() || c.is_control() || c == '"')
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn opens_only_web_links() {
    assert!(is_web_link("https://www.instagram.com/reel/DfaJFWJjjoq/"));
    assert!(!is_web_link("file:///C:/Windows/System32/calc.exe"));
    assert!(!is_web_link("https://x.y/\" & calc"));
    assert!(!is_web_link("https://x.y/a b"));
  }

  fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cuerider-media-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
  }

  #[test]
  fn finds_files_by_name_in_subfolders() {
    let d = temp_dir("find");
    fs::create_dir_all(d.join("a/b")).unwrap();
    fs::create_dir_all(d.join(".hidden")).unwrap();
    fs::write(d.join("a/b/Jingle.WAV"), "x").unwrap();
    fs::write(d.join("a/jingle.wav"), "x").unwrap();
    fs::write(d.join(".hidden/jingle.wav"), "x").unwrap();
    fs::write(d.join("other.wav"), "x").unwrap();
    let hits = find_by_name(&d, &["jingle.wav".into(), "missing.wav".into()]);
    assert_eq!(hits.get("jingle.wav").map(|v| v.len()), Some(2));
    assert!(!hits.contains_key("missing.wav"));
    let _ = fs::remove_dir_all(&d);
  }

  #[test]
  fn copies_and_skips_identical_copies() {
    let d = temp_dir("copy");
    fs::write(d.join("src.wav"), "abc").unwrap();
    let to = d.join("out/media/src.wav");
    copy_one(&d.join("src.wav"), &to).unwrap();
    assert_eq!(fs::read_to_string(&to).unwrap(), "abc");
    // same size: kept as is
    fs::write(&to, "xyz").unwrap();
    copy_one(&d.join("src.wav"), &to).unwrap();
    assert_eq!(fs::read_to_string(&to).unwrap(), "xyz");
    // missing source: error, nothing left behind
    assert!(copy_one(&d.join("nope.wav"), &d.join("out/media/nope.wav")).is_err());
    assert!(!d.join("out/media/nope.wav").exists());
    let _ = fs::remove_dir_all(&d);
  }
}
