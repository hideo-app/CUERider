//! Signing in to sites (Instagram, TikTok, YouTube…) inside CueRider, for yt-dlp.
//!
//! Browsers on Windows keep their cookies locked and encrypted for themselves (Chrome, Edge),
//! so yt-dlp often cannot use them. Instead the operator signs in once in a CueRider window
//! with a profile of its own (`web-login`, apart from the app's own pages); before a download
//! its cookies are written as a cookies.txt that yt-dlp reads.
//!
//! The window shows outside sites: it is left out of every capability (capabilities/*.json
//! list only "main" and "output"), so its pages cannot call the app's commands.

use std::fs;
use std::path::PathBuf;

use serde::Serialize;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

const LABEL: &str = "web-login";

/// the sign-in window's own browser profile
fn profile_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
  Ok(app.path().app_local_data_dir().map_err(|e| e.to_string())?.join("web-login"))
}

/// the cookies.txt handed to yt-dlp
fn cookie_file(app: &tauri::AppHandle) -> Result<PathBuf, String> {
  Ok(app.path().app_local_data_dir().map_err(|e| e.to_string())?.join("web-login-cookies.txt"))
}

fn builder<'a>(app: &'a tauri::AppHandle, url: &str) -> Result<WebviewWindowBuilder<'a, tauri::Wry, tauri::AppHandle>, String> {
  let url = url.parse().map_err(|e| format!("{url}: {e}"))?;
  Ok(WebviewWindowBuilder::new(app, LABEL, WebviewUrl::External(url)).data_directory(profile_dir(app)?))
}

/// opens the sign-in window on a site (or brings it forward, on that site)
#[tauri::command]
pub async fn web_login_open(app: tauri::AppHandle, url: String, title: String) -> Result<(), String> {
  let u = url.trim();
  if !(u.starts_with("https://") || u.starts_with("http://")) {
    return Err("not a web address".into());
  }
  if let Some(w) = app.get_webview_window(LABEL) {
    no_tracking_prevention(&w);
    w.navigate(u.parse().map_err(|e| format!("{u}: {e}"))?).map_err(|e| e.to_string())?;
    let _ = w.show();
    let _ = w.set_focus();
    return Ok(());
  }
  // opened empty: tracking prevention goes off before the site loads
  let w = builder(&app, "about:blank")?.title(title).inner_size(1000.0, 800.0).build().map_err(|e| e.to_string())?;
  no_tracking_prevention(&w);
  w.navigate(u.parse().map_err(|e| format!("{u}: {e}"))?).map_err(|e| e.to_string())?;
  Ok(())
}

/// WebView2's tracking prevention treats Meta's own CDN (static.cdninstagram.com) as a
/// tracker and blocks its storage: Instagram's cookie banner then fails and its buttons do
/// nothing. This window only signs in to the sites the operator chose, in a profile of its own
#[cfg(windows)]
fn no_tracking_prevention(w: &tauri::WebviewWindow) {
  use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2Profile3, ICoreWebView2_13, COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_NONE};
  use windows::core::Interface;
  let _ = w.with_webview(|wv| unsafe {
    let Ok(core) = wv.controller().CoreWebView2() else { return };
    let Ok(core13) = core.cast::<ICoreWebView2_13>() else { return };
    let Ok(profile) = core13.Profile() else { return };
    if let Ok(p3) = profile.cast::<ICoreWebView2Profile3>() {
      let _ = p3.SetPreferredTrackingPreventionLevel(COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_NONE);
    }
  });
}

#[cfg(not(windows))]
fn no_tracking_prevention(_: &tauri::WebviewWindow) {}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Exported {
  path: String,
  /// cookies written (0: nobody signed in yet)
  count: usize,
  /// sites with an account signed in (see `signed_in`)
  signed_in: Vec<&'static str>,
}

/// the sign-in profile's cookies (a hidden window reads them when the sign-in window is
/// closed); none when nobody ever opened it
async fn read_cookies(app: &tauri::AppHandle) -> Result<Vec<tauri::webview::Cookie<'static>>, String> {
  let (win, temporary) = match app.get_webview_window(LABEL) {
    Some(w) => (w, false),
    None if !profile_dir(app)?.exists() => return Ok(Vec::new()),
    None => (builder(app, "about:blank")?.visible(false).build().map_err(|e| e.to_string())?, true),
  };
  // WebView2 deadlocks when cookies are read on the thread that handles the command
  let w = win.clone();
  let cookies = tauri::async_runtime::spawn_blocking(move || w.cookies()).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string());
  if temporary {
    let _ = win.destroy();
  }
  cookies
}

