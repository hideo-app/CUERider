//! Direct3D 11 compositor of the output window: every layer (video, text, overlay) is
//! one textured quad, drawn back to front with its opacity (premultiplied alpha).
//! Video frames arrive as NV12 and are turned into RGB in the pixel shader.

use windows::core::{Interface, PCSTR};
use windows::Win32::Foundation::{DXGI_STATUS_OCCLUDED, HWND};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

const SHADER: &str = r#"
cbuffer C : register(b0) { float4 rect; float4 uv; float4 params; float4 color; float4 m0; float4 m1; float4 m2; float4 xf; };
struct V { float4 pos : SV_Position; float2 tex : TEXCOORD0; };
V vs(uint id : SV_VertexID) {
  float2 k = float2(id & 1, id >> 1);
  V o;
  // rect in pixels, turned by xf (cos, sin) around xf.zw, then to clip space (params.zw = size)
  float2 p = lerp(rect.xy, rect.zw, k);
  float2 d = p - xf.zw;
  p = xf.zw + float2(d.x * xf.x - d.y * xf.y, d.x * xf.y + d.y * xf.x);
  o.pos = float4(p.x / params.z * 2 - 1, 1 - p.y / params.w * 2, 0, 1);
  o.tex = lerp(uv.xy, uv.zw, k);
  return o;
}
Texture2D t0 : register(t0);
Texture2D t1 : register(t1);
SamplerState s0 : register(s0);
float4 ps(V i) : SV_Target {
  float a = params.x;
  if (params.y < 0.5) {
    float3 yuv = float3(t0.Sample(s0, i.tex).r, t1.Sample(s0, i.tex).rg);
    yuv = (yuv - float3(m0.w, 0.5, 0.5)) * float3(m1.w, m2.w, m2.w);
    float3 rgb = float3(dot(m0.xyz, yuv), dot(m1.xyz, yuv), dot(m2.xyz, yuv));
    return float4(saturate(rgb) * a, a);
  }
  if (params.y < 1.5) return t0.Sample(s0, i.tex) * a;
  return color * a;
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Consts {
  rect: [f32; 4],
  uv: [f32; 4],
  params: [f32; 4],
  color: [f32; 4],
  m0: [f32; 4],
  m1: [f32; 4],
  m2: [f32; 4],
  /// rotation: cos, sin, and the point it turns around (pixels)
  xf: [f32; 4],
}

/// a rectangle in window pixels
#[derive(Clone, Copy, Debug)]
pub struct Rect {
  pub x: f32,
  pub y: f32,
  pub w: f32,
  pub h: f32,
}

pub enum Source<'a> {
  Video(&'a VideoTex),
  Image(&'a ImageTex),
  /// premultiplied-free RGBA colour
  Color([f32; 4]),
}

pub struct Gpu {
  pub device: ID3D11Device,
  ctx: ID3D11DeviceContext,
  /// a window's swap chain, or (offscreen, for NDI) a texture read back each frame
  swap: Option<IDXGISwapChain1>,
  target: Option<ID3D11Texture2D>,
  staging: Option<ID3D11Texture2D>,
  rtv: Option<ID3D11RenderTargetView>,
  vs: ID3D11VertexShader,
  ps: ID3D11PixelShader,
  cb: ID3D11Buffer,
  sampler: ID3D11SamplerState,
  blend: ID3D11BlendState,
  raster: ID3D11RasterizerState,
  pub w: u32,
  pub h: u32,
  /// read-back copy for the Bus preview's thumbnails (made on first use, at the frame's size)
  thumb: Option<(ID3D11Texture2D, u32, u32)>,
}

fn compile(entry: &str, target: &str) -> windows::core::Result<Vec<u8>> {
  unsafe {
    let mut code = None;
    let mut errors = None;
    let entry = std::ffi::CString::new(entry).unwrap();
    let target = std::ffi::CString::new(target).unwrap();
    let r = D3DCompile(
      SHADER.as_ptr() as _,
      SHADER.len(),
      PCSTR::null(),
      None,
      None,
      PCSTR(entry.as_ptr() as _),
      PCSTR(target.as_ptr() as _),
      0,
      0,
      &mut code,
      Some(&mut errors),
    );
    if let Err(e) = r {
      if let Some(errors) = errors {
        let msg = std::slice::from_raw_parts(errors.GetBufferPointer() as *const u8, errors.GetBufferSize());
        log::error!("video shader: {}", String::from_utf8_lossy(msg));
      }
      return Err(e);
    }
    let code = code.unwrap();
    Ok(std::slice::from_raw_parts(code.GetBufferPointer() as *const u8, code.GetBufferSize()).to_vec())
  }
}

fn create_device() -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
  let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0];
  let mut last = windows::core::Error::empty();
  // hardware first, the software rasterizer if there is no usable GPU
  for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
    let mut device = None;
    let mut ctx = None;
    let r = unsafe {
      D3D11CreateDevice(None, driver, Default::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, Some(&levels), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut ctx))
    };
    match r {
      Ok(()) => return Ok((device.unwrap(), ctx.unwrap())),
      Err(e) => last = e,
    }
  }
  Err(last)
}

