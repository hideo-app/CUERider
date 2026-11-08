use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{Emitter, Manager};

/// set by the operator window once it can ask "save changes?" (see App.vue):
/// until then (or if the UI failed to load) the close button just closes
#[derive(Default)]
struct CloseGuard(AtomicBool);

#[tauri::command]
fn set_close_guard(on: bool, guard: tauri::State<'_, CloseGuard>) {
  guard.0.store(on, Ordering::Relaxed);
}

/// quit after the operator window has dealt with unsaved changes
#[tauri::command]
fn quit_app(app: tauri::AppHandle) {
  app.exit(0);
}

/// where Vite serves the frontend in development (as `devUrl` in tauri.conf.json)
pub(crate) const DEV_SERVER: &str = "http://127.0.0.1:5175";

/// a helper program started without a console window popping up (Windows)
pub(crate) fn no_window(cmd: &mut std::process::Command) {
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
  }
  #[cfg(not(windows))]
  let _ = cmd;
}

mod audio;
mod media;
mod obs;
mod osc;
mod remote;
mod asrun;
mod loudness;
mod mediafiles;
mod showfile;
#[cfg(windows)]
mod shm;
mod video;
mod perf;
mod webmedia;
mod weblogin;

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
      if let Some(w) = app.get_webview_window("main") {
        auto_grant_media_permission(&w);
      }
      let port = obs::start(app.handle().clone()).unwrap_or(0);
      app.manage(obs::ObsServer { port });
      app.manage(osc::OscState::default());
      app.manage(remote::RemoteState::default());
      app.manage(CloseGuard::default());
      app.manage(webmedia::WebMediaState::default());
      // virtual audio devices: a bus can play into a web output's pages or the OBS plugin
      audio::set_virtual_devices(Box::new(|id: &str| -> Option<audio::VirtualSink> {
        if let Some(out) = id.strip_prefix("web:") {
          return Some(obs::web_audio_sink(out));
        }
        // an audio bus into the CueRider DAW plugin (REAPER…)
        #[cfg(windows)]
        if let Some(bus) = id.strip_prefix("daw:") {
          let ring = video::obs_share::AudioRing::create_named(&video::obs_share::daw_audio_name(bus)).map_err(|e| log::warn!("DAW audio {bus}: {e}")).ok()?;
          return Some(Box::new(move |s: &[f32]| ring.write(s)));
        }
        #[cfg(windows)]
        if let Some(bus) = id.strip_prefix("obs:") {
          let ring = video::obs_share::AudioRing::create(bus).map_err(|e| log::warn!("OBS audio {bus}: {e}")).ok()?;
          return Some(Box::new(move |s: &[f32]| ring.write(s)));
        }
        None
      }));
      let engine = audio::AudioEngine::start(app.handle().clone());
      app.manage(video::VideoOutput::start(app.handle().clone(), engine.clone()));
      app.manage(engine);
      Ok(())
    })
    .on_window_event(|window, event| {
      if window.label() != "main" {
        return;
      }
      match event {
        // let the operator window ask about unsaved changes; it calls quit_app
        tauri::WindowEvent::CloseRequested { api, .. } => {
          if window.state::<CloseGuard>().0.load(Ordering::Relaxed) {
            api.prevent_close();
            let _ = window.emit("main-close-requested", ());
          }
        }
        // the native output window lives on its own thread: closing the main window
        // quits the app, output included
        tauri::WindowEvent::Destroyed => window.app_handle().exit(0),
        _ => {}
      }
    })
    .invoke_handler(tauri::generate_handler![
      set_close_guard,
      quit_app,
      obs::obs_server_port,
      media::waveform_peaks,
      media::media_channels,
      media::files_exist,
      osc::osc_start,
      osc::osc_stop,
      osc::osc_status,
      osc::osc_reply,
      osc::osc_subscribe,
      osc::osc_broadcast,
      osc::net_osc,
      osc::net_http,
      osc::net_udp,
      remote::remote_configure,
      remote::remote_status,
      remote::remote_send,
      remote::remote_addresses,
      remote::remote_qr,
      showfile::save_show,
      showfile::show_backup_of,
      showfile::autosave_write,
      showfile::autosave_read,
      showfile::snapshot_write,
      showfile::open_backup_folder,
      mediafiles::find_files,
      mediafiles::copy_media,
      mediafiles::open_folder,
      mediafiles::open_web_link,
      webmedia::webmedia_tools,
      webmedia::webmedia_default_dir,
      webmedia::webmedia_touch,
      webmedia::webmedia_info,
      webmedia::webmedia_cleanup,
      webmedia::webmedia_lookup,
      webmedia::webmedia_download,
      weblogin::web_login_open,
      weblogin::web_login_export,
      weblogin::web_login_discard,
      weblogin::web_login_status,
      weblogin::web_login_clear,
      webmedia::webmedia_cancel,
      asrun::asrun_append,
      asrun::asrun_read,
      asrun::asrun_days,
      asrun::asrun_folder,
      loudness::measure_loudness,
      audio::audio_devices,
      audio::audio_configure,
      audio::audio_status,
      audio::audio_prepare,
      audio::audio_play,
      audio::audio_control,
      audio::audio_volume,
      audio::audio_reset,
      audio::audio_voices,
      audio::audio_play_input,
      audio::audio_inputs_status,
      audio::ltc_listen,
      audio::audio_fx_set,
      audio::audio_fx_fade,
      audio::audio_prepare_inputs,
      audio::audio_fx_meters,
      audio::fx_scan,
      audio::fx_gui,
      audio::fx_plugin_presets,
      audio::fx_load_preset,
      audio::fx_release,
      audio::fx_info,
      audio::fx_host_included,
      audio::audio_play_ltc,
      video::video_post,
      video::video_thumbnail,
      video::video_show,
      video::video_hide,
      video::video_configure,
      perf::perf_stats,
      video::video_ndi_runtime,
      video::obs_plugin::obs_plugin_status,
      video::obs_plugin::daw_index,
      video::obs_plugin::daw_plugin_status,
      video::obs_plugin::daw_plugin_install,
      video::obs_plugin::obs_plugin_install,
      video::video_screens,
      video::video_options,
      video::video_hardware
    ])
    .run(tauri::generate_context!())
    .expect("error while building tauri application");
}
