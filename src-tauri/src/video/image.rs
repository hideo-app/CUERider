//! Still pictures for Video cues (PNG, JPEG, GIF's first frame, BMP, TIFF, WebP with its
//! codec): decoded with WIC, off the output's thread, into premultiplied BGRA.

use windows::core::HSTRING;
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};

/// largest side kept (Direct3D 11 takes 16384; bigger pictures are scaled down)
const MAX_SIDE: u32 = 8192;

/// a decoded picture: width, height, premultiplied BGRA rows (width × 4 bytes each)
pub struct Picture {
  pub w: u32,
  pub h: u32,
  pub data: Vec<u8>,
}

pub fn load(path: &str) -> Result<Picture, String> {
  unsafe {
    // this thread's COM (a fresh thread each time: initialising twice is harmless)
    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(|e| e.message())?;
    let dec = f.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).map_err(|e| e.message())?;
    let frame = dec.GetFrame(0).map_err(|e| e.message())?;
    let (mut w, mut h) = (0u32, 0u32);
    frame.GetSize(&mut w, &mut h).map_err(|e| e.message())?;
    if w == 0 || h == 0 {
      return Err("empty picture".into());
    }
    let mut src: IWICBitmapSource = frame.into();
    if w > MAX_SIDE || h > MAX_SIDE {
      let s = MAX_SIDE as f64 / w.max(h) as f64;
      let (nw, nh) = (((w as f64 * s).round() as u32).max(1), ((h as f64 * s).round() as u32).max(1));
      let scaler = f.CreateBitmapScaler().map_err(|e| e.message())?;
      scaler.Initialize(&src, nw, nh, WICBitmapInterpolationModeFant).map_err(|e| e.message())?;
      src = scaler.into();
      (w, h) = (nw, nh);
    }
    let conv = f.CreateFormatConverter().map_err(|e| e.message())?;
    conv
      .Initialize(&src, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)
      .map_err(|e| e.message())?;
    let mut data = vec![0u8; (w * h * 4) as usize];
    conv.CopyPixels(std::ptr::null(), w * 4, &mut data).map_err(|e| e.message())?;
    Ok(Picture { w, h, data })
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn decodes_a_bmp() {
    // 2 × 1 pixels, 24-bit: blue, red (rows bottom-up, padded to 4 bytes)
    let mut bmp = vec![0u8; 0];
    let pixels: [u8; 8] = [255, 0, 0, 0, 0, 255, 0, 0];
    let size = 54 + pixels.len() as u32;
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&size.to_le_bytes());
    bmp.extend_from_slice(&[0, 0, 0, 0]);
    bmp.extend_from_slice(&54u32.to_le_bytes());
    bmp.extend_from_slice(&40u32.to_le_bytes());
    bmp.extend_from_slice(&2i32.to_le_bytes());
    bmp.extend_from_slice(&1i32.to_le_bytes());
    bmp.extend_from_slice(&1u16.to_le_bytes());
    bmp.extend_from_slice(&24u16.to_le_bytes());
    bmp.extend_from_slice(&[0u8; 24]);
    bmp.extend_from_slice(&pixels);
    let p = std::env::temp_dir().join("cuerider-image-test.bmp");
    std::fs::write(&p, &bmp).unwrap();
    let pic = load(p.to_str().unwrap()).unwrap();
    assert_eq!((pic.w, pic.h), (2, 1));
    // BGRA: blue then red, opaque
    assert_eq!(&pic.data, &[255, 0, 0, 255, 0, 0, 255, 255]);
  }
}
