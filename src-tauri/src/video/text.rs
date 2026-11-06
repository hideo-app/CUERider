//! Text cues on the output window: laid out with DirectWrite, drawn with Direct2D into a
//! texture once (again when the window size changes), then composited like a video.

use std::mem::ManuallyDrop;

use windows::core::{w, Interface, HSTRING};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface};

use windows_numerics::Vector2;

use super::gpu::{Gpu, ImageTex};

pub struct TextSpec<'a> {
  pub text: &'a str,
  /// CSS font-family list: the first family is used
  pub font: &'a str,
  pub size: f32,
  pub bold: bool,
  pub italic: bool,
  pub color: [f32; 4],
  pub background: Option<[f32; 4]>,
  /// 0 left · 1 center · 2 right
  pub align: u8,
  /// widest box (pixels)
  pub max_width: f32,
}

/// a rendered text: the texture has `margin` pixels around the box (room for the shadow)
pub struct TextImage {
  pub tex: ImageTex,
  pub box_w: f32,
  pub box_h: f32,
  pub margin: f32,
}

pub struct TextRenderer {
  ctx: ID2D1DeviceContext,
  dwrite: IDWriteFactory,
}

/// the font Windows has for a CSS family name
fn family(css: &str) -> String {
  let first = css.split(',').next().unwrap_or("").trim().trim_matches(|c| c == '"' || c == '\'').trim();
  match first.to_ascii_lowercase().as_str() {
    "" | "system-ui" | "sans-serif" | "-apple-system" | "ui-sans-serif" | "inter" => "Segoe UI".into(),
    "serif" | "ui-serif" => "Times New Roman".into(),
    "monospace" | "ui-monospace" => "Consolas".into(),
    "cursive" => "Segoe Script".into(),
    _ => first.to_string(),
  }
}

/// a CSS colour: #rgb, #rgba, #rrggbb, #rrggbbaa, rgb(), rgba(), a few names
pub fn parse_color(s: &str) -> Option<[f32; 4]> {
  let s = s.trim().to_ascii_lowercase();
  if s.is_empty() || s == "transparent" || s == "none" {
    return None;
  }
  let named = match s.as_str() {
    "white" => Some([1.0, 1.0, 1.0, 1.0]),
    "black" => Some([0.0, 0.0, 0.0, 1.0]),
    "red" => Some([1.0, 0.0, 0.0, 1.0]),
    "yellow" => Some([1.0, 1.0, 0.0, 1.0]),
    _ => None,
  };
  if named.is_some() {
    return named;
  }
  if let Some(hex) = s.strip_prefix('#') {
    let digits: Vec<u8> = hex.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect::<Option<_>>()?;
    let v = match digits.len() {
      3 | 4 => digits.iter().map(|d| (d * 17) as f32 / 255.0).collect::<Vec<_>>(),
      6 | 8 => digits.chunks(2).map(|p| (p[0] * 16 + p[1]) as f32 / 255.0).collect::<Vec<_>>(),
      _ => return None,
    };
    return Some([v[0], v[1], v[2], *v.get(3).unwrap_or(&1.0)]);
  }
  let inner = s.strip_prefix("rgba(").or_else(|| s.strip_prefix("rgb("))?.strip_suffix(')')?;
  let parts: Vec<f32> = inner.split(|c| c == ',' || c == '/' || c == ' ').filter(|p| !p.is_empty()).map(|p| p.trim().parse::<f32>().ok()).collect::<Option<_>>()?;
  if parts.len() < 3 {
    return None;
  }
  Some([parts[0] / 255.0, parts[1] / 255.0, parts[2] / 255.0, parts.get(3).copied().unwrap_or(1.0)])
}

fn color(c: [f32; 4]) -> D2D1_COLOR_F {
  D2D1_COLOR_F { r: c[0], g: c[1], b: c[2], a: c[3] }
}

impl TextRenderer {
  pub fn new(device: &ID3D11Device) -> windows::core::Result<TextRenderer> {
    unsafe {
      let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
      let d2d = factory.CreateDevice(&device.cast::<IDXGIDevice>()?)?;
      let ctx = d2d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
      // the texture is transparent: ClearType needs an opaque background
      ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
      let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
      Ok(TextRenderer { ctx, dwrite })
    }
  }

