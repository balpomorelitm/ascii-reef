//! Direct3D 11 renderer (after the original saver's Metal one): draws the
//! character grid of a scene in one full-screen pass that looks every pixel
//! up in a glyph atlas.

use std::ffi::c_void;

use windows::core::{s, Interface, Result, PCSTR};
use windows::Win32::Foundation::{E_FAIL, HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, D2D1_FACTORY_OPTIONS, D2D1_FACTORY_TYPE_SINGLE_THREADED,
};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::{
    ID3DBlob, ID3DInclude, D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL,
    D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::{DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED};
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

use crate::atlas;
use crate::scene::ReefScene;

const SHADER: &str = include_str!("shader.hlsl");

/// How strong the halo around the characters is (the Metal renderer's 0.34).
const GLOW: f32 = 0.34;

/// The picture's colors: the reef's own, or one phosphor color, the way an
/// old monochrome terminal would show it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    Reef,
    Green,
    Amber,
    White,
}

impl Theme {
    pub const ALL: [Theme; 4] = [Theme::Reef, Theme::Green, Theme::Amber, Theme::White];

    pub fn name(self) -> &'static str {
        match self {
            Theme::Reef => "Reef",
            Theme::Green => "Green",
            Theme::Amber => "Amber",
            Theme::White => "White",
        }
    }

    /// The stored number; anything unknown is the reef's own colors.
    pub fn from_index(i: u32) -> Theme {
        Theme::ALL.get(i as usize).copied().unwrap_or_default()
    }

    pub fn index(self) -> u32 {
        Theme::ALL.iter().position(|&t| t == self).unwrap_or(0) as u32
    }

    pub fn from_name(s: &str) -> Option<Theme> {
        Theme::ALL.into_iter().find(|t| t.name().eq_ignore_ascii_case(s))
    }

    /// For the shader: the phosphor's color and 1, or all 0 for the reef's own colors.
    fn tint(self) -> [f32; 4] {
        match self {
            Theme::Reef => [0.0; 4],
            Theme::Green => [0.30, 1.0, 0.45, 1.0],
            Theme::Amber => [1.0, 0.68, 0.12, 1.0],
            Theme::White => [0.92, 0.95, 1.0, 1.0],
        }
    }
}

/// The device and everything every target shares.
pub struct Gpu {
    pub device: ID3D11Device,
    pub ctx: ID3D11DeviceContext,
    pub factory: IDXGIFactory2,
    pub d2d: ID2D1Factory,
    pub dwrite: IDWriteFactory,
    /// "hardware" or "WARP (software)"
    pub kind: &'static str,
    pub adapter: String,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    raster: ID3D11RasterizerState,
    uniforms: ID3D11Buffer,
}

