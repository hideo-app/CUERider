//! A plugin's own presets (CLAP preset discovery): the providers of its library are asked
//! where their presets are (files, or inside the plugin), each place is read for presets,
//! and those for the plugin are listed. Loading one goes through the plugin's
//! `preset-load` extension (see main.rs, "loadPreset").
//!
//! Runs in a host process of its own (`--presets <file> <plugin id>`), like the scan: a
//! provider that crashes takes only that process down.

use std::cell::RefCell;
use std::ffi::{c_char, c_void, CString};
use std::path::{Path, PathBuf};

use clap_sys::factory::preset_discovery::*;
use clap_sys::universal_plugin_id::clap_universal_plugin_id;
use clap_sys::version::CLAP_VERSION;
use serde_json::{json, Value};

use crate::plugin::{cstr, Library};

/// presets listed at most
const MAX: usize = 3000;

#[derive(Default)]
struct Found {
  filetypes: Vec<String>,
  locations: Vec<(u32, Option<String>, String)>,
}

struct Preset {
  name: String,
  load_key: Option<String>,
  kind: u32,
  location: Option<String>,
  ids: Vec<String>,
  flags: u32,
}

#[derive(Default)]
struct Reading {
  kind: u32,
  location: Option<String>,
  out: Vec<Preset>,
}

thread_local! {
  static READING: RefCell<Reading> = RefCell::new(Reading::default());
}

unsafe extern "C" fn declare_filetype(i: *const clap_preset_discovery_indexer, f: *const clap_preset_discovery_filetype) -> bool {
  let found = &mut *((*i).indexer_data as *mut Found);
  if !f.is_null() {
    let ext = cstr((*f).file_extension);
    found.filetypes.push(ext.trim_start_matches('.').to_lowercase());
  }
  true
}
unsafe extern "C" fn declare_location(i: *const clap_preset_discovery_indexer, l: *const clap_preset_discovery_location) -> bool {
  let found = &mut *((*i).indexer_data as *mut Found);
  if !l.is_null() {
    let loc = if (*l).location.is_null() { None } else { Some(cstr((*l).location)) };
    found.locations.push(((*l).kind, loc, cstr((*l).name)));
  }
  true
}
unsafe extern "C" fn declare_soundpack(_i: *const clap_preset_discovery_indexer, _s: *const clap_preset_discovery_soundpack) -> bool {
  true
}
unsafe extern "C" fn indexer_ext(_i: *const clap_preset_discovery_indexer, _id: *const c_char) -> *const c_void {
  std::ptr::null()
}

unsafe extern "C" fn on_error(_r: *const clap_preset_discovery_metadata_receiver, _e: i32, _m: *const c_char) {}
unsafe extern "C" fn begin_preset(_r: *const clap_preset_discovery_metadata_receiver, name: *const c_char, load_key: *const c_char) -> bool {
  READING.with(|r| {
    let mut r = r.borrow_mut();
    if r.out.len() >= MAX {
      return false;
    }
    let (kind, location) = (r.kind, r.location.clone());
    r.out.push(Preset { name: cstr(name), load_key: if load_key.is_null() { None } else { Some(cstr(load_key)) }, kind, location, ids: Vec::new(), flags: 0 });
    true
  })
}
unsafe extern "C" fn add_plugin_id(_r: *const clap_preset_discovery_metadata_receiver, id: *const clap_universal_plugin_id) {
  if id.is_null() {
    return;
  }
  let (abi, pid) = (cstr((*id).abi), cstr((*id).id));
  if abi.is_empty() || abi == "clap" {
    READING.with(|r| {
      if let Some(p) = r.borrow_mut().out.last_mut() {
        p.ids.push(pid);
      }
    });
  }
}
unsafe extern "C" fn set_soundpack(_r: *const clap_preset_discovery_metadata_receiver, _s: *const c_char) {}
unsafe extern "C" fn set_flags(_r: *const clap_preset_discovery_metadata_receiver, flags: u32) {
  READING.with(|r| {
    if let Some(p) = r.borrow_mut().out.last_mut() {
      p.flags = flags;
    }
  });
}
unsafe extern "C" fn add_text(_r: *const clap_preset_discovery_metadata_receiver, _t: *const c_char) {}
unsafe extern "C" fn set_timestamps(_r: *const clap_preset_discovery_metadata_receiver, _a: u64, _b: u64) {}
unsafe extern "C" fn add_extra(_r: *const clap_preset_discovery_metadata_receiver, _k: *const c_char, _v: *const c_char) {}

fn files_in(dir: &Path, exts: &[String], out: &mut Vec<PathBuf>, depth: usize) {
  if depth > 8 || out.len() > MAX {
    return;
  }
  let Ok(rd) = std::fs::read_dir(dir) else { return };
  for e in rd.flatten() {
    let p = e.path();
    if p.is_dir() {
      files_in(&p, exts, out, depth + 1);
    } else if exts.is_empty() || p.extension().and_then(|x| x.to_str()).is_some_and(|x| exts.contains(&x.to_lowercase())) {
      out.push(p);
    }
  }
}