impl Gpu {
  /// drawing into a window
  pub fn new(hwnd: HWND, w: u32, h: u32) -> windows::core::Result<Gpu> {
    Self::create(Some(hwnd), w, h)
  }

  /// drawing into a texture of that size, read back with `read` (NDI)
  pub fn offscreen(w: u32, h: u32) -> windows::core::Result<Gpu> {
    Self::create(None, w, h)
  }

  fn create(hwnd: Option<HWND>, w: u32, h: u32) -> windows::core::Result<Gpu> {
    let (device, ctx) = create_device()?;
    let swap = match hwnd {
      Some(hwnd) => Some(Self::swap_chain(&device, hwnd, w, h)?),
      None => None,
    };
    Self::build(device, ctx, swap, w, h)
  }

  fn swap_chain(device: &ID3D11Device, hwnd: HWND, w: u32, h: u32) -> windows::core::Result<IDXGISwapChain1> {
    unsafe {
      let factory: IDXGIFactory2 = device.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()?;
      let desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: w.max(1),
        Height: h.max(1),
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
        AlphaMode: DXGI_ALPHA_MODE_UNSPECIFIED,
        Flags: 0,
        ..Default::default()
      };
      let swap = factory.CreateSwapChainForHwnd(device, hwnd, &desc, None, None)?;
      // full screen is a borderless window: no exclusive mode on Alt+Enter
      let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
      Ok(swap)
    }
  }

  fn build(device: ID3D11Device, ctx: ID3D11DeviceContext, swap: Option<IDXGISwapChain1>, w: u32, h: u32) -> windows::core::Result<Gpu> {
    unsafe {
      let vs_code = compile("vs", "vs_4_0")?;
      let ps_code = compile("ps", "ps_4_0")?;
      let mut vs = None;
      device.CreateVertexShader(&vs_code, None, Some(&mut vs))?;
      let mut ps = None;
      device.CreatePixelShader(&ps_code, None, Some(&mut ps))?;

      let mut cb = None;
      device.CreateBuffer(
        &D3D11_BUFFER_DESC { ByteWidth: std::mem::size_of::<Consts>() as u32, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() },
        None,
        Some(&mut cb),
      )?;
      let mut sampler = None;
      device.CreateSamplerState(
        &D3D11_SAMPLER_DESC {
          Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
          AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
          AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
          AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
          MaxLOD: f32::MAX,
          ..Default::default()
        },
        Some(&mut sampler),
      )?;
      let mut bd = D3D11_BLEND_DESC::default();
      bd.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: true.into(),
        SrcBlend: D3D11_BLEND_ONE,
        DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOp: D3D11_BLEND_OP_ADD,
        SrcBlendAlpha: D3D11_BLEND_ONE,
        DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
      };
      let mut blend = None;
      device.CreateBlendState(&bd, Some(&mut blend))?;
      let mut raster = None;
      device.CreateRasterizerState(
        &D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: true.into(), ..Default::default() },
        Some(&mut raster),
      )?;

      let mut gpu = Gpu {
        device,
        ctx,
        swap,
        target: None,
        staging: None,
        rtv: None,
        vs: vs.unwrap(),
        ps: ps.unwrap(),
        cb: cb.unwrap(),
        sampler: sampler.unwrap(),
        blend: blend.unwrap(),
        raster: raster.unwrap(),
        w: w.max(1),
        h: h.max(1),
        thumb: None,
      };
      gpu.make_target()?;
      Ok(gpu)
    }
  }

  fn make_target(&mut self) -> windows::core::Result<()> {
    unsafe {
      let back: ID3D11Texture2D = match &self.swap {
        Some(swap) => swap.GetBuffer(0)?,
        None => {
          let desc = D3D11_TEXTURE2D_DESC {
            Width: self.w,
            Height: self.h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
          };
          let mut tex = None;
          self.device.CreateTexture2D(&desc, None, Some(&mut tex))?;
          let staging_desc = D3D11_TEXTURE2D_DESC { Usage: D3D11_USAGE_STAGING, BindFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, ..desc };
          let mut staging = None;
          self.device.CreateTexture2D(&staging_desc, None, Some(&mut staging))?;
          self.staging = staging;
          let tex = tex.unwrap();
          self.target = Some(tex.clone());
          tex
        }
      };
      let mut rtv = None;
      self.device.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
      self.rtv = rtv;
    }
    Ok(())
  }

  /// a BGRA texture other processes can open (OBS plugin): the texture and its shared handle
  pub fn shared_texture(&self) -> windows::core::Result<(ID3D11Texture2D, u64)> {
    unsafe {
      let desc = D3D11_TEXTURE2D_DESC {
        Width: self.w,
        Height: self.h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        MiscFlags: D3D11_RESOURCE_MISC_SHARED.0 as u32,
        ..Default::default()
      };
      let mut tex = None;
      self.device.CreateTexture2D(&desc, None, Some(&mut tex))?;
      let tex = tex.unwrap();
      let handle = tex.cast::<IDXGIResource>()?.GetSharedHandle()?;
      Ok((tex, handle.0 as usize as u64))
    }
  }

  /// copy the frame just drawn into `dst` and wait for the GPU to finish it (another
  /// process reads it next)
  pub fn copy_to(&self, dst: &ID3D11Texture2D) -> bool {
    let Some(target) = &self.target else { return false };
    unsafe {
      self.ctx.CopyResource(dst, target);
      let mut query = None;
      if self.device.CreateQuery(&D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 }, Some(&mut query)).is_err() {
        self.ctx.Flush();
        return true;
      }
      let query = query.unwrap();
      self.ctx.End(&query);
      let start = std::time::Instant::now();
      loop {
        let mut done = windows::core::BOOL(0);
        let _ = self.ctx.GetData(&query, Some(&mut done as *mut _ as *mut _), std::mem::size_of::<windows::core::BOOL>() as u32, 0);
        if done.as_bool() || start.elapsed() > std::time::Duration::from_millis(100) {
          break;
        }
        std::thread::yield_now();
      }
    }
    true
  }

  /// the graphics card this device runs on (LUID)
  pub fn adapter_luid(&self) -> u64 {
    unsafe {
      self.device
        .cast::<IDXGIDevice>()
        .and_then(|d| d.GetAdapter())
        .and_then(|a| a.GetDesc())
        .map(|d| ((d.AdapterLuid.HighPart as u32 as u64) << 32) | d.AdapterLuid.LowPart as u64)
        .unwrap_or(0)
    }
  }

  /// the frame just drawn, as BGRA rows of `w * 4` bytes (offscreen only), alpha straight
  pub fn read(&self, out: &mut Vec<u8>) -> bool {
    let (Some(target), Some(staging)) = (&self.target, &self.staging) else { return false };
    unsafe {
      self.ctx.CopyResource(staging, target);
      let mut map = D3D11_MAPPED_SUBRESOURCE::default();
      if self.ctx.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut map)).is_err() {
        return false;
      }
      let row = self.w as usize * 4;
      out.clear();
      out.reserve(row * self.h as usize);
      for y in 0..self.h as usize {
        out.extend_from_slice(std::slice::from_raw_parts((map.pData as *const u8).add(y * map.RowPitch as usize), row));
      }
      self.ctx.Unmap(staging, 0);
    }
    // the compositor works premultiplied; NDI wants straight alpha
    for px in out.chunks_exact_mut(4) {
      let a = px[3];
      if a != 0 && a != 255 {
        let k = 255.0 / a as f32;
        for c in &mut px[..3] {
          *c = (*c as f32 * k).min(255.0) as u8;
        }
      }
    }
    true
  }

  /// the frame just drawn (before it is shown), shrunk to `tw` wide with its proportions:
  /// RGBA rows, the compositor's colours over black. For the Bus preview, a few times a second
  pub fn thumbnail(&mut self, tw: u32) -> Option<super::Thumb> {
    unsafe {
      let src: ID3D11Texture2D = match (&self.swap, &self.target) {
        (Some(swap), _) => swap.GetBuffer(0).ok()?,
        (None, Some(t)) => t.clone(),
        _ => return None,
      };
      let mut desc = D3D11_TEXTURE2D_DESC::default();
      src.GetDesc(&mut desc);
      let (w, h) = (desc.Width.max(1), desc.Height.max(1));
      if self.thumb.as_ref().map(|t| (t.1, t.2)) != Some((w, h)) {
        let sd = D3D11_TEXTURE2D_DESC { Usage: D3D11_USAGE_STAGING, BindFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, MiscFlags: 0, ..desc };
        let mut t = None;
        self.device.CreateTexture2D(&sd, None, Some(&mut t)).ok()?;
        self.thumb = Some((t?, w, h));
      }
      let staging = &self.thumb.as_ref()?.0;
      self.ctx.CopyResource(staging, &src);
      let mut map = D3D11_MAPPED_SUBRESOURCE::default();
      self.ctx.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut map)).ok()?;
      let out = shrink(map.pData as *const u8, map.RowPitch as usize, w, h, tw, false);
      self.ctx.Unmap(staging, 0);
      Some(out)
    }
  }

  pub fn resize(&mut self, w: u32, h: u32) {
    let (w, h) = (w.max(1), h.max(1));
    if (w, h) == (self.w, self.h) {
      return;
    }
    self.rtv = None;
    unsafe {
      self.ctx.OMSetRenderTargets(None, None);
      self.ctx.ClearState();
      self.ctx.Flush();
      if let Some(swap) = &self.swap {
        if let Err(e) = swap.ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0)) {
          log::error!("video output resize: {e}");
        }
      }
    }
    self.w = w;
    self.h = h;
    if let Err(e) = self.make_target() {
      log::error!("video output target: {e}");
    }
  }

  /// start a frame: black, or transparent (`clear` alpha 0, NDI with a key)
  pub fn begin(&self, clear: [f32; 4]) {
    let Some(rtv) = &self.rtv else { return };
    unsafe {
      self.ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
      self.ctx.ClearRenderTargetView(rtv, &clear);
      self.ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: self.w as f32, Height: self.h as f32, MinDepth: 0.0, MaxDepth: 1.0 }]));
      self.ctx.RSSetState(&self.raster);
      self.ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
      self.ctx.IASetInputLayout(None);
      self.ctx.VSSetShader(&self.vs, None);
      self.ctx.PSSetShader(&self.ps, None);
      self.ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
      self.ctx.OMSetBlendState(&self.blend, None, 0xffff_ffff);
      self.ctx.VSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
      self.ctx.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
    }
  }

  /// draw `src` into `dst` (window pixels), showing the part `uv` (0..1) of it
  pub fn draw(&self, src: Source, dst: Rect, uv: [f32; 4], opacity: f32) {
    self.draw_turned(src, dst, uv, opacity, 0.0, [0.0, 0.0]);
  }

  /// as `draw`, turned by `rot` radians (clockwise on screen) around `pivot` (pixels)
  pub fn draw_turned(&self, src: Source, dst: Rect, uv: [f32; 4], opacity: f32, rot: f32, pivot: [f32; 2]) {
    if opacity <= 0.001 || self.rtv.is_none() || dst.w <= 0.0 || dst.h <= 0.0 {
      return;
    }
    let (w, h) = (self.w as f32, self.h as f32);
    let mut c = Consts {
      rect: [dst.x, dst.y, dst.x + dst.w, dst.y + dst.h],
      uv,
      params: [opacity.min(1.0), 0.0, w, h],
      xf: [rot.cos(), rot.sin(), pivot[0], pivot[1]],
      ..Default::default()
    };
    let views: [Option<ID3D11ShaderResourceView>; 2] = match src {
      Source::Video(v) => {
        let (rows, off, ys, cs) = if v.bt709 {
          ([[1.0, 0.0, 1.5748], [1.0, -0.1873, -0.4681], [1.0, 1.8556, 0.0]], 0.0, 1.0, 1.0)
        } else {
          ([[1.0, 0.0, 1.402], [1.0, -0.344136, -0.714136], [1.0, 1.772, 0.0]], 0.0, 1.0, 1.0)
        };
        let (off, ys, cs) = if v.full_range { (off, ys, cs) } else { (16.0 / 255.0, 255.0 / 219.0, 255.0 / 224.0) };
        c.m0 = [rows[0][0], rows[0][1], rows[0][2], off];
        c.m1 = [rows[1][0], rows[1][1], rows[1][2], ys];
        c.m2 = [rows[2][0], rows[2][1], rows[2][2], cs];
        [Some(v.y_srv.clone()), Some(v.uv_srv.clone())]
      }
      Source::Image(t) => {
        c.params[1] = 1.0;
        [Some(t.srv.clone()), None]
      }
      Source::Color(col) => {
        c.params[1] = 2.0;
        c.color = col;
        [None, None]
      }
    };
    unsafe {
      self.ctx.UpdateSubresource(&self.cb, 0, None, &c as *const Consts as *const _, 0, 0);
      self.ctx.PSSetShaderResources(0, Some(&views));
      self.ctx.Draw(4, 0);
    }
  }

  /// show the frame; false while the window is hidden or covered (nothing waits for vsync)
  pub fn present(&self) -> bool {
    let Some(swap) = &self.swap else { return false };
    let hr = unsafe { swap.Present(1, DXGI_PRESENT(0)) };
    if hr == DXGI_STATUS_OCCLUDED {
      return false;
    }
    if hr.is_err() {
      log::error!("video output present: {:?}", hr);
      return false;
    }
    true
  }

  fn texture(&self, w: u32, h: u32, format: DXGI_FORMAT, bind: D3D11_BIND_FLAG) -> windows::core::Result<(ID3D11Texture2D, ID3D11ShaderResourceView)> {
    unsafe {
      let desc = D3D11_TEXTURE2D_DESC {
        Width: w.max(1),
        Height: h.max(1),
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (bind.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        ..Default::default()
      };
      let mut tex = None;
      self.device.CreateTexture2D(&desc, None, Some(&mut tex))?;
      let tex = tex.unwrap();
      let mut srv = None;
      self.device.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
      Ok((tex, srv.unwrap()))
    }
  }

  pub fn video_texture(&self, w: u32, h: u32) -> windows::core::Result<VideoTex> {
    let (y, y_srv) = self.texture(w, h, DXGI_FORMAT_R8_UNORM, D3D11_BIND_FLAG(0))?;
    let (uv, uv_srv) = self.texture(w / 2, h / 2, DXGI_FORMAT_R8G8_UNORM, D3D11_BIND_FLAG(0))?;
    Ok(VideoTex { y, uv, y_srv, uv_srv, w, h, bt709: true, full_range: false })
  }

  /// copy one NV12 frame (tightly packed rows) into the texture
  pub fn upload(&self, t: &mut VideoTex, data: &[u8], bt709: bool, full_range: bool) {
    let (w, h) = (t.w as usize, t.h as usize);
    if data.len() < w * h + w * (h / 2) {
      return;
    }
    t.bt709 = bt709;
    t.full_range = full_range;
    unsafe {
      self.ctx.UpdateSubresource(&t.y, 0, None, data.as_ptr() as _, w as u32, 0);
      self.ctx.UpdateSubresource(&t.uv, 0, None, data[w * h..].as_ptr() as _, w as u32, 0);
    }
  }

  /// a picture's premultiplied BGRA pixels into a texture of its size
  pub fn picture_texture(&self, w: u32, h: u32, data: &[u8]) -> windows::core::Result<ImageTex> {
    let (tex, srv) = self.texture(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_FLAG(0))?;
    unsafe { self.ctx.UpdateSubresource(&tex, 0, None, data.as_ptr() as _, w * 4, 0) };
    Ok(ImageTex { tex, srv, w, h })
  }

  /// a BGRA texture other code can draw into (text, via Direct2D)
  pub fn image_texture(&self, w: u32, h: u32) -> windows::core::Result<ImageTex> {
    let (tex, srv) = self.texture(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET)?;
    Ok(ImageTex { tex, srv, w, h })
  }
}