fn create_device(driver: D3D_DRIVER_TYPE) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0];
    let mut device = None;
    let mut ctx = None;
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None::<*mut D3D_FEATURE_LEVEL>,
            Some(&mut ctx),
        )?;
    }
    match (device, ctx) {
        (Some(d), Some(c)) => Ok((d, c)),
        _ => Err(E_FAIL.into()),
    }
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    let r = unsafe {
        D3DCompile(
            SHADER.as_ptr() as *const c_void,
            SHADER.len(),
            s!("shader.hlsl"),
            None,
            None::<&ID3DInclude>,
            entry,
            target,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(e) = r {
        let msg = errors
            .map(|b| unsafe {
                let p = b.GetBufferPointer() as *const u8;
                String::from_utf8_lossy(std::slice::from_raw_parts(p, b.GetBufferSize())).into_owned()
            })
            .unwrap_or_default();
        return Err(windows::core::Error::new(e.code(), format!("shader: {msg}")));
    }
    let blob = code.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
    unsafe {
        let p = blob.GetBufferPointer() as *const u8;
        Ok(std::slice::from_raw_parts(p, blob.GetBufferSize()).to_vec())
    }
}

impl Gpu {
    /// A hardware device, or WARP when there is none (a VM, a remote
    /// session, a broken driver). `force_warp` skips the hardware try.
    pub fn new(force_warp: bool) -> Result<Gpu> {
        let (device, ctx, kind) = if force_warp {
            let (d, c) = create_device(D3D_DRIVER_TYPE_WARP)?;
            (d, c, "WARP (software)")
        } else {
            match create_device(D3D_DRIVER_TYPE_HARDWARE) {
                Ok((d, c)) => (d, c, "hardware"),
                Err(_) => {
                    let (d, c) = create_device(D3D_DRIVER_TYPE_WARP)?;
                    (d, c, "WARP (software)")
                }
            }
        };
        let dxgi: IDXGIDevice = device.cast()?;
        let adapter = unsafe { dxgi.GetAdapter()? };
        let factory: IDXGIFactory2 = unsafe { adapter.GetParent()? };
        let desc = unsafe { adapter.GetDesc()? };
        let name_len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        let adapter_name = String::from_utf16_lossy(&desc.Description[..name_len]);

        let vs_code = compile(s!("vs_main"), s!("vs_4_0"))?;
        let ps_code = compile(s!("ps_main"), s!("ps_4_0"))?;
        let mut vs = None;
        let mut ps = None;
        unsafe {
            device.CreateVertexShader(&vs_code, None, Some(&mut vs))?;
            device.CreatePixelShader(&ps_code, None, Some(&mut ps))?;
        }

        let sd = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MaxAnisotropy: 1,
            ComparisonFunc: D3D11_COMPARISON_NEVER,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        let mut sampler = None;
        unsafe { device.CreateSamplerState(&sd, Some(&mut sampler))? };

        // Direct3D culls counter-clockwise triangles by default and Metal
        // culls nothing; the full-screen triangle must never be culled.
        let rd = D3D11_RASTERIZER_DESC {
            FillMode: D3D11_FILL_SOLID,
            CullMode: D3D11_CULL_NONE,
            DepthClipEnable: true.into(),
            ..Default::default()
        };
        let mut raster = None;
        unsafe { device.CreateRasterizerState(&rd, Some(&mut raster))? };

        let bd = D3D11_BUFFER_DESC {
            ByteWidth: 64,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let mut uniforms = None;
        unsafe { device.CreateBuffer(&bd, None, Some(&mut uniforms))? };

        let opts = D2D1_FACTORY_OPTIONS::default();
        let d2d: ID2D1Factory = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, Some(&opts))? };
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };

        let missing = || windows::core::Error::from(E_FAIL);
        Ok(Gpu {
            device,
            ctx,
            factory,
            d2d,
            dwrite,
            kind,
            adapter: adapter_name,
            vs: vs.ok_or_else(missing)?,
            ps: ps.ok_or_else(missing)?,
            sampler: sampler.ok_or_else(missing)?,
            raster: raster.ok_or_else(missing)?,
            uniforms: uniforms.ok_or_else(missing)?,
        })
    }

    fn texture(&self, w: u32, h: u32, format: DXGI_FORMAT, bind: u32) -> Result<ID3D11Texture2D> {
        let d = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind,
            ..Default::default()
        };
        let mut t = None;
        unsafe { self.device.CreateTexture2D(&d, None, Some(&mut t))? };
        t.ok_or_else(|| E_FAIL.into())
    }

    pub(crate) fn srv(&self, t: &ID3D11Texture2D) -> Result<ID3D11ShaderResourceView> {
        let mut v = None;
        unsafe { self.device.CreateShaderResourceView(t, None, Some(&mut v))? };
        v.ok_or_else(|| E_FAIL.into())
    }

    pub(crate) fn render_texture(&self, w: u32, h: u32) -> Result<ID3D11Texture2D> {
        self.texture(
            w,
            h,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        )
    }

    fn rtv(&self, t: &ID3D11Texture2D) -> Result<ID3D11RenderTargetView> {
        let mut v = None;
        unsafe { self.device.CreateRenderTargetView(t, None, Some(&mut v))? };
        v.ok_or_else(|| E_FAIL.into())
    }
}

