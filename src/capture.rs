//! Capture en direct d'une zone de l'écran avec Windows.Graphics.Capture.
//!
//! La fenêtre de Ferrisdesk est exclue de la capture (WDA_EXCLUDEFROMCAPTURE),
//! donc on récupère ce qu'il y a *sous* elle : le fond d'écran, y compris
//! quand il est rendu par un programme de fonds animés.

use windows::core::{factory, Interface, Result};
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

pub struct Capture {
    ctx: ID3D11DeviceContext,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    staging: ID3D11Texture2D,
    /// Zone capturée, en pixels physiques relatifs au moniteur : x, y, largeur, hauteur.
    region: (i32, i32, u32, u32),
    /// Pixels BGRA de la zone (largeur * hauteur * 4).
    pub pixels: Vec<u8>,
    pub has_frame: bool,
}

impl Capture {
    pub fn new(monitor: HMONITOR, region: (i32, i32, u32, u32)) -> Result<Self> {
        unsafe {
            let mut d3d: Option<ID3D11Device> = None;
            let mut ctx: Option<ID3D11DeviceContext> = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d),
                None,
                Some(&mut ctx),
            )?;
            let d3d = d3d.unwrap();
            let ctx = ctx.unwrap();

            let dxgi: IDXGIDevice = d3d.cast()?;
            let device: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;

            let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
            let item: GraphicsCaptureItem = interop.CreateForMonitor(monitor)?;

            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                2,
                item.Size()?,
            )?;
            let session = pool.CreateCaptureSession(&item)?;
            let _ = session.SetIsCursorCaptureEnabled(false);
            // Windows 11 : pas de bordure jaune autour de l'écran.
            let _ = session.SetIsBorderRequired(false);

            let desc = D3D11_TEXTURE2D_DESC {
                Width: region.2,
                Height: region.3,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut staging: Option<ID3D11Texture2D> = None;
            d3d.CreateTexture2D(&desc, None, Some(&mut staging))?;

            session.StartCapture()?;

            Ok(Self {
                ctx,
                pool,
                session,
                staging: staging.unwrap(),
                region,
                pixels: vec![0; (region.2 * region.3 * 4) as usize],
                has_frame: false,
            })
        }
    }

    /// Récupère la dernière image disponible. Renvoie `true` si les pixels ont changé.
    pub fn poll(&mut self) -> bool {
        let mut latest: Option<Direct3D11CaptureFrame> = None;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            if let Some(old) = latest.replace(frame) {
                let _ = old.Close();
            }
        }
        let Some(frame) = latest else { return false };
        let ok = self.copy(&frame).is_ok();
        let _ = frame.Close();
        if ok {
            self.has_frame = true;
        }
        ok
    }

    fn copy(&mut self, frame: &Direct3D11CaptureFrame) -> Result<()> {
        unsafe {
            let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
            let tex: ID3D11Texture2D = access.GetInterface()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            tex.GetDesc(&mut desc);

            let (x, y, w, h) = self.region;
            let x0 = x.max(0) as u32;
            let y0 = y.max(0) as u32;
            let x1 = ((x + w as i32).max(0) as u32).min(desc.Width);
            let y1 = ((y + h as i32).max(0) as u32).min(desc.Height);
            if x1 <= x0 || y1 <= y0 {
                return Ok(());
            }
            let src_box = D3D11_BOX { left: x0, top: y0, front: 0, right: x1, bottom: y1, back: 1 };
            self.ctx.CopySubresourceRegion(
                &self.staging,
                0,
                (x0 as i32 - x) as u32,
                (y0 as i32 - y) as u32,
                0,
                &tex,
                0,
                Some(&src_box),
            );

            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let row = (w * 4) as usize;
            let base = mapped.pData as *const u8;
            for r in 0..h as usize {
                let src = std::slice::from_raw_parts(base.add(r * mapped.RowPitch as usize), row);
                self.pixels[r * row..(r + 1) * row].copy_from_slice(src);
            }
            self.ctx.Unmap(&self.staging, 0);
        }
        Ok(())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
