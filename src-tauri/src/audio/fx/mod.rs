//! Effect chains: a list of effects run in place on interleaved audio, on a bus (after its
//! voices are mixed), on a voice (its file's / input's channels, before the fader) or on
//! an audio input (in the capture callback).
//!
//! A chain is made off the audio thread (`Chain::build`) and handed to it whole; then only
//! parameter changes travel (`set_param`). The built-in effects run here; runs of CLAP
//! plugins are a `Segment` processed in the plugin host process (`ext`).

pub mod builtin;
pub mod ext;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use serde::Deserialize;

use crate::audio::curves::Param;

use builtin::{Comp, Delay, Eq, Gate, Limiter, ParamDef, COMP_PARAMS, DELAY_PARAMS, EQ_PARAMS, GATE_PARAMS, LIMITER_PARAMS};

/// effects in a chain at most
pub const MAX_SLOTS: usize = 16;
/// the parameter number that switches a slot's bypass
pub const BYPASS: u32 = u32::MAX;

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FxKind {
  Eq,
  Comp,
  Limiter,
  Gate,
  Delay,
  Clap,
}

/// a CLAP plugin in a slot
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ClapRef {
  pub path: String,
  pub plugin_id: String,
  #[serde(default)]
  pub name: String,
  /// the plugin's saved state, base64
  #[serde(default)]
  pub state: Option<String>,
}

/// one slot as the UI sends it
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FxSpec {
  pub id: String,
  pub kind: FxKind,
  #[serde(default)]
  pub bypass: bool,
  /// built-in: by key; CLAP: by parameter id ("12")
  #[serde(default)]
  pub params: HashMap<String, f32>,
  #[serde(default)]
  pub clap: Option<ClapRef>,
}

pub fn param_defs(kind: FxKind) -> &'static [ParamDef] {
  match kind {
    FxKind::Eq => EQ_PARAMS,
    FxKind::Comp => COMP_PARAMS,
    FxKind::Limiter => LIMITER_PARAMS,
    FxKind::Gate => GATE_PARAMS,
    FxKind::Delay => DELAY_PARAMS,
    FxKind::Clap => &[],
  }
}

/// the number a parameter key travels as: built-ins by position, CLAP by its id
pub fn param_number(kind: FxKind, key: &str) -> Option<u32> {
  match kind {
    FxKind::Clap => key.parse().ok(),
    _ => param_defs(kind).iter().position(|(k, _)| *k == key).map(|i| i as u32),
  }
}

/// what the control side reads about a chain: gain reduction per slot (dB, held until read)
pub struct ChainMeters {
  pub gr: [AtomicU32; MAX_SLOTS],
  /// the chain's latency in frames
  pub latency: AtomicU32,
}

impl ChainMeters {
  pub fn new() -> Arc<Self> {
    Arc::new(ChainMeters { gr: std::array::from_fn(|_| AtomicU32::new(0)), latency: AtomicU32::new(0) })
  }
  /// gain reduction of each slot since the last read
  #[cfg(test)]
  pub fn take(&self, n: usize) -> Vec<f32> {
    self.gr.iter().take(n.min(MAX_SLOTS)).map(|a| f32::from_bits(a.swap(0, Ordering::Relaxed))).collect()
  }
  /// gain reduction of slots `from..from + n` since their last read
  pub fn take_range(&self, from: usize, n: usize) -> Vec<f32> {
    (from..(from + n).min(MAX_SLOTS)).map(|i| f32::from_bits(self.gr[i].swap(0, Ordering::Relaxed))).collect()
  }
  fn hold(&self, slot: usize, db: f32) {
    if slot < MAX_SLOTS && db > 0.0 {
      // non-negative floats keep their order as bits
      self.gr[slot].fetch_max(db.to_bits(), Ordering::Relaxed);
    }
  }
}

enum Fx {
  Eq(Box<Eq>),
  Comp(Box<Comp>),
  Limiter(Box<Limiter>),
  Gate(Box<Gate>),
  Delay(Box<Delay>),
  /// a run of CLAP plugins starting at this slot (in the host process)
  Ext(Box<ext::Segment>),
  /// a CLAP plugin inside the run that starts at slot `.0`, as its plugin `.1`
  InRun(usize, usize),
  /// nothing to run (a plugin with no host)
  Pass,
}

struct Slot {
  bypass: bool,
  fx: Fx,
}

