use std::path::PathBuf;
use std::process::Command;

fn main() {
  build_obs_plugin();
  tauri_build::build()
}

/// The OBS plugin (../obs-plugin) is built here and shipped inside the app, which installs
/// it into OBS from Settings. Without it (not Windows, build failed) the app still builds
/// and says the plugin is not included.
fn build_obs_plugin() {
  let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("cuerider-obs.dll");
  let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
  let plugin = manifest.join("..").join("obs-plugin");
  println!("cargo:rerun-if-changed={}", plugin.join("src").display());
  println!("cargo:rerun-if-changed={}", plugin.join("Cargo.toml").display());
  let empty = || {
    let _ = std::fs::write(&out, []);
  };
  if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") || !plugin.join("Cargo.toml").exists() {
    return empty();
  }
  let target_dir = manifest.join("target").join("obs-plugin");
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
  let built = target_dir.join("release").join("cuerider_obs.dll");
  match status {
    Ok(s) if s.success() && built.exists() => {
      if std::fs::copy(&built, &out).is_err() {
        empty();
      }
    }
    _ => {
      println!("cargo:warning=OBS plugin not built: the app will not include it");
      empty();
    }
  }
}
