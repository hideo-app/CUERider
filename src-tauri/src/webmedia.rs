//! Media from web pages (YouTube, Instagram, TikTok… whatever yt-dlp reads), downloaded with
//! the operator's own yt-dlp (never bundled) into a cache folder. A cue keeps the page's link:
//! files no open show has used for a number of days are removed and downloaded again when a
//! show needs them. Content that disappears from the site (stories) is kept until removed by
//! hand: it could not be downloaded again.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager};

const INDEX: &str = "index.json";
/// half-downloaded files left by a crash or a cancel
const PART_MAX_AGE: u64 = 24 * 3600;

#[derive(Default)]
pub struct WebMediaState {
  /// running downloads by job id (for cancel)
  jobs: Mutex<HashMap<String, Arc<Mutex<Option<Child>>>>>,
  /// one writer of index.json at a time
  index_lock: Mutex<()>,
}

fn now() -> u64 {
  SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ---------- tools ----------

#[cfg(windows)]
fn hide_console(cmd: &mut Command) {
  use std::os::windows::process::CommandExt;
  cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
}
#[cfg(not(windows))]
fn hide_console(_: &mut Command) {}

fn exe_names(name: &str) -> Vec<String> {
  if cfg!(windows) {
    vec![format!("{name}.exe"), name.to_string()]
  } else {
    vec![name.to_string()]
  }
}

/// `name` on the PATH, or where winget puts its links (the PATH this process got may be
/// older than the install)
fn find_tool(name: &str) -> Option<PathBuf> {
  let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
  if let Some(local) = std::env::var_os("LOCALAPPDATA") {
    dirs.push(PathBuf::from(local).join("Microsoft").join("WinGet").join("Links"));
  }
  if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
    dirs.push(PathBuf::from(&home).join("scoop").join("shims"));
  }
  for d in dirs {
    for n in exe_names(name) {
      let p = d.join(&n);
      if p.is_file() {
        return Some(p);
      }
    }
  }
  None
}