/// a parameter being faded (a Fade cue)
struct FxRamp {
  slot: usize,
  param: u32,
  value: Param,
}

pub struct Chain {
  slots: Vec<Slot>,
  pub meters: Arc<ChainMeters>,
  ramps: [Option<FxRamp>; MAX_SLOTS],
}

impl Chain {
  /// makes the effects of `specs` for `ch` channels at `rate` (CLAP runs through `host`,
  /// labelled with the chain's `owner`: "bus:<id>", "input:<id>", "cue:<id>")
  /// `block`: the device's frames per callback (0 = not known): plugin runs are read that
  /// much (plus a margin) behind
  pub fn build(specs: &[FxSpec], ch: usize, rate: u32, block: usize, host: Option<&ext::FxHost>, owner: &str) -> Chain {
    let meters = ChainMeters::new();
    let mut slots: Vec<Slot> = Vec::with_capacity(specs.len().min(MAX_SLOTS));
    let specs = &specs[..specs.len().min(MAX_SLOTS)];
    let mut i = 0;
    while i < specs.len() {
      let s = &specs[i];
      if s.kind == FxKind::Clap {
        // the whole run of plugins goes to the host as one segment
        let mut j = i;
        while j < specs.len() && specs[j].kind == FxKind::Clap {
          j += 1;
        }
        let run = &specs[i..j];
        let seg = host.and_then(|h| h.segment(run, ch, rate, block, owner));
        let start = slots.len();
        for (k, r) in run.iter().enumerate() {
          let fx = match (&seg, k) {
            (None, _) => Fx::Pass,
            (Some(_), 0) => Fx::Pass,
            (Some(_), k) => Fx::InRun(start, k),
          };
          slots.push(Slot { bypass: r.bypass, fx });
        }
        if let Some(seg) = seg {
          slots[start].fx = Fx::Ext(Box::new(seg));
        }
        i = j;
        continue;
      }
      let mut fx = match s.kind {
        FxKind::Eq => Fx::Eq(Box::new(Eq::new(rate))),
        FxKind::Comp => Fx::Comp(Box::new(Comp::new(rate))),
        FxKind::Limiter => Fx::Limiter(Box::new(Limiter::new(rate))),
        FxKind::Gate => Fx::Gate(Box::new(Gate::new(rate))),
        FxKind::Delay => Fx::Delay(Box::new(Delay::new(rate, ch))),
        FxKind::Clap => Fx::Pass,
      };
      for (k, v) in &s.params {
        if let Some(p) = param_number(s.kind, k) {
          set_builtin(&mut fx, p, *v);
        }
      }
      slots.push(Slot { bypass: s.bypass, fx });
      i += 1;
    }
    Chain { slots, meters, ramps: std::array::from_fn(|_| None) }
  }

  /// the chains of several owners one after the other (an input's effects, then its Mic
  /// cue's): plugin runs never cross from one owner to the next
  pub fn build_parts(parts: &[(String, Vec<FxSpec>)], ch: usize, rate: u32, block: usize, host: Option<&ext::FxHost>) -> Chain {
    let mut out = Chain { slots: Vec::new(), meters: ChainMeters::new(), ramps: std::array::from_fn(|_| None) };
    for (owner, specs) in parts {
      let room = MAX_SLOTS - out.slots.len();
      let c = Chain::build(&specs[..specs.len().min(room)], ch, rate, block, host, owner);
      let off = out.slots.len();
      out.slots.extend(c.slots.into_iter().map(|mut s| {
        if let Fx::InRun(start, k) = s.fx {
          s.fx = Fx::InRun(start + off, k);
        }
        s
      }));
    }
    out
  }

  pub fn is_empty(&self) -> bool {
    self.slots.is_empty()
  }

  /// runs the chain in place on `frames` interleaved frames of `ch` channels
  pub fn process(&mut self, buf: &mut [f32], frames: usize, ch: usize) {
    if frames == 0 || ch == 0 {
      return;
    }
    let buf = &mut buf[..frames * ch];
    self.advance_ramps(frames);
    self.meters.latency.store(self.latency() as u32, Ordering::Relaxed);
    for (i, slot) in self.slots.iter_mut().enumerate() {
      // a run's bypasses are per plugin, in the host
      if slot.bypass && !matches!(slot.fx, Fx::Ext(_)) {
        continue;
      }
      let gr = match &mut slot.fx {
        Fx::Eq(e) => {
          e.process(buf, frames, ch);
          0.0
        }
        Fx::Comp(c) => c.process(buf, frames, ch),
        Fx::Limiter(l) => l.process(buf, frames, ch),
        Fx::Gate(g) => g.process(buf, frames, ch),
        Fx::Delay(d) => {
          d.process(buf, frames, ch);
          0.0
        }
        Fx::Ext(s) => {
          s.process(buf, frames, ch);
          0.0
        }
        Fx::InRun(..) | Fx::Pass => 0.0,
      };
      self.meters.hold(i, gr);
    }
  }

