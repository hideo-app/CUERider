//! Video geometry (QLab): where a cue's picture goes on the output, in units that are the
//! same on every output (windows, NDI, OBS, web pages):
//! - `x`, `y`: % of the canvas the picture's centre moves by
//! - `scale` (`scale_y` when not locked): times the size the fit gave it
//! - `rotation`: degrees, clockwise, around the picture's centre
//! - `crop`: % of the picture cut from each side (the rest stays where it was)
//! - `layer`: higher draws above (same layer: the newest above)
//!
//! Each value can be faded by a Fade cue (`GeoFade`).

use serde::Deserialize;

#[cfg(windows)]
use super::gpu::Rect;
#[cfg(windows)]
use super::player::{Ramp, Shape};
#[cfg(windows)]
use std::time::Instant;

#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Crop {
  pub l: f64,
  pub r: f64,
  pub t: f64,
  pub b: f64,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Geometry {
  pub x: f64,
  pub y: f64,
  pub scale: f64,
  /// None = same as `scale`
  pub scale_y: Option<f64>,
  pub rotation: f64,
  pub crop: Crop,
  pub layer: i32,
}

impl Default for Geometry {
  fn default() -> Self {
    Geometry { x: 0.0, y: 0.0, scale: 1.0, scale_y: None, rotation: 0.0, crop: Crop::default(), layer: 0 }
  }
}

/// what a Fade cue moves (relative: x, y, rotation added, scale multiplied, crop added)
#[derive(Deserialize, Clone, Copy, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct GeoFade {
  pub x: Option<f64>,
  pub y: Option<f64>,
  pub scale: Option<f64>,
  pub scale_y: Option<f64>,
  pub rotation: Option<f64>,
  pub crop: Option<Crop>,
  /// the layer changes at once (not faded)
  pub layer: Option<i32>,
}

/// a layer's geometry as it moves
#[cfg(windows)]
pub struct GeoRamps {
  x: Ramp,
  y: Ramp,
  sx: Ramp,
  sy: Ramp,
  rot: Ramp,
  crop: [Ramp; 4],
  /// where the fades are going (relative fades start from it)
  target: Geometry,
  pub layer: i32,
}

/// the geometry at an instant
#[derive(Clone, Copy, Debug)]
pub struct GeoNow {
  pub x: f32,
  pub y: f32,
  pub sx: f32,
  pub sy: f32,
  pub rot: f32,
  pub crop: [f32; 4],
}

#[cfg(windows)]
impl GeoRamps {
  /// `ease`: the curve of its fades (smooth for text, linear for video, as the web page)
  pub fn new(g: Geometry, ease: bool) -> GeoRamps {
    let g = clean(g);
    let r = |v: f64| Ramp::fixed_ease(v, ease);
    GeoRamps {
      x: r(g.x),
      y: r(g.y),
      sx: r(g.scale),
      sy: r(g.scale_y.unwrap_or(g.scale)),
      rot: r(g.rotation),
      crop: [r(g.crop.l), r(g.crop.r), r(g.crop.t), r(g.crop.b)],
      target: g,
      layer: g.layer,
    }
  }