pub struct VideoTex {
  y: ID3D11Texture2D,
  uv: ID3D11Texture2D,
  y_srv: ID3D11ShaderResourceView,
  uv_srv: ID3D11ShaderResourceView,
  pub w: u32,
  pub h: u32,
  bt709: bool,
  full_range: bool,
}

pub struct ImageTex {
  pub tex: ID3D11Texture2D,
  srv: ID3D11ShaderResourceView,
  pub w: u32,
  pub h: u32,
}

#[cfg(test)]
mod tests {
  /// the shaders compile (they are compiled when an output opens: a mistake would only
  /// show then)
  #[test]
  fn shaders_compile() {
    super::compile("vs", "vs_4_0").expect("vertex shader");
    super::compile("ps", "ps_4_0").expect("pixel shader");
  }

  use super::{Gpu, Rect, Source};
  use crate::video::geometry::{place, Crop, GeoRamps, Geometry};

  const W: u32 = 160;
  const H: u32 = 90;

  /// draws a full-canvas picture placed by `g`, returns the BGRA pixels
  fn render(g: Geometry, src: impl Fn(&Gpu) -> (Source<'static>, [f32; 4])) -> Vec<u8> {
    let gpu = Gpu::offscreen(W, H).expect("Direct3D 11 device");
    gpu.begin([0.0, 0.0, 0.0, 1.0]);
    let (s, uv) = src(&gpu);
    let now = GeoRamps::new(g, false).at(std::time::Instant::now());
    let (rect, uv, rot, pivot) = place(Rect { x: 0.0, y: 0.0, w: W as f32, h: H as f32 }, uv, &now, W as f32, H as f32);
    gpu.draw_turned(s, rect, uv, 1.0, rot, pivot);
    let mut out = Vec::new();
    assert!(gpu.read(&mut out));
    out
  }

  /// red at a pixel (BGRA)
  fn red(px: &[u8], x: u32, y: u32) -> bool {
    let i = ((y * W + x) * 4) as usize;
    px[i + 2] > 200 && px[i + 1] < 50
  }

  fn red_source(_: &Gpu) -> (Source<'static>, [f32; 4]) {
    (Source::Color([1.0, 0.0, 0.0, 1.0]), [0.0, 0.0, 1.0, 1.0])
  }

  #[test]
  fn a_picture_lands_where_its_geometry_says() {
    // half size, a quarter right and down: the bottom-right quarter
    let px = render(Geometry { x: 25.0, y: 25.0, scale: 0.5, ..Default::default() }, red_source);
    assert!(red(&px, 120, 67) && red(&px, 82, 47) && red(&px, 158, 88));
    assert!(!red(&px, 40, 22) && !red(&px, 120, 22) && !red(&px, 40, 67) && !red(&px, 78, 44));
  }

  #[test]
  fn a_picture_turns_around_its_centre() {
    // a thin wide bar turned 90°: it stands upright through the centre
    let px = render(Geometry { scale: 1.0, scale_y: Some(0.1), rotation: 90.0, ..Default::default() }, red_source);
    assert!(red(&px, 80, 10) && red(&px, 80, 80) && red(&px, 80, 45));
    assert!(!red(&px, 20, 45) && !red(&px, 140, 45));
  }

  /// a real video frame (NV12): crop takes its texture coordinates, the left half black
  /// cut away leaves only white
  #[test]
  fn crop_of_a_video_frame_takes_its_texture_part() {
    let gpu = Gpu::offscreen(W, H).expect("Direct3D 11 device");
    let (fw, fh) = (64usize, 32usize);
    let mut tex = gpu.video_texture(fw as u32, fh as u32).unwrap();
    let mut data = vec![128u8; fw * fh + fw * fh / 2];
    for y in 0..fh {
      for x in 0..fw {
        data[y * fw + x] = if x < fw / 2 { 0 } else { 255 };
      }
    }
    gpu.upload(&mut tex, &data, true, true);
    let draw = |crop: f64| {
      gpu.begin([0.0, 0.0, 1.0, 1.0]);
      let now = GeoRamps::new(Geometry { crop: Crop { l: crop, ..Default::default() }, ..Default::default() }, false).at(std::time::Instant::now());
      let (rect, uv, rot, pivot) = place(Rect { x: 0.0, y: 0.0, w: W as f32, h: H as f32 }, [0.0, 0.0, 1.0, 1.0], &now, W as f32, H as f32);
      gpu.draw_turned(Source::Video(&tex), rect, uv, 1.0, rot, pivot);
      let mut out = Vec::new();
      assert!(gpu.read(&mut out));
      out
    };
    let px = |out: &Vec<u8>, x: u32| out[((45 * W + x) * 4) as usize..((45 * W + x) * 4 + 3) as usize].to_vec();
    // uncut: black left, white right
    let full = draw(0.0);
    assert!(px(&full, 20).iter().all(|v| *v < 30) && px(&full, 140).iter().all(|v| *v > 220));
    // left half cut: blue background left, the white right half where it was
    let cut = draw(50.0);
    assert_eq!(px(&cut, 20)[0], 255, "{:?}", px(&cut, 20));
    assert!(px(&cut, 20)[2] < 30);
    assert!(px(&cut, 140).iter().all(|v| *v > 220), "{:?}", px(&cut, 140));
  }

  #[test]
  fn crop_cuts_the_picture_not_moves_it() {
    let px = render(Geometry { crop: Crop { l: 50.0, r: 0.0, t: 0.0, b: 25.0 }, ..Default::default() }, red_source);
    assert!(red(&px, 120, 30) && red(&px, 82, 60));
    assert!(!red(&px, 40, 30) && !red(&px, 120, 80));
  }
}

/// a frame `read` back (BGRA rows of `w * 4`, straight alpha) as the Bus preview's thumbnail,
/// like `thumbnail` gives it: over black
pub fn thumbnail_of(frame: &[u8], w: u32, h: u32, tw: u32) -> Option<super::Thumb> {
  if w == 0 || h == 0 || frame.len() < w as usize * h as usize * 4 {
    return None;
  }
  Some(unsafe { shrink(frame.as_ptr(), w as usize * 4, w, h, tw, true) })
}

/// a BGRA frame (`pitch` bytes a row) shrunk to `tw` wide, as RGBA, each pixel the average of
/// the block it covers (alpha left opaque: premultiplied colours read as over black; a
/// `straight` alpha frame is premultiplied first)
unsafe fn shrink(data: *const u8, pitch: usize, w: u32, h: u32, tw: u32, straight: bool) -> super::Thumb {
  let tw = tw.clamp(1, w);
  let th = ((h as u64 * tw as u64) / w as u64).max(1) as u32;
  let mut out = vec![0u8; (tw * th * 4) as usize];
  for ty in 0..th {
    let (y0, y1) = ((ty * h / th) as usize, (((ty + 1) * h / th).max(ty * h / th + 1)) as usize);
    for tx in 0..tw {
      let (x0, x1) = ((tx * w / tw) as usize, (((tx + 1) * w / tw).max(tx * w / tw + 1)) as usize);
      // every other pixel of the block in each direction: plenty for a thumbnail
      let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
      let mut y = y0;
      while y < y1 {
        let row = data.add(y * pitch);
        let mut x = x0;
        while x < x1 {
          let p = row.add(x * 4);
          let a = if straight { *p.add(3) as u32 } else { 255 };
          b += *p as u32 * a / 255;
          g += *p.add(1) as u32 * a / 255;
          r += *p.add(2) as u32 * a / 255;
          n += 1;
          x += 2;
        }
        y += 2;
      }
      let o = ((ty * tw + tx) * 4) as usize;
      let n = n.max(1);
      out[o] = (r / n) as u8;
      out[o + 1] = (g / n) as u8;
      out[o + 2] = (b / n) as u8;
      out[o + 3] = 255;
    }
  }
  (tw, th, out)
}

#[cfg(test)]
mod thumb_tests {
  use super::shrink;