  /// fades parameter `param` of slot `slot` to `to` over `frames` (`from`: NaN = where it is;
  /// a plugin's value is not known here, so its fade needs `from`)
  pub fn fade(&mut self, f: &crate::audio::mixer::FxFadeRt) {
    let (slot, param, from, to, frames, curve, intensity) = (f.slot as usize, f.param, f.from, f.to, f.frames, f.curve, f.intensity);
    let Some(s) = self.slots.get(slot) else { return };
    let start = match &s.fx {
      Fx::Eq(e) => e.get(param as usize),
      Fx::Comp(c) => c.get(param as usize),
      Fx::Limiter(l) => l.get(param as usize),
      Fx::Gate(g) => g.get(param as usize),
      Fx::Delay(d) => d.get(param as usize),
      Fx::Ext(_) | Fx::InRun(..) => f32::NAN,
      Fx::Pass => return,
    };
    let start = if from.is_finite() { from } else { start };
    if !start.is_finite() {
      return;
    }
    let mut value = Param::new(start);
    value.ramp_to(to, frames, curve, intensity, false);
    let ramp = FxRamp { slot, param, value };
    // the same parameter faded again: replaced
    if let Some(r) = self.ramps.iter_mut().find(|r| r.as_ref().is_some_and(|r| r.slot == slot && r.param == param)) {
      *r = Some(ramp);
    } else if let Some(r) = self.ramps.iter_mut().find(|r| r.is_none()) {
      *r = Some(ramp);
    }
  }

  fn advance_ramps(&mut self, frames: usize) {
    for i in 0..MAX_SLOTS {
      let Some(r) = self.ramps[i].as_mut() else { continue };
      let (_, v) = r.value.advance(frames);
      let (slot, param, done) = (r.slot, r.param, !r.value.is_ramping());
      // a plugin's value goes to its run's segment (the host reads it before processing)
      let (target, sub) = match self.slots[slot].fx {
        Fx::InRun(start, k) => (start, Some(k)),
        Fx::Ext(_) => (slot, Some(0)),
        _ => (slot, None),
      };
      match (sub, &mut self.slots[target].fx) {
        (Some(k), Fx::Ext(seg)) => seg.automate(k as u32, param, v as f64),
        (None, fx) => set_builtin(fx, param, v),
        _ => {}
      }
      if done {
        self.ramps[i] = None;
      }
    }
  }

  /// frames the chain delays its sound by (look-ahead, plugins and their host)
  pub fn latency(&self) -> usize {
    self
      .slots
      .iter()
      .map(|s| match &s.fx {
        Fx::Limiter(l) if !s.bypass => l.latency(),
        Fx::Ext(seg) => seg.latency(),
        _ => 0,
      })
      .sum()
  }

  /// the most frames one call may carry: a plugin run reads its output that far behind
  pub fn max_chunk(&self) -> usize {
    self.slots.iter().filter_map(|s| if let Fx::Ext(seg) = &s.fx { Some(seg.delay()) } else { None }).filter(|d| *d > 0).min().unwrap_or(usize::MAX)
  }

  /// frames each plugin run played from its host (tests: not the dry fallback)
  #[cfg(test)]
  pub fn wet_counters(&self) -> Vec<Arc<std::sync::atomic::AtomicU64>> {
    self.slots.iter().filter_map(|s| if let Fx::Ext(seg) = &s.fx { Some(seg.wet.clone()) } else { None }).collect()
  }

  /// the plugins' host has processed everything given to it
  pub fn caught_up(&self) -> bool {
    self.slots.iter().all(|s| if let Fx::Ext(seg) = &s.fx { seg.caught_up() } else { true })
  }

  /// every plugin run has its host instances going (a voice waits for them before starting)
  pub fn ready(&self) -> bool {
    self.slots.iter().all(|s| if let Fx::Ext(seg) = &s.fx { seg.ready() } else { true })
  }