  pub fn fade(&mut self, f: &GeoFade, relative: bool, secs: f64, now: Instant, shape: Shape) {
    let t = &mut self.target;
    let add = |cur: f64, v: f64| if relative { cur + v } else { v };
    if let Some(v) = f.x {
      t.x = add(t.x, v);
    }
    if let Some(v) = f.y {
      t.y = add(t.y, v);
    }
    if let Some(v) = f.scale {
      let sy = t.scale_y.unwrap_or(t.scale);
      t.scale = if relative { t.scale * v } else { v };
      // a single scale moves both (unless the fade gives Y its own)
      if f.scale_y.is_none() {
        t.scale_y = if relative { Some(sy * v) } else { None };
      }
    }
    if let Some(v) = f.scale_y {
      t.scale_y = Some(if relative { t.scale_y.unwrap_or(t.scale) * v } else { v });
    }
    if let Some(v) = f.rotation {
      t.rotation = add(t.rotation, v);
    }
    if let Some(c) = f.crop {
      t.crop = Crop { l: add(t.crop.l, c.l), r: add(t.crop.r, c.r), t: add(t.crop.t, c.t), b: add(t.crop.b, c.b) };
    }
    if let Some(l) = f.layer {
      t.layer = l.clamp(0, 99);
      self.layer = t.layer;
    }
    let g = clean(*t);
    *t = g;
    self.x.go_shaped(g.x, secs, now, shape);
    self.y.go_shaped(g.y, secs, now, shape);
    self.sx.go_shaped(g.scale, secs, now, shape);
    self.sy.go_shaped(g.scale_y.unwrap_or(g.scale), secs, now, shape);
    self.rot.go_shaped(g.rotation, secs, now, shape);
    for (r, v) in self.crop.iter_mut().zip([g.crop.l, g.crop.r, g.crop.t, g.crop.b]) {
      r.go_shaped(v, secs, now, shape);
    }
  }

  pub fn at(&self, now: Instant) -> GeoNow {
    GeoNow {
      x: self.x.value(now) as f32,
      y: self.y.value(now) as f32,
      sx: self.sx.value(now) as f32,
      sy: self.sy.value(now) as f32,
      rot: self.rot.value(now) as f32,
      crop: [self.crop[0].value(now) as f32, self.crop[1].value(now) as f32, self.crop[2].value(now) as f32, self.crop[3].value(now) as f32],
    }
  }
}

#[cfg(windows)]
/// values in range: scale 0…20, crop 0…100 with something left, x / y ±400 %
fn clean(mut g: Geometry) -> Geometry {
  let fin = |v: f64, d: f64| if v.is_finite() { v } else { d };
  g.x = fin(g.x, 0.0).clamp(-400.0, 400.0);
  g.y = fin(g.y, 0.0).clamp(-400.0, 400.0);
  g.scale = fin(g.scale, 1.0).clamp(0.0, 20.0);
  g.scale_y = g.scale_y.map(|v| fin(v, 1.0).clamp(0.0, 20.0));
  g.rotation = fin(g.rotation, 0.0).clamp(-3600.0, 3600.0);
  let c = |v: f64| fin(v, 0.0).clamp(0.0, 100.0);
  g.crop = Crop { l: c(g.crop.l), r: c(g.crop.r), t: c(g.crop.t), b: c(g.crop.b) };
  if g.crop.l + g.crop.r > 99.0 {
    let k = 99.0 / (g.crop.l + g.crop.r);
    g.crop.l *= k;
    g.crop.r *= k;
  }
  if g.crop.t + g.crop.b > 99.0 {
    let k = 99.0 / (g.crop.t + g.crop.b);
    g.crop.t *= k;
    g.crop.b *= k;
  }
  g
}

/// where a picture is drawn: `rect` / `uv` as its fit gave them, on a `w` × `h` canvas.
/// Returns the rectangle (before rotation), the part of the texture, the rotation (radians,
/// clockwise) and the point it turns around
#[cfg(windows)]
pub fn place(rect: Rect, uv: [f32; 4], g: &GeoNow, w: f32, h: f32) -> (Rect, [f32; 4], f32, [f32; 2]) {
  // the picture's centre before crop: scaling and turning happen around it
  let (cx, cy) = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
  let [cl, cr, ct, cb] = g.crop.map(|v| v / 100.0);
  let (du, dv) = (uv[2] - uv[0], uv[3] - uv[1]);
  let uv = [uv[0] + du * cl, uv[1] + dv * ct, uv[2] - du * cr, uv[3] - dv * cb];
  let r = Rect { x: rect.x + rect.w * cl, y: rect.y + rect.h * ct, w: rect.w * (1.0 - cl - cr), h: rect.h * (1.0 - ct - cb) };
  // scale around the centre, then move
  let (mx, my) = (g.x / 100.0 * w, g.y / 100.0 * h);
  let r = Rect { x: cx + (r.x - cx) * g.sx + mx, y: cy + (r.y - cy) * g.sy + my, w: r.w * g.sx, h: r.h * g.sy };
  (r, uv, g.rot.to_radians(), [cx + mx, cy + my])
}