/// the path the operator gave (if it exists), else found on this computer
fn resolve_tool(given: &str, name: &str) -> Option<PathBuf> {
  let given = given.trim();
  if !given.is_empty() {
    let p = PathBuf::from(given);
    return p.is_file().then_some(p);
  }
  find_tool(name)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tools {
  /// '' = not found
  ytdlp: String,
  ytdlp_version: String,
  ffmpeg: String,
}

#[tauri::command]
pub async fn webmedia_tools(ytdlp: String, ffmpeg: String) -> Tools {
  tauri::async_runtime::spawn_blocking(move || {
    let y = resolve_tool(&ytdlp, "yt-dlp");
    let version = y
      .as_ref()
      .and_then(|p| {
        let mut cmd = Command::new(p);
        cmd.arg("--version").stdin(Stdio::null());
        hide_console(&mut cmd);
        cmd.output().ok()
      })
      .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
      .unwrap_or_default();
    let s = |p: Option<PathBuf>| p.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    Tools { ytdlp: s(y), ytdlp_version: version, ffmpeg: s(resolve_tool(&ffmpeg, "ffmpeg")) }
  })
  .await
  .unwrap_or(Tools { ytdlp: String::new(), ytdlp_version: String::new(), ffmpeg: String::new() })
}

// ---------- cache folder and its index ----------

fn cache_dir(app: &tauri::AppHandle, given: &str) -> Result<PathBuf, String> {
  if !given.trim().is_empty() {
    return Ok(PathBuf::from(given.trim()));
  }
  Ok(app.path().app_data_dir().map_err(|e| e.to_string())?.join("web-media"))
}

#[tauri::command]
pub fn webmedia_default_dir(app: tauri::AppHandle) -> Result<String, String> {
  cache_dir(&app, "").map(|p| p.to_string_lossy().into_owned())
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Entry {
  /// unix seconds
  last_used: u64,
  #[serde(default)]
  url: String,
  /// cannot be downloaded again (stories): never removed by the expiry
  #[serde(default)]
  pinned: bool,
}

type Index = HashMap<String, Entry>;

/// index key of a file in the cache: its path below the folder, '/' separated, lower case
fn key_of(dir: &Path, file: &Path) -> Option<String> {
  // compared as text, case-insensitive (Windows paths; the same folder written another way)
  let norm = |p: &Path| p.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_lowercase();
  let (d, f) = (norm(dir), norm(file));
  let rel = f.strip_prefix(&d)?.strip_prefix('/')?;
  (!rel.is_empty()).then(|| rel.to_string())
}

fn read_index(dir: &Path) -> Index {
  fs::read_to_string(dir.join(INDEX)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn write_index(dir: &Path, idx: &Index) {
  let _ = fs::create_dir_all(dir);
  let tmp = dir.join("index.json.tmp");
  if let Ok(json) = serde_json::to_string_pretty(idx) {
    if fs::write(&tmp, json).is_ok() {
      let _ = fs::rename(&tmp, dir.join(INDEX));
    }
  }
}

/// files of the cache: (path, key, size, modified), index and temp files left out
fn cache_files(dir: &Path) -> Vec<(PathBuf, String, u64, u64)> {
  let mut out = Vec::new();
  let mut stack = vec![(dir.to_path_buf(), 0)];
  while let Some((d, depth)) = stack.pop() {
    let Ok(rd) = fs::read_dir(&d) else { continue };
    for e in rd.flatten() {
      let Ok(ft) = e.file_type() else { continue };
      let p = e.path();
      if ft.is_dir() {
        if depth < 2 {
          stack.push((p, depth + 1));
        }
        continue;
      }
      let name = e.file_name().to_string_lossy().to_lowercase();
      if depth == 0 && (name == INDEX || name == "index.json.tmp") {
        continue;
      }
      let Some(k) = key_of(dir, &p) else { continue };
      let meta = e.metadata().ok();
      let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
      let modified = meta.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
      out.push((p, k, size, modified));
    }
  }
  out
}

/// a download in progress or left behind (yt-dlp: name.part, name.f137.mp4.part, name.temp.mp4, …)
fn is_temp(key: &str) -> bool {
  key.ends_with(".part") || key.ends_with(".ytdl") || key.contains(".part-frag") || key.contains(".temp.")
}

/// keys to remove: not kept by the open show, not pinned, unused for more than `days` (0 = never)
fn expired(idx: &Index, now: u64, days: u32, keep: &HashSet<String>) -> Vec<String> {
  if days == 0 {
    return Vec::new();
  }
  let max = days as u64 * 86400;
  let mut v: Vec<String> = idx.iter().filter(|(k, e)| !e.pinned && !keep.contains(*k) && now.saturating_sub(e.last_used) > max).map(|(k, _)| k.clone()).collect();
  v.sort();
  v
}

fn keys_of(dir: &Path, paths: &[String]) -> HashSet<String> {
  paths.iter().filter_map(|p| key_of(dir, Path::new(p))).collect()
}

/// marks the files as used now (the show they are in is open)
#[tauri::command]
pub fn webmedia_touch(app: tauri::AppHandle, state: tauri::State<'_, WebMediaState>, dir: String, paths: Vec<String>) -> Result<(), String> {
  let dir = cache_dir(&app, &dir)?;
  let keys = keys_of(&dir, &paths);
  if keys.is_empty() {
    return Ok(());
  }
  let _g = state.index_lock.lock().map_err(|e| e.to_string())?;
  let mut idx = read_index(&dir);
  let t = now();
  let mut changed = false;
  for k in keys {
    if !dir.join(&k).is_file() {
      continue;
    }
    let e = idx.entry(k).or_insert(Entry { last_used: 0, url: String::new(), pinned: false });
    // once an hour is enough
    if t.saturating_sub(e.last_used) > 3600 {
      e.last_used = t;
      changed = true;
    }
  }
  if changed {
    write_index(&dir, &idx);
  }
  Ok(())
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CacheInfo {
  dir: String,
  files: usize,
  bytes: u64,
  /// files that cannot be downloaded again (stories)
  pinned: usize,
  removed: usize,
  freed: u64,
}

fn info_of(dir: &Path, idx: &Index) -> CacheInfo {
  let files: Vec<_> = cache_files(dir).into_iter().filter(|f| !is_temp(&f.1)).collect();
  CacheInfo {
    dir: dir.to_string_lossy().into_owned(),
    files: files.len(),
    bytes: files.iter().map(|f| f.2).sum(),
    pinned: files.iter().filter(|f| idx.get(&f.1).is_some_and(|e| e.pinned)).count(),
    ..Default::default()
  }
}

#[tauri::command]
pub fn webmedia_info(app: tauri::AppHandle, dir: String) -> Result<CacheInfo, String> {
  let dir = cache_dir(&app, &dir)?;
  Ok(info_of(&dir, &read_index(&dir)))
}

/// removes what nobody used for `days` days (`all`: everything but `keep`, pinned files too)
fn cleanup(dir: &Path, days: u32, keep: &HashSet<String>, all: bool, running: bool) -> (usize, u64) {
  let mut idx = read_index(dir);
  let t = now();
  let files = cache_files(dir);
  let present: HashSet<String> = files.iter().map(|f| f.1.clone()).collect();
  // files the index does not know (copied in by hand, an older version) start their clock now
  for (_, k, _, _) in &files {
    if !is_temp(k) {
      idx.entry(k.clone()).or_insert(Entry { last_used: t, url: String::new(), pinned: false });
    }
  }
  idx.retain(|k, _| present.contains(k));
  let doomed: HashSet<String> = if all { idx.iter().filter(|(k, _)| !keep.contains(*k)).map(|(k, _)| k.clone()).collect() } else { expired(&idx, t, days, keep).into_iter().collect() };
  let (mut removed, mut freed) = (0, 0);
  for (p, k, size, modified) in &files {
    // temp files: only when no download can be writing them
    let stale_temp = is_temp(k) && !running && (all || t.saturating_sub(*modified) > PART_MAX_AGE);
    if (doomed.contains(k) || stale_temp) && fs::remove_file(p).is_ok() {
      idx.remove(k);
      if !is_temp(k) {
        removed += 1;
        freed += size;
      }
    }
  }
  // empty site folders
  if let Ok(rd) = fs::read_dir(dir) {
    for e in rd.flatten() {
      if e.file_type().is_ok_and(|t| t.is_dir()) {
        let _ = fs::remove_dir(e.path()); // fails when not empty
      }
    }
  }
  write_index(dir, &idx);
  (removed, freed)
}

#[tauri::command]
pub async fn webmedia_cleanup(app: tauri::AppHandle, dir: String, days: u32, keep: Vec<String>, all: bool) -> Result<CacheInfo, String> {
  let dir = cache_dir(&app, &dir)?;
  tauri::async_runtime::spawn_blocking(move || {
    let state = app.state::<WebMediaState>();
    let running = state.jobs.lock().map(|j| !j.is_empty()).unwrap_or(true);
    let _g = state.index_lock.lock().map_err(|e| e.to_string())?;
    let keep = keys_of(&dir, &keep);
    let (removed, freed) = if dir.is_dir() { cleanup(&dir, days, &keep, all, running) } else { (0, 0) };
    let mut info = info_of(&dir, &read_index(&dir));
    info.removed = removed;
    info.freed = freed;
    Ok(info)
  })
  .await
  .map_err(|e| e.to_string())?
}

/// a file already in the cache for this site / id / kind (no network)
#[tauri::command]
pub fn webmedia_lookup(app: tauri::AppHandle, dir: String, site: String, id: String, kind: String, tag: Option<String>) -> Result<Option<String>, String> {
  let dir = cache_dir(&app, &dir)?;
  let prefix = format!("{}.{}{}.", sanitize(&id), kind_tag(&kind), opts_suffix(tag.as_deref().unwrap_or(""))).to_lowercase();
  let Ok(rd) = fs::read_dir(dir.join(sanitize(&site))) else { return Ok(None) };
  for e in rd.flatten() {
    let name = e.file_name().to_string_lossy().to_lowercase();
    if name.starts_with(&prefix) && !is_temp(&name) && e.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
      return Ok(Some(e.path().to_string_lossy().into_owned()));
    }
  }
  Ok(None)
}

/// like yt-dlp --windows-filenames for the parts we put in paths
fn sanitize(s: &str) -> String {
  s.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).collect::<String>().trim_end_matches(['.', ' ']).to_string()
}

/// the options of a download in its file name: "-s30-150_k" ('' = none); only safe characters
fn opts_suffix(tag: &str) -> String {
  let t: String = tag.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).take(60).collect();
  if t.is_empty() {
    t
  } else {
    format!("-{t}")
  }
}

fn kind_tag(kind: &str) -> &'static str {
  if kind == "video" {
    "v"
  } else {
    "a"
  }
}

// ---------- download ----------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadReq {
  job: String,
  url: String,
  /// 'audio' | 'video'
  kind: String,
  ytdlp: String,
  ffmpeg: String,
  dir: String,
  /// '' = none, 'file:<cookies.txt>' (one picked by the operator, or CueRider's own sign-in)
  cookies: String,
  /// video: highest picture height wanted (0 = best)
  max_height: u32,
  /// yt-dlp's version ("2025.11.12"; '' = not known)
  #[serde(default)]
  ytdlp_version: String,
  /// this download's own options (the import dialog)
  #[serde(default)]
  opts: Opts,
  /// the options in the file name (webMedia.ts optsTag)
  #[serde(default)]
  tag: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Opts {
  /// only part of the media, seconds
  from: Option<f64>,
  to: Option<f64>,
  /// cut exactly at those times (re-encodes around the cuts)
  #[serde(default)]
  precise: bool,
  /// replaces the computer's setting (0 = best)
  max_height: Option<u32>,
  /// SponsorBlock: sponsors, self-promotion and non-music parts cut out (YouTube)
  #[serde(default)]
  sponsor_block: bool,
}

/// YouTube wants a JavaScript runtime in yt-dlp: Deno by default. Node.js, when the computer
/// has it, is allowed too (the option exists from yt-dlp 2025.11.12; older ones refuse it)
fn node_runtime(version: &str) -> bool {
  let v = version.trim();
  v.len() >= 10 && v.as_bytes()[..10].iter().enumerate().all(|(i, b)| if i == 4 || i == 7 { *b == b'.' } else { b.is_ascii_digit() }) && v[..10] >= *"2025.11.12"
}

/// seconds as yt-dlp reads them in --download-sections
fn sec(v: f64) -> String {
  let v = (v * 10.0).round() / 10.0;
  if v.fract() == 0.0 {
    format!("{}", v as i64)
  } else {
    format!("{v:.1}")
  }
}

#[derive(Serialize, Deserialize, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Downloaded {
  path: String,
  title: String,
  id: String,
  /// yt-dlp extractor (Youtube, Instagram, TikTok…)
  site: String,
  /// the page's own link (canonical)
  url: String,
  duration: f64,
  has_video: bool,
  /// it will disappear from the site (stories): pinned in the cache
  ephemeral: bool,
}