  /// a parameter (or `BYPASS`) of a built-in effect in slot `slot` (plugins' parameters go to
  /// the host from the control side: `FxHost::update`)
  pub fn set_param(&mut self, slot: usize, param: u32, value: f32) {
    let Some(s) = self.slots.get_mut(slot) else { return };
    if matches!(s.fx, Fx::Ext(_) | Fx::InRun(..)) {
      return;
    }
    if param == BYPASS {
      s.bypass = value >= 0.5;
    } else {
      set_builtin(&mut s.fx, param, value);
    }
  }
}

/// the effects of a voice, a bus or an input as their owners gave them (control side)
pub struct Parts {
  /// owner ("bus:<id>", "input:<id>", "cue:<id>") → its slots, in chain order
  pub parts: Vec<(String, Vec<FxSpec>)>,
  pub ch: usize,
  pub rate: u32,
  /// the device's frames per callback (0 = not known)
  pub block: usize,
  pub meters: Option<Arc<ChainMeters>>,
}

impl Parts {
  pub fn new(parts: Vec<(String, Vec<FxSpec>)>, ch: usize, rate: u32, block: usize) -> Parts {
    Parts { parts, ch, rate, block, meters: None }
  }

  /// slot `i` of the whole chain: its kind (to number a parameter key)
  pub fn kind_of(&self, mut i: usize) -> Option<FxKind> {
    for (_, s) in &self.parts {
      if i < s.len() {
        return Some(s[i].kind);
      }
      i -= s.len();
    }
    None
  }

  /// the slot of the whole chain with id `id` (any owner)
  pub fn find(&self, id: &str) -> Option<usize> {
    self.parts.iter().flat_map(|(_, s)| s.iter()).position(|x| x.id == id)
  }


  pub fn is_empty(&self) -> bool {
    self.parts.iter().all(|(_, s)| s.is_empty())
  }

  /// the chain for these (None when there is nothing to run)
  pub fn build(&mut self, host: Option<&ext::FxHost>) -> Option<Box<Chain>> {
    if self.is_empty() {
      self.meters = None;
      return None;
    }
    let c = Chain::build_parts(&self.parts, self.ch, self.rate, self.block, host);
    self.meters = Some(c.meters.clone());
    Some(Box::new(c))
  }

  fn offset(&self, owner: &str) -> Option<usize> {
    let mut off = 0;
    for (o, s) in &self.parts {
      if o == owner {
        return Some(off);
      }
      off += s.len();
    }
    None
  }

  pub fn has(&self, owner: &str) -> bool {
    self.offset(owner).is_some()
  }

  /// `owner`'s slots are now `specs`: Some(changes, slots of the whole chain) when only
  /// values moved, None when the chain has to be made again
  pub fn update(&mut self, owner: &str, specs: &[FxSpec]) -> Option<Vec<(usize, u32, f32)>> {
    let off = self.offset(owner)?;
    let i = self.parts.iter().position(|(o, _)| o == owner)?;
    let old = std::mem::replace(&mut self.parts[i].1, specs.to_vec());
    if !same_shape(&old, specs) {
      return None;
    }
    Some(changes(&old, specs).into_iter().map(|(s, p, v)| (s + off, p, v)).collect())
  }

  /// the chain's latency in milliseconds
  pub fn latency_ms(&self) -> f32 {
    self.meters.as_ref().map_or(0.0, |m| m.latency.load(Ordering::Relaxed) as f32 * 1000.0 / self.rate.max(1) as f32)
  }

  /// `owner`'s slots' gain reduction since the last read
  pub fn meters_of(&self, owner: &str) -> Option<Vec<f32>> {
    let off = self.offset(owner)?;
    let n = self.parts.iter().find(|(o, _)| o == owner)?.1.len();
    Some(self.meters.as_ref().map_or(vec![0.0; n], |m| m.take_range(off, n)))
  }
}

fn set_builtin(fx: &mut Fx, p: u32, v: f32) {
  let p = p as usize;
  match fx {
    Fx::Eq(e) => e.set(p, v),
    Fx::Comp(c) => c.set(p, v),
    Fx::Limiter(l) => l.set(p, v),
    Fx::Gate(g) => g.set(p, v),
    Fx::Delay(d) => d.set(p, v),
    _ => {}
  }
}