#[cfg(all(test, windows))]
mod tests {
  use super::*;

  fn now_of(g: Geometry) -> GeoNow {
    GeoRamps::new(g, false).at(Instant::now())
  }

  #[test]
  fn places_a_picture_in_a_corner() {
    // full screen 1920×1080, half size, moved a quarter right and down: bottom-right quarter
    let g = now_of(Geometry { x: 25.0, y: 25.0, scale: 0.5, ..Default::default() });
    let (r, uv, rot, pivot) = place(Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 }, [0.0, 0.0, 1.0, 1.0], &g, 1920.0, 1080.0);
    assert_eq!((r.x, r.y, r.w, r.h), (960.0, 540.0, 960.0, 540.0));
    assert_eq!(uv, [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(rot, 0.0);
    assert_eq!(pivot, [1440.0, 810.0]);
  }

  #[test]
  fn crop_cuts_the_picture_where_it_is() {
    let g = now_of(Geometry { crop: Crop { l: 25.0, r: 0.0, t: 10.0, b: 10.0 }, ..Default::default() });
    let (r, uv, _, pivot) = place(Rect { x: 0.0, y: 0.0, w: 1000.0, h: 500.0 }, [0.0, 0.0, 0.5, 1.0], &g, 1000.0, 500.0);
    let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
    assert!(near(r.x, 250.0) && near(r.y, 50.0) && near(r.w, 750.0) && near(r.h, 400.0), "{r:?}");
    assert!((uv[0] - 0.125).abs() < 1e-6 && (uv[1] - 0.1).abs() < 1e-6 && uv[2] == 0.5 && (uv[3] - 0.9).abs() < 1e-6);
    // turning stays around the whole picture's centre
    assert_eq!(pivot, [500.0, 250.0]);
  }

  #[test]
  fn fades_move_from_where_they_are() {
    let mut g = GeoRamps::new(Geometry { x: 10.0, rotation: 90.0, scale: 2.0, ..Default::default() }, false);
    let t0 = Instant::now();
    g.fade(&GeoFade { x: Some(5.0), scale: Some(0.5), rotation: Some(-90.0), ..Default::default() }, true, 0.0, t0, Shape::Linear);
    let n = g.at(t0);
    assert_eq!((n.x, n.sx, n.sy, n.rot), (15.0, 1.0, 1.0, 0.0));
    g.fade(&GeoFade { crop: Some(Crop { l: 80.0, r: 80.0, ..Default::default() }), ..Default::default() }, false, 0.0, t0, Shape::Linear);
    let n = g.at(t0);
    // something always stays
    assert!(n.crop[0] + n.crop[1] <= 99.0 + 1e-4);
  }

  #[test]
  fn picture_fades_follow_the_fade_curve() {
    let t0 = Instant::now();
    let mut lin = Ramp::fixed_ease(0.0, false);
    let mut s = Ramp::fixed_ease(0.0, false);
    lin.go_shaped(1.0, 10.0, t0, Shape::Linear);
    s.go_shaped(1.0, 10.0, t0, Shape::Smooth);
    let q = t0 + std::time::Duration::from_secs_f64(2.5);
    assert!((lin.value(q) - 0.25).abs() < 1e-6);
    // an S-curve is slower at the start
    assert!((s.value(q) - 0.15625).abs() < 1e-6);
    let mut p = Ramp::fixed_ease(0.0, false);
    p.go_shaped(1.0, 10.0, t0, Shape::Param(0.5));
    assert!((p.value(q) - (std::f64::consts::FRAC_PI_2 * 0.25).sin()).abs() < 1e-6);
  }
}
