use std::path::PathBuf;
use std::process::Command;

fn main() {
  build_plugin("obs-plugin", "cuerider_obs.dll", "cuerider-obs.dll");
  build_plugin("daw-plugin", "cuerider_clap.dll", "CueRider.clap");
  // the CLAP plugin host: effects run in a process of their own
  build_plugin("fx-host", "cuerider-fxhost.exe", "cuerider-fxhost.exe");
  tauri_build::build()
}

/// The plugins (../obs-plugin for OBS, ../daw-plugin CLAP for REAPER) are built here and
/// shipped inside the app, which installs them from Settings. Without one (not Windows,
/// build failed) the app still builds and says that plugin is not included.
fn build_plugin(dir: &str, built_name: &str, out_name: &str) {
  let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join(out_name);
  let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
  let plugin = manifest.join("..").join(dir);
  println!("cargo:rerun-if-changed={}", plugin.join("src").display());
  println!("cargo:rerun-if-changed={}", plugin.join("Cargo.toml").display());
  // the layouts every plugin shares with the app
  println!("cargo:rerun-if-changed={}", manifest.join("..").join("shm-proto").join("src").display());
  let empty = || {
    let _ = std::fs::write(&out, []);
  };
  if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") || !plugin.join("Cargo.toml").exists() {
    return empty();
  }
  let target_dir = manifest.join("target").join(dir);
  let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
  let status = Command::new(cargo)
    .args(["build", "--release", "--manifest-path"])
    .arg(plugin.join("Cargo.toml"))
    .arg("--target-dir")
    .arg(&target_dir)
    // the outer build's settings are not the plugin's
    .env_remove("CARGO_ENCODED_RUSTFLAGS")
    .env_remove("RUSTFLAGS")
    .env_remove("CARGO_TARGET_DIR")
    .env_remove("CARGO_BUILD_TARGET")
    .env_remove("CARGO_FEATURES")
    .status();
  let built = target_dir.join("release").join(built_name);
  match status {
    Ok(s) if s.success() && built.exists() => {
      if std::fs::copy(&built, &out).is_err() {
        empty();
      }
    }
    _ => {
      println!("cargo:warning={dir} not built: the app will not include it");
      empty();
    }
  }
}