/// the same effects in the same order (only values differ): those travel as parameters
pub fn same_shape(a: &[FxSpec], b: &[FxSpec]) -> bool {
  a.len() == b.len()
    && a.iter().zip(b).all(|(x, y)| {
      x.id == y.id && x.kind == y.kind && x.clap.as_ref().map(|c| (&c.path, &c.plugin_id)) == y.clap.as_ref().map(|c| (&c.path, &c.plugin_id))
    })
}

/// (slot, parameter, value) that differ between two chains of the same shape
pub fn changes(old: &[FxSpec], new: &[FxSpec]) -> Vec<(usize, u32, f32)> {
  let mut out = Vec::new();
  for (i, (o, n)) in old.iter().zip(new).enumerate() {
    if o.bypass != n.bypass {
      out.push((i, BYPASS, if n.bypass { 1.0 } else { 0.0 }));
    }
    for (k, v) in &n.params {
      if o.params.get(k) != Some(v) {
        if let Some(p) = param_number(n.kind, k) {
          out.push((i, p, *v));
        }
      }
    }
    // a key gone back to its default
    if n.kind != FxKind::Clap {
      for k in o.params.keys() {
        if !n.params.contains_key(k) {
          if let (Some(p), Some((_, d))) = (param_number(n.kind, k), param_defs(n.kind).iter().find(|(x, _)| x == k)) {
            out.push((i, p, *d));
          }
        }
      }
    }
  }
  out
}

#[cfg(test)]
mod tests {
  use super::*;

  fn spec(id: &str, kind: FxKind, params: &[(&str, f32)]) -> FxSpec {
    FxSpec { id: id.into(), kind, bypass: false, params: params.iter().map(|(k, v)| (k.to_string(), *v)).collect(), clap: None }
  }

  #[test]
  fn a_chain_runs_its_effects_in_order_and_meters_them() {
    let specs = vec![spec("a", FxKind::Eq, &[("gain", 6.0)]), spec("b", FxKind::Limiter, &[("ceiling", -6.0)])];
    let mut c = Chain::build(&specs, 2, 48000, 0, None, "t");
    let mut buf = vec![0.5; 2 * 4800];
    c.process(&mut buf, 4800, 2);
    let peak = buf.iter().fold(0f32, |m, s| m.max(s.abs()));
    assert!(peak <= 0.502);
    let gr = c.meters.take(2);
    assert!(gr[1] > 5.0, "{gr:?}");
    assert_eq!(c.meters.take(2)[1], 0.0);
    // bypassed: untouched
    c.set_param(0, BYPASS, 1.0);
    c.set_param(1, BYPASS, 1.0);
    let mut buf = vec![0.25; 2 * 100];
    c.process(&mut buf, 100, 2);
    assert!(buf.iter().all(|v| *v == 0.25));
  }

  #[test]
  fn a_fade_moves_a_built_in_parameter() {
    let mut c = Chain::build(&[spec("a", FxKind::Eq, &[])], 1, 48000, 0, None, "t");
    let p = param_number(FxKind::Eq, "gain").unwrap();
    c.fade(&crate::audio::mixer::FxFadeRt { slot: 0, param: p, from: f32::NAN, to: -6.0, frames: 4800, curve: crate::audio::curves::Curve::Linear, intensity: 0.5 });
    let mut levels = Vec::new();
    for _ in 0..12 {
      let mut buf = vec![1.0f32; 480];
      c.process(&mut buf, 480, 1);
      levels.push(buf[479]);
    }
    // down step by step, then held at -6 dB
    assert!(levels.windows(2).take(9).all(|w| w[1] < w[0]), "{levels:?}");
    assert!((levels[11] - 0.501).abs() < 0.002, "{levels:?}");
  }

  #[test]
  fn value_changes_travel_as_parameters() {
    let a = vec![spec("a", FxKind::Comp, &[("ratio", 4.0)])];
    let mut b = a.clone();
    b[0].params.insert("threshold".into(), -30.0);
    b[0].params.remove("ratio");
    b[0].bypass = true;
    assert!(same_shape(&a, &b));
    let mut ch = changes(&a, &b);
    ch.sort_by_key(|c| c.1);
    assert_eq!(ch, vec![(0, 0, -30.0), (0, 1, 4.0), (0, BYPASS, 1.0)]);
    let c = vec![spec("x", FxKind::Comp, &[])];
    assert!(!same_shape(&a, &c));
  }
}