/// the sites an account is signed in to, by their session cookies
fn signed_in(cookies: &[tauri::webview::Cookie<'static>]) -> Vec<&'static str> {
  let on = |site: &str, names: &[&str]| {
    cookies.iter().any(|c| {
      let d = c.domain().unwrap_or("").trim_start_matches('.');
      (d == site || d.ends_with(&format!(".{site}"))) && names.contains(&c.name()) && !c.value().is_empty()
    })
  };
  let mut out = Vec::new();
  if on("instagram.com", &["sessionid"]) {
    out.push("instagram");
  }
  if on("tiktok.com", &["sessionid", "sid_tt"]) {
    out.push("tiktok");
  }
  if on("youtube.com", &["LOGIN_INFO"]) || on("google.com", &["SAPISID", "__Secure-3PSID"]) {
    out.push("youtube");
  }
  out
}

/// which sites the sign-in window is signed in to (the File settings show it)
#[tauri::command]
pub async fn web_login_status(app: tauri::AppHandle) -> Result<Vec<&'static str>, String> {
  Ok(signed_in(&read_cookies(&app).await?))
}

/// the sign-in profile's cookies as a cookies.txt for yt-dlp
#[tauri::command]
pub async fn web_login_export(app: tauri::AppHandle) -> Result<Exported, String> {
  let cookies = read_cookies(&app).await?;
  let text = netscape(&cookies);
  let path = cookie_file(&app)?;
  if let Some(dir) = path.parent() {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
  }
  fs::write(&path, &text.0).map_err(|e| e.to_string())?;
  Ok(Exported { path: path.to_string_lossy().into_owned(), count: text.1, signed_in: signed_in(&cookies) })
}

/// signs out of every site: the profile and the cookies.txt are removed
#[tauri::command]
pub async fn web_login_clear(app: tauri::AppHandle) -> Result<(), String> {
  if let Some(w) = app.get_webview_window(LABEL) {
    let _ = w.destroy();
    // the browser lets go of its files a moment after the window goes
    std::thread::sleep(std::time::Duration::from_millis(400));
  }
  let _ = fs::remove_file(cookie_file(&app)?);
  let dir = profile_dir(&app)?;
  if dir.exists() {
    fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
  }
  Ok(())
}

/// cookies in the Netscape format yt-dlp reads (`--cookies`): text, number written
fn netscape(cookies: &[tauri::webview::Cookie<'static>]) -> (String, usize) {
  let mut out = String::from("# Netscape HTTP Cookie File\n# written by CueRider from its sign-in window\n\n");
  let mut n = 0;
  for c in cookies {
    let Some(domain) = c.domain().filter(|d| !d.is_empty()) else { continue };
    // tabs or line breaks would break the format
    if [c.name(), c.value(), domain].iter().any(|s| s.contains(['\t', '\n', '\r'])) {
      continue;
    }
    // the cookie crate drops the leading dot, so host and domain cookies look alike: both are
    // written for the site and its subdomains (www., i. …), which is what yt-dlp needs
    let domain = format!(".{}", domain.trim_start_matches('.'));
    let expires = c.expires_datetime().map(|t| t.unix_timestamp().max(0)).unwrap_or(0);
    let prefix = if c.http_only().unwrap_or(false) { "#HttpOnly_" } else { "" };
    out.push_str(&format!(
      "{prefix}{domain}\tTRUE\t{}\t{}\t{expires}\t{}\t{}\n",
      c.path().unwrap_or("/"),
      if c.secure().unwrap_or(false) { "TRUE" } else { "FALSE" },
      c.name(),
      c.value()
    ));
    n += 1;
  }
  (out, n)
}

#[cfg(test)]
mod tests {
  use super::*;
  use tauri::webview::Cookie;

  #[test]
  fn writes_the_netscape_format() {
    let mut a = Cookie::new("sessionid", "abc");
    a.set_domain(".instagram.com");
    a.set_path("/");
    a.set_secure(true);
    a.set_http_only(true);
    let mut b = Cookie::new("csrftoken", "x");
    b.set_domain("www.instagram.com");
    let no_domain = Cookie::new("lost", "1");
    let (text, n) = netscape(&[a, b, no_domain]);
    assert_eq!(n, 2);
    assert!(text.starts_with("# Netscape HTTP Cookie File"));
    assert!(text.contains("#HttpOnly_.instagram.com\tTRUE\t/\tTRUE\t0\tsessionid\tabc\n"));
    assert!(text.contains(".www.instagram.com\tTRUE\t/\tFALSE\t0\tcsrftoken\tx\n"));
  }

  #[test]
  fn tells_signed_in_sites_by_their_session_cookies() {
    let c = |name: &'static str, value: &'static str, domain: &'static str| {
      let mut k = Cookie::new(name, value);
      k.set_domain(domain);
      k
    };
    // before signing in Instagram only has anonymous cookies
    assert!(signed_in(&[c("csrftoken", "x", ".instagram.com"), c("mid", "y", ".instagram.com")]).is_empty());
    assert_eq!(signed_in(&[c("sessionid", "1%3Aabc", ".instagram.com")]), vec!["instagram"]);
    assert_eq!(signed_in(&[c("sid_tt", "z", "www.tiktok.com"), c("SAPISID", "s", ".google.com")]), vec!["tiktok", "youtube"]);
    // an emptied cookie (signed out) or a look-alike domain does not count
    assert!(signed_in(&[c("sessionid", "", ".instagram.com"), c("sessionid", "v", "notinstagram.com")]).is_empty());
  }
}