/// The cell width in pixels for a target of `w` by `h` pixels at display
/// scale `scale` and character size `size` (0.5 to 2.0); cells are twice as
/// tall. About 110 columns and 60 rows at the usual size, whichever asks for
/// smaller cells, and never under 4 pixels. That floor grows with a bigger
/// character size, so the preview box, which is always at the floor, still
/// shows bigger characters.
pub fn cell_width(w: u32, h: u32, scale: f64, size: f64) -> u32 {
    let s = scale.max(1.0);
    let (w_pt, h_pt) = (w as f64 / s, h as f64 / s);
    let cw_pt = (w_pt / 110.0).min(h_pt / 60.0 / 2.0);
    let least = (4.0 * size.max(1.0)).round() as u32;
    ((cw_pt * s * size).round() as u32).max(least)
}

/// Match the reference monitor's character size while bounding the total shared grid.
pub fn shared_cell_width(w: u32, h: u32, reference_w: u32, reference_h: u32, scale: f64, size: f64) -> u32 {
    const MAX_CANVAS_CELLS: f64 = 180_000.0;
    let limit = ((f64::from(w) * f64::from(h) / (2.0 * MAX_CANVAS_CELLS)).sqrt().ceil()) as u32;
    cell_width(reference_w, reference_h, scale, size).max(limit)
}

/// The rectangle of the canvas to draw in a window, in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Viewport {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// The character grid and its textures for a single window or a shared canvas.
pub struct Grid {
    pub cell_w: u32,
    pub cell_h: u32,
    pub cols: usize,
    pub rows: usize,
    pub target_w: u32,
    pub target_h: u32,
    pub font: String,
    /// the character size setting, 1.0 for the usual cells
    size: f64,
    origin_x: f32,
    origin_y: f32,
    atlas: Option<ID3D11ShaderResourceView>,
    cells: Option<(ID3D11Texture2D, ID3D11ShaderResourceView)>,
    glow: Option<(ID3D11Texture2D, ID3D11ShaderResourceView)>,
}

impl Default for Grid {
    fn default() -> Grid {
        Grid::new()
    }
}

impl Grid {
    pub fn new() -> Grid {
        Grid {
            cell_w: 0,
            cell_h: 0,
            cols: 0,
            rows: 0,
            target_w: 0,
            target_h: 0,
            font: String::new(),
            size: 1.0,
            origin_x: 0.0,
            origin_y: 0.0,
            atlas: None,
            cells: None,
            glow: None,
        }
    }

    pub fn cell_aspect(&self) -> f32 {
        if self.cell_w > 0 {
            self.cell_h as f32 / self.cell_w as f32
        } else {
            2.0
        }
    }

    /// The continuous grid row at a physical canvas coordinate.
    pub fn row_at(&self, y: i32) -> f32 {
        (y as f32 - self.origin_y) / self.cell_h.max(1) as f32
    }

    /// The continuous grid column at a physical canvas coordinate.
    pub fn column_at(&self, x: i32) -> f32 {
        (x as f32 - self.origin_x) / self.cell_w.max(1) as f32
    }

    /// Choose a cell size for a target of the given size in pixels and build
    /// the atlas for it. `scale` is the display scale (1.0 at 96 dpi) and
    /// `size` the character size setting (0.5 to 2.0, 1.0 for about 60 rows).
    /// Returns false if nothing changed.
    pub fn layout(&mut self, gpu: &Gpu, w: u32, h: u32, scale: f64, size: f64) -> Result<bool> {
        if w < 16 || h < 16 {
            return Ok(false);
        }
        let size = if size.is_finite() { size.clamp(0.5, 2.0) } else { 1.0 };
        let changed = size != self.size;
        let rebuilt = self.layout_canvas(gpu, w, h, cell_width(w, h, scale, size))?;
        self.size = size;
        Ok(changed || rebuilt)
    }