  pub fn render(&self, gpu: &Gpu, t: &TextSpec) -> windows::core::Result<TextImage> {
    unsafe {
      let size = t.size.max(1.0);
      let format = self.dwrite.CreateTextFormat(
        &HSTRING::from(family(t.font)),
        None,
        if t.bold { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL },
        if t.italic { DWRITE_FONT_STYLE_ITALIC } else { DWRITE_FONT_STYLE_NORMAL },
        DWRITE_FONT_STRETCH_NORMAL,
        size,
        w!("it-it"),
      )?;
      format.SetTextAlignment(match t.align {
        1 => DWRITE_TEXT_ALIGNMENT_CENTER,
        2 => DWRITE_TEXT_ALIGNMENT_TRAILING,
        _ => DWRITE_TEXT_ALIGNMENT_LEADING,
      })?;
      // CSS line-height: 1.2
      format.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, size * 1.2, size * 1.2 * 0.8)?;
      let (pad_x, pad_y) = if t.background.is_some() { (size * 0.6, size * 0.3) } else { (0.0, 0.0) };
      let text: Vec<u16> = t.text.encode_utf16().collect();
      let layout = self.dwrite.CreateTextLayout(&text, &format, (t.max_width - 2.0 * pad_x).max(size), f32::MAX)?;
      let mut m = DWRITE_TEXT_METRICS::default();
      layout.GetMetrics(&mut m)?;
      // the box shrinks to the longest line; alignment is inside it
      let content_w = m.width.ceil().max(1.0);
      layout.SetMaxWidth(content_w)?;
      let box_w = content_w + 2.0 * pad_x;
      let box_h = m.height.ceil().max(1.0) + 2.0 * pad_y;
      let margin = (size * 0.2).ceil().max(6.0);
      let tex = gpu.image_texture((box_w + 2.0 * margin).ceil() as u32, (box_h + 2.0 * margin).ceil() as u32)?;

      let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        colorContext: ManuallyDrop::new(None),
      };
      let surface: IDXGISurface = tex.tex.cast()?;
      let bitmap = self.ctx.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
      self.ctx.SetTarget(&bitmap);
      self.ctx.BeginDraw();
      self.ctx.Clear(Some(&color([0.0, 0.0, 0.0, 0.0])));
      if let Some(bg) = t.background {
        let brush = self.ctx.CreateSolidColorBrush(&color(bg), None)?;
        let r = D2D1_ROUNDED_RECT {
          rect: D2D_RECT_F { left: margin, top: margin, right: margin + box_w, bottom: margin + box_h },
          radiusX: size * 0.15,
          radiusY: size * 0.15,
        };
        self.ctx.FillRoundedRectangle(&r, &brush);
      }
      let origin = Vector2 { X: margin + pad_x, Y: margin + pad_y };
      // soft drop shadow (CSS: 0 2px 6px rgba(0,0,0,.5)), two offset passes
      let shadow = self.ctx.CreateSolidColorBrush(&color([0.0, 0.0, 0.0, 0.22 * t.color[3]]), None)?;
      for (dx, dy) in [(0.0, 2.0), (0.0, 3.0)] {
        self.ctx.DrawTextLayout(Vector2 { X: origin.X + dx, Y: origin.Y + dy }, &layout, &shadow, D2D1_DRAW_TEXT_OPTIONS_NONE);
      }
      let brush = self.ctx.CreateSolidColorBrush(&color(t.color), None)?;
      self.ctx.DrawTextLayout(origin, &layout, &brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
      let r = self.ctx.EndDraw(None, None);
      self.ctx.SetTarget(None);
      r?;
      Ok(TextImage { tex, box_w, box_h, margin })
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn reads_css_colours() {
    assert_eq!(parse_color("#fff"), Some([1.0, 1.0, 1.0, 1.0]));
    assert_eq!(parse_color("#00000080").map(|c| (c[3] * 255.0).round()), Some(128.0));
    assert_eq!(parse_color("rgba(0, 0, 0, 0.5)"), Some([0.0, 0.0, 0.0, 0.5]));
    assert_eq!(parse_color(""), None);
    assert_eq!(family("'Arial Black', sans-serif"), "Arial Black");
    assert_eq!(family("system-ui, sans-serif"), "Segoe UI");
  }
}