#[derive(Serialize, Clone)]
struct Progress {
  job: String,
  percent: f64,
}

/// one percentage for the whole download: a video comes in two parts (picture, then sound),
/// each reported from 0 to 100 by yt-dlp; they count by their size
#[derive(Default, Debug)]
struct Overall {
  /// (format id, size) in download order; empty = one part
  parts: Vec<(String, f64)>,
}

impl Overall {
  fn parse(json: &str) -> Self {
    #[derive(Deserialize)]
    struct Part {
      format_id: String,
      filesize: Option<f64>,
      filesize_approx: Option<f64>,
    }
    let parts: Vec<Part> = serde_json::from_str(json).unwrap_or_default();
    let known = parts.iter().all(|p| p.filesize.or(p.filesize_approx).is_some_and(|s| s > 0.0));
    Overall { parts: parts.into_iter().map(|p| (p.format_id, if known { p.filesize.or(p.filesize_approx).unwrap_or(1.0) } else { 1.0 })).collect() }
  }

  /// "  42.0%|137" → percent of the whole download
  fn percent(&self, line: &str) -> Option<f64> {
    let (pct, fmt) = line.split_once('|').unwrap_or((line, ""));
    let pct = pct.trim().trim_end_matches('%').trim().parse::<f64>().ok()?;
    let Some(i) = self.parts.iter().position(|p| p.0 == fmt.trim()) else { return Some(pct) };
    let total: f64 = self.parts.iter().map(|p| p.1).sum();
    let before: f64 = self.parts[..i].iter().map(|p| p.1).sum();
    Some(((before + self.parts[i].1 * pct / 100.0) / total * 100.0).clamp(0.0, 100.0))
  }
}