    /// Lay out a shared canvas at a cell width chosen for its displays.
    pub fn layout_canvas(&mut self, gpu: &Gpu, w: u32, h: u32, cell_w: u32) -> Result<bool> {
        if w < 16 || h < 16 {
            return Ok(false);
        }
        let cw = cell_w.max(1);
        if w == self.target_w && h == self.target_h && cw == self.cell_w && self.atlas.is_some() {
            return Ok(false);
        }
        let (wf, hf) = (w as f64, h as f64);
        let ch = cw * 2;
        let cols = (wf / cw as f64).ceil() as usize;
        let rows = (hf / ch as f64).ceil() as usize;
        let bind = D3D11_BIND_SHADER_RESOURCE.0 as u32;
        let cells = gpu.texture(cols as u32, rows as u32, DXGI_FORMAT_R8G8B8A8_UNORM, bind)?;
        let glow = gpu.texture(cols as u32, rows as u32, DXGI_FORMAT_R8G8B8A8_UNORM, bind)?;
        let (cells_view, glow_view) = (gpu.srv(&cells)?, gpu.srv(&glow)?);
        if cw != self.cell_w || self.atlas.is_none() {
            let (srv, font) = atlas::make(gpu, cw, ch)?;
            self.atlas = Some(srv);
            self.font = font;
        }
        self.target_w = w;
        self.target_h = h;
        self.cell_w = cw;
        self.cell_h = ch;
        self.cols = cols;
        self.rows = rows;
        self.origin_x = ((wf - (cols as f64 * cw as f64)) / 2.0).round() as f32;
        self.origin_y = ((hf - (rows as f64 * ch as f64)) / 2.0).round() as f32;
        self.cells = Some((cells, cells_view));
        self.glow = Some((glow, glow_view));
        Ok(true)
    }

    /// Upload a frame once for all of the canvas's views.
    pub fn upload_frame(&self, gpu: &Gpu, scene: &ReefScene) -> bool {
        let (Some((cells, _)), Some((glow, _))) = (&self.cells, &self.glow) else {
            return false;
        };
        let len = self.cols * self.rows * 4;
        if scene.cols != self.cols || scene.rows != self.rows || scene.cells.len() != len || scene.glow.len() != len {
            return false;
        }
        let pitch = (self.cols * 4) as u32;
        unsafe {
            gpu.ctx.UpdateSubresource(cells, 0, None, scene.cells.as_ptr() as *const c_void, pitch, 0);
            gpu.ctx.UpdateSubresource(glow, 0, None, scene.glow.as_ptr() as *const c_void, pitch, 0);
        }
        true
    }

    /// Draw one frame of `scene`, which must have been built for this grid.
    pub fn draw(&self, gpu: &Gpu, scene: &ReefScene, theme: Theme, rtv: &ID3D11RenderTargetView) -> bool {
        self.upload_frame(gpu, scene)
            && self.draw_cropped(
                gpu,
                scene.time,
                theme,
                rtv,
                Viewport { x: 0, y: 0, w: self.target_w, h: self.target_h },
            )
    }

