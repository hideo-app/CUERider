use tauri::Manager;

mod media;
mod obs;
mod osc;

/// WebView2 hides audio output device names until the page is granted microphone
/// access. CueRider only needs the names (to pick the output), so grant it silently
/// instead of showing a permission prompt.
#[cfg(windows)]
fn auto_grant_media_permission(window: &tauri::WebviewWindow) {
  use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_PERMISSION_KIND, COREWEBVIEW2_PERMISSION_KIND_MICROPHONE, COREWEBVIEW2_PERMISSION_KIND_MIDI_SYSTEM_EXCLUSIVE_MESSAGES,
    COREWEBVIEW2_PERMISSION_STATE_ALLOW,
  };
  use webview2_com::PermissionRequestedEventHandler;

  let _ = window.with_webview(|wv| unsafe {
    let Ok(core) = wv.controller().CoreWebView2() else { return };
    let handler = PermissionRequestedEventHandler::create(Box::new(|_, args| {
      if let Some(args) = args {
        let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
        args.PermissionKind(&mut kind)?;
        // microphone: only to read output device names · MIDI: controller triggers
        if kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE || kind == COREWEBVIEW2_PERMISSION_KIND_MIDI_SYSTEM_EXCLUSIVE_MESSAGES {
          args.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW)?;
        }
      }
      Ok(())
    }));
    let mut token = 0i64;
    let _ = core.add_PermissionRequested(&handler, &mut token);
  });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
  tauri::Builder::default()
    .plugin(tauri_plugin_dialog::init())
    .plugin(tauri_plugin_fs::init())
    .setup(|app| {
      if cfg!(debug_assertions) {
        app.handle().plugin(
          tauri_plugin_log::Builder::default()
            .level(log::LevelFilter::Info)
            .build(),
        )?;
      }
      #[cfg(windows)]
      for label in ["main", "output"] {
        if let Some(w) = app.get_webview_window(label) {
          auto_grant_media_permission(&w);
        }
      }
      let port = obs::start(app.handle().clone()).unwrap_or(0);
      app.manage(obs::ObsServer { port });
      app.manage(osc::OscState::default());
      Ok(())
    })
    // the output window only hides when closed (it is reused), so it would keep the
    // process alive with no visible window: closing the main window quits the app
    .on_window_event(|window, event| {
      if window.label() == "main" && matches!(event, tauri::WindowEvent::Destroyed) {
        window.app_handle().exit(0);
      }
    })
    .invoke_handler(tauri::generate_handler![
      obs::obs_server_port,
      media::waveform_peaks,
      media::files_exist,
      osc::osc_start,
      osc::osc_stop,
      osc::osc_status,
      osc::osc_reply,
      osc::osc_subscribe,
      osc::osc_broadcast,
      osc::net_osc,
      osc::net_http
    ])
    .run(tauri::generate_context!())
    .expect("error while building tauri application");
}