/// what yt-dlp prints after moving the file to its place (see --print below)
#[derive(Deserialize, Default)]
struct Printed {
  #[serde(default)]
  id: String,
  #[serde(default)]
  title: Option<String>,
  #[serde(default)]
  extractor_key: String,
  #[serde(default)]
  webpage_url: Option<String>,
  #[serde(default)]
  duration: Option<f64>,
  #[serde(default)]
  vcodec: Option<String>,
  #[serde(default)]
  filepath: Option<String>,
}

fn build_args(req: &DownloadReq, dir: &Path, ffmpeg: Option<&Path>) -> Vec<String> {
  let mut a: Vec<String> = [
    "--no-playlist",
    "--no-mtime",
    "--windows-filenames",
    "--newline",
    "--no-colors",
    "--quiet",
    "--progress",
    "--progress-template",
    "download:@@P %(progress._percent_str)s|%(info.format_id)s",
    "--no-simulate",
    // the parts downloaded one after the other (video, then audio) and their sizes
    "--print",
    "before_dl:@@F%(requested_formats.:.{format_id,filesize,filesize_approx})j",
    "--print",
    "after_move:@@J%(.{id,title,extractor_key,webpage_url,duration,vcodec,filepath})j",
  ]
  .iter()
  .map(|s| s.to_string())
  .collect();
  if node_runtime(&req.ytdlp_version) {
    a.extend(["--js-runtimes".into(), "node".into()]);
  }
  a.push("-P".into());
  a.push(dir.to_string_lossy().into_owned());
  a.push("-o".into());
  a.push(format!("%(extractor_key)s/%(id)s.{}{}.%(ext)s", kind_tag(&req.kind), opts_suffix(&req.tag)));
  let o = &req.opts;
  let max_height = o.max_height.unwrap_or(req.max_height);
  let h = if max_height > 0 { format!("res:{max_height},") } else { String::new() };
  if req.kind == "video" {
    // H.264 + AAC first: what Windows plays without extensions
    a.extend(["-S".into(), format!("vcodec:h264,{h}acodec:aac")]);
    if ffmpeg.is_some() {
      a.extend(["-f", "bv*+ba/b", "--merge-output-format", "mp4", "--remux-video", "mp4"].map(String::from));
    } else {
      // no ffmpeg: only files that already hold picture and sound
      a.extend(["-f", "b[ext=mp4]/b"].map(String::from));
    }
  } else if ffmpeg.is_some() {
    a.extend(["-f", "ba[ext=m4a]/ba/b", "-x", "--audio-format", "m4a", "--audio-quality", "0"].map(String::from));
  } else {
    a.extend(["-f", "ba[ext=m4a]/ba[ext=mp3]/b[ext=mp4]/b"].map(String::from));
  }
  if let Some(f) = ffmpeg {
    a.push("--ffmpeg-location".into());
    a.push(f.to_string_lossy().into_owned());
    // these work on the file with ffmpeg
    let from = o.from.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(0.0);
    let to = o.to.filter(|v| v.is_finite() && *v > from);
    if from > 0.0 || to.is_some() {
      a.push("--download-sections".into());
      a.push(format!("*{}-{}", sec(from), to.map(sec).unwrap_or_else(|| "inf".into())));
      if o.precise {
        a.push("--force-keyframes-at-cuts".into());
      }
    }
    if o.sponsor_block {
      a.extend(["--sponsorblock-remove", "sponsor,selfpromo,interaction,music_offtopic"].map(String::from));
    }
  }
  let cookies = req.cookies.trim();
  if let Some(f) = cookies.strip_prefix("file:").filter(|f| !f.is_empty()) {
    a.extend(["--cookies".into(), f.to_string()]);
  }
  a.push("--".into());
  a.push(req.url.trim().to_string());
  a
}