    /// Draw the selected rectangle of the uploaded frame into a local target.
    pub fn draw_cropped(
        &self,
        gpu: &Gpu,
        time: f32,
        theme: Theme,
        rtv: &ID3D11RenderTargetView,
        viewport: Viewport,
    ) -> bool {
        let (Some(atlas), Some((_, cells)), Some((_, glow))) = (&self.atlas, &self.cells, &self.glow) else {
            return false;
        };
        if viewport.w == 0 || viewport.h == 0 {
            return false;
        }
        let tint = theme.tint();
        let u: [f32; 16] = [
            self.origin_x,
            self.origin_y,
            self.cell_w as f32,
            self.cell_h as f32,
            self.cols as f32,
            self.rows as f32,
            self.target_w as f32,
            self.target_h as f32,
            time,
            GLOW,
            viewport.x as f32,
            viewport.y as f32,
            tint[0],
            tint[1],
            tint[2],
            tint[3],
        ];
        let ctx = &gpu.ctx;
        unsafe {
            ctx.UpdateSubresource(&gpu.uniforms, 0, None, u.as_ptr() as *const c_void, 0, 0);
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            let vp = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: viewport.w as f32,
                Height: viewport.h as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            ctx.RSSetViewports(Some(&[vp]));
            ctx.RSSetState(&gpu.raster);
            ctx.OMSetBlendState(None, None, u32::MAX);
            ctx.OMSetDepthStencilState(None, 0);
            ctx.IASetInputLayout(None);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(&gpu.vs, None);
            ctx.PSSetShader(&gpu.ps, None);
            ctx.PSSetConstantBuffers(0, Some(&[Some(gpu.uniforms.clone())]));
            ctx.PSSetShaderResources(0, Some(&[Some(cells.clone()), Some(atlas.clone()), Some(glow.clone())]));
            ctx.PSSetSamplers(0, Some(&[Some(gpu.sampler.clone())]));
            ctx.Draw(3, 0);
        }
        true
    }
}

/// A window's swap chain.
pub struct WindowTarget {
    swap: IDXGISwapChain1,
    rtv: Option<ID3D11RenderTargetView>,
    pub w: u32,
    pub h: u32,
}

impl WindowTarget {
    pub fn new(gpu: &Gpu, hwnd: HWND, w: u32, h: u32) -> Result<WindowTarget> {
        let w = w.max(1);
        let h = h.max(1);
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w,
            Height: h,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            ..Default::default()
        };
        let swap = unsafe { gpu.factory.CreateSwapChainForHwnd(&gpu.device, hwnd, &desc, None, None)? };
        unsafe {
            // no exclusive full screen on Alt+Enter
            let _ = gpu.factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
        }
        let mut t = WindowTarget { swap, rtv: None, w, h };
        t.rtv = Some(t.make_rtv(gpu)?);
        Ok(t)
    }

    fn make_rtv(&self, gpu: &Gpu) -> Result<ID3D11RenderTargetView> {
        let back: ID3D11Texture2D = unsafe { self.swap.GetBuffer(0)? };
        gpu.rtv(&back)
    }

    pub fn resize(&mut self, gpu: &Gpu, w: u32, h: u32) -> Result<()> {
        let (w, h) = (w.max(1), h.max(1));
        if w == self.w && h == self.h {
            return Ok(());
        }
        self.rtv = None;
        unsafe {
            gpu.ctx.OMSetRenderTargets(None, None);
            gpu.ctx.ClearState();
            gpu.ctx.Flush();
            self.swap.ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
        }
        self.w = w;
        self.h = h;
        self.rtv = Some(self.make_rtv(gpu)?);
        Ok(())
    }

    pub fn rtv(&self) -> Option<&ID3D11RenderTargetView> {
        self.rtv.as_ref()
    }

    /// Fill with the water colour, for frames before the first scene.
    pub fn clear(&self, gpu: &Gpu) {
        if let Some(rtv) = &self.rtv {
            unsafe { gpu.ctx.ClearRenderTargetView(rtv, &[0.008, 0.012, 0.024, 1.0]) };
        }
    }

    /// Show the frame at the next vertical blank. Returns false when the
    /// device was lost and everything has to be built again.
    pub fn present(&self) -> bool {
        let hr = unsafe { self.swap.Present(1, DXGI_PRESENT(0)) };
        !(hr == DXGI_ERROR_DEVICE_REMOVED || hr == DXGI_ERROR_DEVICE_RESET)
    }
}

/// An off-screen target that can be read back (reef-render, tests).
pub struct Offscreen {
    tex: ID3D11Texture2D,
    staging: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    pub w: u32,
    pub h: u32,
}

