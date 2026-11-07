//! Crosspoint matrices, as in QLab:
//! - per voice: the channels of its file → the outputs of the cue (`Mat`)
//! - per bus: the outputs of the cue → the channels of the device, through the bus's
//!   audio patch (`Routing`)
//!
//! Both are fixed-size, so the audio thread never allocates for them.

use serde::Deserialize;

use super::curves::db_to_gain;

/// file channels and cue outputs at most
pub const MAXC: usize = 16;
/// linear gains, row = file channel, column = cue output (`r * MAXC + c`)
pub type Mat = [f32; MAXC * MAXC];
/// crosspoints of a patch at most
pub const MAX_ROUTES: usize = 256;

/// a voice's matrix as the UI sends it: linear gains, row-major `rows` × `cols`
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MatrixSpec {
  pub rows: usize,
  pub cols: usize,
  pub gains: Vec<f32>,
}

impl MatrixSpec {
  pub fn to_mat(&self) -> Box<Mat> {
    let mut m = Box::new([0.0; MAXC * MAXC]);
    for r in 0..self.rows.min(MAXC) {
      for c in 0..self.cols.min(MAXC) {
        if let Some(g) = self.gains.get(r * self.cols + c) {
          m[r * MAXC + c] = if g.is_finite() { g.max(0.0) } else { 0.0 };
        }
      }
    }
    m
  }
}

/// the matrix of a cue that has none of its own (same rules as `src/model/matrix.ts`):
/// a mono file on every output; otherwise channel n on output n; on a single output the
/// first two channels are summed
pub fn default_mat(m: &mut Mat, channels: usize, outputs: usize) {
  m.fill(0.0);
  let (ch, outs) = (channels.clamp(1, MAXC), outputs.clamp(1, MAXC));
  if ch == 1 {
    m[..outs].fill(1.0);
  } else if outs == 1 {
    m[0] = 0.5;
    m[MAXC] = 0.5;
  } else {
    for i in 0..ch.min(outs) {
      m[i * MAXC + i] = 1.0;
    }
  }
}

/// one crosspoint of a patch: cue output `out` → device channel `ch` (0-based), in dB
#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Route {
  pub out: usize,
  pub ch: usize,
  pub db: f32,
}

/// a bus's patch: how many outputs its cues have and where each one goes on the device
pub struct Routing {
  pub outputs: usize,
  len: usize,
  /// (cue output, device channel, linear gain)
  routes: [(u8, u16, f32); MAX_ROUTES],
}

impl Routing {
  pub fn new(outputs: usize, routes: &[Route]) -> Box<Routing> {
    let mut r = Box::new(Routing { outputs: outputs.clamp(1, MAXC), len: 0, routes: [(0, 0, 0.0); MAX_ROUTES] });
    for x in routes {
      let g = db_to_gain(x.db);
      if r.len == MAX_ROUTES || x.out >= r.outputs || x.ch > u16::MAX as usize || g <= 0.0 {
        continue;
      }
      r.routes[r.len] = (x.out as u8, x.ch as u16, g);
      r.len += 1;
    }
    r
  }

  /// two outputs on a pair of channels from `start` (what a bus was before patches)
  pub fn stereo(start: usize) -> Box<Routing> {
    Routing::new(2, &[Route { out: 0, ch: start, db: 0.0 }, Route { out: 1, ch: start + 1, db: 0.0 }])
  }

  pub fn routes(&self) -> &[(u8, u16, f32)] {
    &self.routes[..self.len]
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn default_matrices() {
    let mut m = [0.0; MAXC * MAXC];
    default_mat(&mut m, 1, 4);
    assert_eq!(&m[..4], &[1.0; 4]);
    default_mat(&mut m, 2, 2);
    assert_eq!((m[0], m[1], m[MAXC], m[MAXC + 1]), (1.0, 0.0, 0.0, 1.0));
    default_mat(&mut m, 6, 2);
    assert_eq!((m[0], m[MAXC + 1], m[2 * MAXC]), (1.0, 1.0, 0.0));
    default_mat(&mut m, 2, 1);
    assert_eq!((m[0], m[MAXC]), (0.5, 0.5));
  }

  #[test]
  fn routing_drops_what_cannot_play() {
    let r = Routing::new(2, &[Route { out: 0, ch: 4, db: 0.0 }, Route { out: 2, ch: 0, db: 0.0 }, Route { out: 1, ch: 1, db: -80.0 }]);
    assert_eq!(r.routes(), &[(0, 4, 1.0)]);
  }

  #[test]
  fn reads_a_matrix_spec() {
    let s: MatrixSpec = serde_json::from_str(r#"{"rows":3,"cols":2,"gains":[0,1,0.5,0,0,0]}"#).unwrap();
    let m = s.to_mat();
    assert_eq!((m[1], m[MAXC], m[2 * MAXC]), (1.0, 0.5, 0.0));
  }
}
