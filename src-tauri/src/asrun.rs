//! As-run log files: one JSON-lines file per day in the app data folder (asrun/YYYY-MM-DD.jsonl).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use tauri::Manager;

fn dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
  Ok(app.path().app_data_dir().map_err(|e| e.to_string())?.join("asrun"))
}

/** only "YYYY-MM-DD": the day comes from the UI and becomes a file name */
fn valid_day(day: &str) -> bool {
  day.len() == 10 && day.chars().enumerate().all(|(i, c)| if i == 4 || i == 7 { c == '-' } else { c.is_ascii_digit() })
}

pub fn append_line(dir: &Path, day: &str, line: &str) -> std::io::Result<()> {
  fs::create_dir_all(dir)?;
  let mut f = fs::OpenOptions::new().create(true).append(true).open(dir.join(format!("{day}.jsonl")))?;
  // one write per record: a line is never split between two writers
  let mut buf = line.trim_end().replace('\n', " ").into_bytes();
  buf.push(b'\n');
  f.write_all(&buf)?;
  f.flush()
}

#[tauri::command]
pub fn asrun_append(app: tauri::AppHandle, day: String, line: String) -> Result<(), String> {
  if !valid_day(&day) {
    return Err("invalid day".into());
  }
  append_line(&dir(&app)?, &day, &line).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn asrun_read(app: tauri::AppHandle, day: String) -> Result<String, String> {
  if !valid_day(&day) {
    return Err("invalid day".into());
  }
  Ok(fs::read_to_string(dir(&app)?.join(format!("{day}.jsonl"))).unwrap_or_default())
}

/// days with a log, newest first
#[tauri::command]
pub fn asrun_days(app: tauri::AppHandle) -> Result<Vec<String>, String> {
  let Ok(rd) = fs::read_dir(dir(&app)?) else { return Ok(vec![]) };
  let mut days: Vec<String> = rd
    .flatten()
    .filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".jsonl").map(str::to_owned))
    .filter(|d| valid_day(d))
    .collect();
  days.sort_unstable_by(|a, b| b.cmp(a));
  Ok(days)
}

#[tauri::command]
pub fn asrun_folder(app: tauri::AppHandle) -> Result<String, String> {
  let d = dir(&app)?;
  fs::create_dir_all(&d).map_err(|e| e.to_string())?;
  Ok(d.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn days_are_validated() {
    assert!(valid_day("2026-11-06"));
    assert!(!valid_day("../../x.jsonl"));
    assert!(!valid_day("2026-11-6"));
  }

  #[test]
  fn appends_one_line_per_record() {
    let d = std::env::temp_dir().join(format!("cuerider-asrun-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    append_line(&d, "2026-11-06", "{\"a\":1}").unwrap();
    append_line(&d, "2026-11-06", "{\"b\":\n2}\n").unwrap();
    assert_eq!(fs::read_to_string(d.join("2026-11-06.jsonl")).unwrap(), "{\"a\":1}\n{\"b\": 2}\n");
    let _ = fs::remove_dir_all(&d);
  }
}