/// the readable part of yt-dlp's complaint
fn error_message(stderr: &str) -> String {
  let lines: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
  let line = lines.iter().rev().find(|l| l.starts_with("ERROR:")).or(lines.last()).copied().unwrap_or("yt-dlp failed");
  let msg = line.trim_start_matches("ERROR:").trim();
  // "[TikTok] 123: …" → "TikTok: …"
  let msg = match (msg.starts_with('['), msg.find("] ")) {
    (true, Some(end)) => {
      let site = &msg[1..end];
      let rest = &msg[end + 2..];
      let rest = rest.split_once(": ").map(|(_, r)| r).unwrap_or(rest);
      format!("{site}: {rest}")
    }
    _ => msg.to_string(),
  };
  // the FAQ links are long and English: the UI explains cookies itself
  msg.split(" See  https://").next().unwrap_or(&msg).split(" See https://").next().unwrap_or(&msg).trim().to_string()
}

/// a file whose sound is HE-AAC gets it re-encoded as AAC-LC, the picture copied as it is.
/// The audio engine (symphonia) decodes only HE-AAC's core: half the rate, no highs (it then
/// plays at the right speed, see audio/source.rs `real_rate`, but dull). Ok(false): nothing to do
fn plain_aac(ffmpeg: &Path, file: &Path) -> Result<bool, String> {
  let mut probe = Command::new(ffmpeg);
  probe.args(["-hide_banner", "-i"]).arg(file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
  hide_console(&mut probe);
  // no output file: ffmpeg describes the input on stderr and stops
  let info = probe.output().map_err(|e| e.to_string())?;
  if !is_he_aac(&String::from_utf8_lossy(&info.stderr)) {
    return Ok(false);
  }
  let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("mp4");
  // "….temp.mp4": a leftover is cleaned up with the cache's other partial files
  let tmp = file.with_extension(format!("temp.{ext}"));
  let mut cmd = Command::new(ffmpeg);
  cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-i"]).arg(file);
  cmd.args(["-map", "0", "-c", "copy", "-c:a", "aac", "-b:a", "256k", "-movflags", "+faststart"]).arg(&tmp);
  cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
  hide_console(&mut cmd);
  let out = cmd.output().map_err(|e| e.to_string())?;
  if !out.status.success() || !tmp.is_file() {
    let _ = fs::remove_file(&tmp);
    return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
  }
  fs::rename(&tmp, file).map_err(|e| e.to_string())?;
  Ok(true)
}

/// ffmpeg's description of a file names an HE-AAC (v1 or v2) audio stream
fn is_he_aac(ffmpeg_info: &str) -> bool {
  ffmpeg_info.lines().any(|l| l.contains("Audio: aac (HE-AAC"))
}

fn is_ephemeral(site: &str, url: &str) -> bool {
  let s = site.to_lowercase();
  let u = url.to_lowercase();
  s.contains("story") || s.contains("stories") || u.contains("/stories/") || u.contains("/story/")
}

#[tauri::command]
pub async fn webmedia_download(app: tauri::AppHandle, req: DownloadReq) -> Result<Downloaded, String> {
  let dir = cache_dir(&app, &req.dir)?;
  let u = req.url.trim().to_lowercase();
  if !(u.starts_with("http://") || u.starts_with("https://")) {
    return Err("not a web address".into());
  }
  let ytdlp = resolve_tool(&req.ytdlp, "yt-dlp").ok_or("yt-dlp not found")?;
  let ffmpeg = resolve_tool(&req.ffmpeg, "ffmpeg");
  fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
  let args = build_args(&req, &dir, ffmpeg.as_deref());

  let mut cmd = Command::new(&ytdlp);
  cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
  // ffmpeg's folder first on the PATH: yt-dlp finds it even when this process started
  // before it was installed (yt-dlp's own needs, like a JavaScript runtime, are its own)
  let mut path: Vec<PathBuf> = ffmpeg.iter().filter_map(|p| p.parent().map(Path::to_path_buf)).collect();
  if let Some(p) = std::env::var_os("PATH") {
    path.extend(std::env::split_paths(&p));
  }
  if let Ok(p) = std::env::join_paths(path) {
    cmd.env("PATH", p);
  }
  cmd.env("PYTHONUTF8", "1");
  hide_console(&mut cmd);
  let mut child = cmd.spawn().map_err(|e| format!("yt-dlp: {e}"))?;
  let stdout = child.stdout.take();
  let stderr = child.stderr.take();
  let slot = Arc::new(Mutex::new(Some(child)));
  let state = app.state::<WebMediaState>();
  state.jobs.lock().map_err(|e| e.to_string())?.insert(req.job.clone(), slot.clone());

  let job = req.job.clone();
  let app2 = app.clone();
  let result = tauri::async_runtime::spawn_blocking(move || {
    let err_reader = std::thread::spawn(move || {
      let mut s = String::new();
      if let Some(mut e) = stderr {
        let _ = e.read_to_string(&mut s);
      }
      s
    });
    let mut printed: Option<Printed> = None;
    let mut overall = Overall::default();
    if let Some(out) = stdout {
      for line in BufReader::new(out).lines().map_while(Result::ok) {
        if let Some(p) = line.strip_prefix("@@P") {
          if let Some(percent) = overall.percent(p) {
            let _ = app2.emit("webmedia-progress", Progress { job: job.clone(), percent });
          }
        } else if let Some(f) = line.strip_prefix("@@F") {
          overall = Overall::parse(f);
        } else if let Some(j) = line.strip_prefix("@@J") {
          printed = serde_json::from_str(j).ok();
        }
      }
    }
    let stderr = err_reader.join().unwrap_or_default();
    let status = slot.lock().ok().and_then(|mut c| c.take()).map(|mut c| c.wait());
    (printed, stderr, status)
  })
  .await
  .map_err(|e| e.to_string());
  state.jobs.lock().map_err(|e| e.to_string())?.remove(&req.job);
  let (printed, stderr, status) = result?;
  let Some(status) = status else { return Err("cancelled".into()) };
  let status = status.map_err(|e| e.to_string())?;
  if !status.success() {
    return Err(error_message(&stderr));
  }
  let p = printed.ok_or_else(|| error_message(&stderr))?;
  let path = p.filepath.filter(|f| Path::new(f).is_file()).ok_or_else(|| error_message(&stderr))?;
  // HE-AAC sound (Instagram, TikTok) becomes plain AAC: the audio engine's decoder has no SBR
  if let Some(ff) = ffmpeg.clone() {
    let p2 = PathBuf::from(&path);
    // failing, the file still plays (only its core: dull): said in the log, not to the operator
    match tauri::async_runtime::spawn_blocking(move || plain_aac(&ff, &p2)).await {
      Ok(Err(e)) => log::warn!("HE-AAC re-encode of {path} failed: {e}"),
      Err(e) => log::warn!("HE-AAC re-encode of {path} failed: {e}"),
      Ok(Ok(_)) => {}
    }
  }
  let url = p.webpage_url.unwrap_or_else(|| req.url.trim().to_string());
  let out = Downloaded {
    title: p.title.unwrap_or_default(),
    id: p.id,
    ephemeral: is_ephemeral(&p.extractor_key, &url) || is_ephemeral("", &req.url),
    site: p.extractor_key,
    url,
    duration: p.duration.unwrap_or(0.0),
    has_video: p.vcodec.as_deref().is_some_and(|v| v != "none"),
    path,
  };
  // the index: used now, pinned when it cannot come back
  if let Ok(_g) = state.index_lock.lock() {
    if let Some(k) = key_of(&dir, Path::new(&out.path)) {
      let mut idx = read_index(&dir);
      let e = idx.entry(k).or_insert(Entry { last_used: 0, url: String::new(), pinned: false });
      e.last_used = now();
      e.url = out.url.clone();
      e.pinned |= out.ephemeral;
      write_index(&dir, &idx);
    }
  }
  Ok(out)
}

#[tauri::command]
pub fn webmedia_cancel(state: tauri::State<'_, WebMediaState>, job: String) {
  let slot = state.jobs.lock().ok().and_then(|j| j.get(&job).cloned());
  if let Some(slot) = slot {
    if let Ok(mut c) = slot.lock() {
      if let Some(mut child) = c.take() {
        // yt-dlp.exe is a launcher with Python (and ffmpeg) below it: the whole tree goes
        #[cfg(windows)]
        {
          let mut tk = Command::new("taskkill");
          tk.args(["/PID", &child.id().to_string(), "/T", "/F"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
          hide_console(&mut tk);
          let _ = tk.status();
        }
        let _ = child.kill();
        let _ = child.wait();
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn entry(last_used: u64, pinned: bool) -> Entry {
    Entry { last_used, url: String::new(), pinned }
  }

  #[test]
  fn expiry_skips_kept_pinned_and_recent_files() {
    let day = 86400;
    let now = 1000 * day;
    let idx: Index = [
      ("youtube/old.a.m4a".to_string(), entry(now - 40 * day, false)),
      ("youtube/recent.a.m4a".to_string(), entry(now - 2 * day, false)),
      ("instagramstory/s.v.mp4".to_string(), entry(now - 400 * day, true)),
      ("tiktok/kept.v.mp4".to_string(), entry(now - 90 * day, false)),
    ]
    .into_iter()
    .collect();
    let keep: HashSet<String> = ["tiktok/kept.v.mp4".to_string()].into_iter().collect();
    assert_eq!(expired(&idx, now, 30, &keep), vec!["youtube/old.a.m4a".to_string()]);
    assert!(expired(&idx, now, 0, &keep).is_empty(), "0 days = never");
  }

  #[test]
  fn keys_are_relative_lower_case_and_slash_separated() {
    let dir = Path::new(r"C:\Data\Web-Media");
    assert_eq!(key_of(dir, Path::new(r"C:\Data\Web-Media\Youtube\AbC.a.m4a")).as_deref(), Some("youtube/abc.a.m4a"));
    assert_eq!(key_of(dir, Path::new(r"c:\data\web-media\TikTok\1.v.mp4")).as_deref(), Some("tiktok/1.v.mp4"));
    assert_eq!(key_of(dir, Path::new(r"D:\Other\x.mp4")), None);
  }

  #[test]
  fn readable_errors() {
    let e = "WARNING: x\nERROR: [TikTok] 6718335390845095173: TikTok is requiring login for access to this content. Use --cookies-from-browser or --cookies for the authentication. See  https://github.com/yt-dlp/yt-dlp/wiki/FAQ for how";
    assert_eq!(error_message(e), "TikTok: TikTok is requiring login for access to this content. Use --cookies-from-browser or --cookies for the authentication.");
    assert_eq!(error_message("ERROR: Unsupported URL: https://x.y"), "Unsupported URL: https://x.y");
  }

  #[test]
  fn one_percentage_across_the_parts() {
    let o = Overall::parse(r#"[{"format_id": "133", "filesize": 300, "filesize_approx": 300}, {"format_id": "140", "filesize": null, "filesize_approx": 100}]"#);
    assert_eq!(o.percent("  50.0%|133"), Some(37.5));
    assert_eq!(o.percent(" 100.0%|133"), Some(75.0));
    assert_eq!(o.percent("  50.0%|140"), Some(87.5));
    // sizes unknown: the parts count the same
    let o = Overall::parse(r#"[{"format_id": "a"}, {"format_id": "b"}]"#);
    assert_eq!(o.percent("50%|b"), Some(75.0));
    // one part (an empty list), or nothing printed yet
    let o = Overall::parse("[]");
    assert_eq!(o.percent(" 42.0%|140"), Some(42.0));
    assert_eq!(Overall::default().percent(" 42.0%"), Some(42.0));
    assert_eq!(o.percent("  N/A|140"), None);
  }

  /// a copy of a real HE-AAC file: `CUERIDER_HEAAC=path cargo test -- --ignored he_aac_becomes`
  #[test]
  #[ignore]
  fn he_aac_becomes_plain_aac() {
    let Ok(src) = std::env::var("CUERIDER_HEAAC") else { return };
    let Some(ff) = find_tool("ffmpeg") else { return };
    let copy = std::env::temp_dir().join(format!("cuerider-heaac-{}.mp4", std::process::id()));
    fs::copy(&src, &copy).unwrap();
    assert_eq!(plain_aac(&ff, &copy), Ok(true));
    assert_eq!(plain_aac(&ff, &copy), Ok(false), "already plain");
    let _ = fs::remove_file(&copy);
  }

  #[test]
  fn finds_he_aac_in_ffmpeg_info() {
    assert!(is_he_aac("  Stream #0:1[0x2](und): Audio: aac (HE-AAC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 64 kb/s (default)"));
    assert!(is_he_aac("  Stream #0:0: Audio: aac (HE-AACv2) (mp4a / 0x6134706D), 44100 Hz, stereo, fltp"));
    assert!(!is_he_aac("  Stream #0:1: Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 128 kb/s"));
  }

  #[test]
  fn stories_are_ephemeral() {
    assert!(is_ephemeral("InstagramStory", ""));
    assert!(is_ephemeral("Instagram", "https://www.instagram.com/stories/someone/123/"));
    assert!(!is_ephemeral("Youtube", "https://www.youtube.com/watch?v=x"));
  }

  #[test]
  fn arguments_follow_kind_tools_and_cookies() {
    let req = |kind: &str, cookies: &str| DownloadReq {
      job: "j".into(),
      url: "https://www.youtube.com/watch?v=x".into(),
      kind: kind.into(),
      ytdlp: String::new(),
      ffmpeg: String::new(),
      dir: String::new(),
      cookies: cookies.into(),
      max_height: 1080,
      ytdlp_version: String::new(),
      opts: Opts::default(),
      tag: String::new(),
    };
    let dir = Path::new("cache");
    let ff = Path::new("ffmpeg.exe");
    let a = build_args(&req("audio", ""), dir, Some(ff)).join(" ");
    assert!(a.contains("-x --audio-format m4a") && a.contains("%(id)s.a.%(ext)s") && !a.contains("--cookies"));
    let v = build_args(&req("video", "browser:firefox"), dir, Some(ff)).join(" ");
    assert!(v.contains("vcodec:h264,res:1080,acodec:aac") && v.contains("--merge-output-format mp4") && !v.contains("--cookies"), "a browser is never read");
    let plain = build_args(&req("video", "file:C:/c.txt"), dir, None).join(" ");
    assert!(plain.contains("b[ext=mp4]/b") && !plain.contains("--ffmpeg-location") && plain.contains("--cookies C:/c.txt"));
    assert!(plain.ends_with("-- https://www.youtube.com/watch?v=x"));
  }

  #[test]
  fn node_allowed_only_where_yt_dlp_knows_the_option() {
    assert!(node_runtime("2025.11.12") && node_runtime("2026.03.01") && node_runtime("2025.12.08.232920"));
    assert!(!node_runtime("2025.10.22") && !node_runtime("") && !node_runtime("nightly"));
  }

  #[test]
  fn options_reach_yt_dlp_and_the_file_name() {
    let mut req = DownloadReq {
      job: "j".into(),
      url: "https://www.youtube.com/watch?v=x".into(),
      kind: "video".into(),
      ytdlp: String::new(),
      ffmpeg: String::new(),
      dir: String::new(),
      cookies: String::new(),
      max_height: 1080,
      ytdlp_version: String::new(),
      opts: Opts { from: Some(30.0), to: Some(150.5), precise: true, max_height: Some(720), sponsor_block: true },
      tag: "s30-150.5_k_h720_sb".into(),
    };
    let dir = Path::new("cache");
    let ff = Path::new("ffmpeg.exe");
    let a = build_args(&req, dir, Some(ff)).join(" ");
    assert!(a.contains("--download-sections *30-150.5 --force-keyframes-at-cuts"), "{a}");
    assert!(a.contains("--sponsorblock-remove sponsor,selfpromo,interaction,music_offtopic"));
    assert!(a.contains("res:720,") && a.contains("%(id)s.v-s30-150.5_k_h720_sb.%(ext)s"));
    // to the end; best quality
    req.opts = Opts { from: Some(12.0), to: None, precise: false, max_height: Some(0), sponsor_block: false };
    let a = build_args(&req, dir, Some(ff)).join(" ");
    assert!(a.contains("--download-sections *12-inf") && !a.contains("--force-keyframes") && !a.contains("res:"));
    // without ffmpeg they cannot be done: left out
    let a = build_args(&req, dir, None).join(" ");
    assert!(!a.contains("--download-sections"));
    // the tag never brings odd characters into the path
    assert_eq!(opts_suffix("../x y"), "-..xy");
    assert_eq!(opts_suffix(""), "");
  }

  #[test]
  fn cleanup_removes_expired_and_stale_parts_only() {
    let dir = std::env::temp_dir().join(format!("cuerider-webmedia-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("youtube")).unwrap();
    for f in ["old.a.m4a", "new.a.m4a", "kept.a.m4a", "fresh.a.m4a.part"] {
      fs::write(dir.join("youtube").join(f), "x").unwrap();
    }
    let t = now();
    let idx: Index = [
      ("youtube/old.a.m4a".to_string(), entry(t - 60 * 86400, false)),
      ("youtube/new.a.m4a".to_string(), entry(t, false)),
      ("youtube/kept.a.m4a".to_string(), entry(t - 60 * 86400, false)),
      ("youtube/gone.a.m4a".to_string(), entry(t, false)),
    ]
    .into_iter()
    .collect();
    write_index(&dir, &idx);
    let keep: HashSet<String> = ["youtube/kept.a.m4a".to_string()].into_iter().collect();
    let (removed, _) = cleanup(&dir, 30, &keep, false, false);
    assert_eq!(removed, 1);
    assert!(!dir.join("youtube/old.a.m4a").exists());
    assert!(dir.join("youtube/new.a.m4a").exists() && dir.join("youtube/kept.a.m4a").exists());
    assert!(dir.join("youtube/fresh.a.m4a.part").exists(), "a recent part may still be downloading");
    let idx = read_index(&dir);
    assert!(!idx.contains_key("youtube/gone.a.m4a") && !idx.contains_key("youtube/old.a.m4a"));
    // clear all: everything but what the open show uses
    let (removed, _) = cleanup(&dir, 30, &keep, true, false);
    assert_eq!(removed, 1);
    assert!(dir.join("youtube/kept.a.m4a").exists() && !dir.join("youtube/fresh.a.m4a.part").exists());
    let _ = fs::remove_dir_all(&dir);
  }
}