impl Offscreen {
    pub fn new(gpu: &Gpu, w: u32, h: u32) -> Result<Offscreen> {
        let tex = gpu.render_texture(w, h)?;
        let rtv = gpu.rtv(&tex)?;
        let d = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut staging = None;
        unsafe { gpu.device.CreateTexture2D(&d, None, Some(&mut staging))? };
        Ok(Offscreen { tex, staging: staging.ok_or_else(|| windows::core::Error::from(E_FAIL))?, rtv, w, h })
    }

    pub fn rtv(&self) -> &ID3D11RenderTargetView {
        &self.rtv
    }

    /// The pixels, BGRA, top row first.
    pub fn read(&self, gpu: &Gpu) -> Result<Vec<u8>> {
        let mut out = vec![0u8; (self.w * self.h * 4) as usize];
        unsafe {
            gpu.ctx.CopyResource(&self.staging, &self.tex);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.ctx.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let row = (self.w * 4) as usize;
            for y in 0..self.h as usize {
                let src = (m.pData as *const u8).add(y * m.RowPitch as usize);
                std::ptr::copy_nonoverlapping(src, out.as_mut_ptr().add(y * row), row);
            }
            gpu.ctx.Unmap(&self.staging, 0);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_width_follows_the_character_size() {
        // a 1080p monitor at 96 dpi: 9 px cells at the usual size (214 x 60)
        assert_eq!(cell_width(1920, 1080, 1.0, 1.0), 9);
        assert_eq!(cell_width(1920, 1080, 1.0, 2.0), 18);
        assert_eq!(cell_width(1920, 1080, 1.0, 1.5), 14);
        // the preview box sits at the 4 px floor, but bigger sizes still show
        assert_eq!(cell_width(152, 112, 1.0, 1.0), 4);
        assert_eq!(cell_width(152, 112, 1.0, 0.5), 4);
        assert_eq!(cell_width(152, 112, 1.0, 1.5), 6);
        assert_eq!(cell_width(152, 112, 1.0, 2.0), 8);
        assert_eq!(cell_width(152, 112, 1.25, 2.0), 8);
    }

    #[test]
    fn canvas_crops_match_the_full_frame_pixel_for_pixel() {
        let gpu = Gpu::new(true).unwrap();
        let mut grid = Grid::new();
        let (width, height) = (337, 237);
        assert!(grid.layout_canvas(&gpu, width, height, 5).unwrap());
        assert!(!grid.layout_canvas(&gpu, width, height, 5).unwrap());
        assert!((grid.row_at(112) - 11.4).abs() < 1e-6);
        assert!((grid.column_at(23) - 5.0).abs() < 1e-6);
        let mut scene = ReefScene::new(grid.cols, grid.rows, grid.cell_aspect(), 7);
        scene.render();
        let full = Offscreen::new(&gpu, width, height).unwrap();
        assert!(grid.draw(&gpu, &scene, Theme::Reef, full.rtv()));
        let full_pixels = full.read(&gpu).unwrap();

        assert!(grid.upload_frame(&gpu, &scene));
        for viewport in [Viewport { x: 23, y: 0, w: 288, h: 112 }, Viewport { x: -3, y: 112, w: 346, h: 129 }] {
            let crop = Offscreen::new(&gpu, viewport.w, viewport.h).unwrap();
            assert!(grid.draw_cropped(&gpu, scene.time, Theme::Reef, crop.rtv(), viewport));
            let pixels = crop.read(&gpu).unwrap();
            for (index, pixel) in pixels.chunks_exact(4).enumerate() {
                let x = index as i32 % viewport.w as i32 + viewport.x;
                let y = index as i32 / viewport.w as i32 + viewport.y;
                if (0..width as i32).contains(&x) && (0..height as i32).contains(&y) {
                    let offset = (y as usize * width as usize + x as usize) * 4;
                    assert_eq!(pixel, &full_pixels[offset..offset + 4], "pixel at ({x}, {y})");
                } else {
                    assert_eq!(pixel, &[6, 3, 2, 255], "pixel outside the canvas at ({x}, {y})");
                }
            }
        }
    }
}