/// the presets of plugin `plugin_id` its library's providers know about
pub fn list(lib: &Library, plugin_id: &str) -> Value {
  let mut out: Vec<Value> = Vec::new();
  unsafe {
    let f = lib.get_factory(CLAP_PRESET_DISCOVERY_FACTORY_ID).or_else(|| lib.get_factory(CLAP_PRESET_DISCOVERY_FACTORY_ID_COMPAT));
    let Some(f) = f else { return json!({"presets": [], "error": ""}) };
    let factory = f as *const clap_preset_discovery_factory;
    let n = (*factory).count.map_or(0, |c| c(factory));
    for i in 0..n {
      let Some(desc) = (*factory).get_descriptor.map(|g| g(factory, i)).filter(|d| !d.is_null()) else { continue };
      let mut found = Found::default();
      let name = CString::new("CueRider").unwrap();
      let empty = CString::new("").unwrap();
      let indexer = clap_preset_discovery_indexer {
        clap_version: CLAP_VERSION,
        name: name.as_ptr(),
        vendor: name.as_ptr(),
        url: empty.as_ptr(),
        version: empty.as_ptr(),
        indexer_data: &mut found as *mut Found as *mut c_void,
        declare_filetype: Some(declare_filetype),
        declare_location: Some(declare_location),
        declare_soundpack: Some(declare_soundpack),
        get_extension: Some(indexer_ext),
      };
      let Some(create) = (*factory).create else { continue };
      let provider = create(factory, &indexer, (*desc).id);
      if provider.is_null() {
        continue;
      }
      if !(*provider).init.is_some_and(|f| f(provider)) {
        if let Some(d) = (*provider).destroy {
          d(provider);
        }
        continue;
      }
      let receiver = clap_preset_discovery_metadata_receiver {
        receiver_data: std::ptr::null_mut(),
        on_error: Some(on_error),
        begin_preset: Some(begin_preset),
        add_plugin_id: Some(add_plugin_id),
        set_soundpack_id: Some(set_soundpack),
        set_flags: Some(set_flags),
        add_creator: Some(add_text),
        set_description: Some(add_text),
        set_timestamps: Some(set_timestamps),
        add_feature: Some(add_text),
        add_extra_info: Some(add_extra),
      };
      let read = |kind: u32, loc: Option<&str>| {
        let c = loc.map(|l| CString::new(l).unwrap_or_default());
        READING.with(|r| {
          let mut r = r.borrow_mut();
          r.kind = kind;
          r.location = loc.map(|s| s.to_string());
        });
        if let Some(g) = (*provider).get_metadata {
          g(provider, kind, c.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()), &receiver);
        }
      };
      for (kind, loc, _) in found.locations.clone() {
        match (kind, loc) {
          (CLAP_PRESET_DISCOVERY_LOCATION_FILE, Some(path)) => {
            let p = Path::new(&path);
            if p.is_dir() {
              let mut files = Vec::new();
              files_in(p, &found.filetypes, &mut files, 0);
              files.sort();
              for f in files {
                read(kind, Some(&f.to_string_lossy()));
              }
            } else {
              read(kind, Some(&path));
            }
          }
          (k, loc) => read(k, loc.as_deref()),
        }
      }
      if let Some(d) = (*provider).destroy {
        d(provider);
      }
    }
    let all = READING.with(|r| std::mem::take(&mut r.borrow_mut().out));
    for p in all {
      // presets that name plugins: only this one's
      if !p.ids.is_empty() && !p.ids.iter().any(|i| i == plugin_id) {
        continue;
      }
      out.push(json!({"name": p.name, "kind": p.kind, "location": p.location, "loadKey": p.load_key, "factory": p.flags & CLAP_PRESET_DISCOVERY_IS_FACTORY_CONTENT != 0}));
    }
  }
  json!({"presets": out, "error": ""})
}

/// asks the plugin to load a preset (main thread)
pub unsafe fn load(plugin: *const clap_sys::plugin::clap_plugin, kind: u32, location: Option<&str>, load_key: Option<&str>) -> bool {
  use clap_sys::ext::preset_load::{clap_plugin_preset_load, CLAP_EXT_PRESET_LOAD, CLAP_EXT_PRESET_LOAD_COMPAT};
  let Some(get) = (*plugin).get_extension else { return false };
  let mut ext = get(plugin, CLAP_EXT_PRESET_LOAD.as_ptr()) as *const clap_plugin_preset_load;
  if ext.is_null() {
    ext = get(plugin, CLAP_EXT_PRESET_LOAD_COMPAT.as_ptr()) as *const clap_plugin_preset_load;
  }
  if ext.is_null() {
    return false;
  }
  let loc = location.map(|l| CString::new(l).unwrap_or_default());
  let key = load_key.map(|k| CString::new(k).unwrap_or_default());
  (*ext).from_location.is_some_and(|f| f(plugin, kind, loc.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()), key.as_ref().map_or(std::ptr::null(), |c| c.as_ptr())))
}