  #[test]
  fn shrinks_bgra_to_rgba_with_its_proportions() {
    // 4×2 BGRA: left half red, right half blue
    let mut px = Vec::new();
    for _y in 0..2 {
      for x in 0..4 {
        px.extend_from_slice(if x < 2 { &[0, 0, 255, 255] } else { &[255, 0, 0, 255] });
      }
    }
    let (w, h, out) = unsafe { shrink(px.as_ptr(), 16, 4, 2, 2, false) };
    assert_eq!((w, h), (2, 1));
    assert_eq!(&out[..4], &[255, 0, 0, 255], "left: red");
    assert_eq!(&out[4..], &[0, 0, 255, 255], "right: blue");
  }

  #[test]
  fn a_frame_read_back_shows_over_black() {
    // 2×1 BGRA, straight alpha: white at half, red opaque
    let px = [255, 255, 255, 128, 0, 0, 255, 255];
    let (w, h, out) = super::thumbnail_of(&px, 2, 1, 2).unwrap();
    assert_eq!((w, h), (2, 1));
    assert_eq!(&out[..4], &[128, 128, 128, 255]);
    assert_eq!(&out[4..], &[255, 0, 0, 255]);
    assert!(super::thumbnail_of(&px, 4, 1, 2).is_none(), "too short a frame");
  }
}
