//! The glass drawn with Direct3D 11, on the adapter that drives the strip's
//! screen. Its device is lent to the capture thread (`live::share`), so a
//! screen on that adapter reaches the glass as a GPU copy, never through RAM.
//! Same shaders as wgpu (`hlsl.rs`: naga's translation), same uniforms, same
//! passes: blur (down, across, along) and then the glass.
use std::cell::Cell;
use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, E_FAIL, HANDLE, HMODULE, HWND, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Interface, Result};

use super::{MARGIN, hlsl, live};

fn fail() -> windows::core::Error {
    windows::core::Error::from(E_FAIL)
}

/// fxc's two flag words: part of the fingerprint of the checked-in bytecode.
#[cfg(test)]
pub(crate) const FLAGS: (u32, u32) = (0, 0);

/// Compile HLSL for shader model 5 (`d3dcompiler_47.dll`): only to make the
/// checked-in bytecode (`hlsl.rs`).
#[cfg(test)]
pub(crate) fn compile(source: &str, entry: &str, target: &str) -> Result<Vec<u8>> {
    use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
    use windows::core::PCSTR;
    let entry = std::ffi::CString::new(entry).map_err(|_| fail())?;
    let target = std::ffi::CString::new(target).map_err(|_| fail())?;
    let (mut code, mut errors) = (None, None);
    let r = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            None,
            None,
            None,
            PCSTR(entry.as_ptr().cast()),
            PCSTR(target.as_ptr().cast()),
            FLAGS.0,
            FLAGS.1,
            &mut code,
            Some(&mut errors),
        )
    };
    let text = |b: &ID3DBlob| unsafe {
        std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize()).to_vec()
    };
    if let Err(e) = r {
        let why = errors.as_ref().map(|b| String::from_utf8_lossy(&text(b)).into_owned()).unwrap_or_default();
        crate::log::write(&format!("shader {entry:?} did not compile: {e} {why}"));
        #[cfg(test)]
        eprintln!("shader {entry:?} did not compile: {e} {why}");
        return Err(e);
    }
    code.as_ref().map(text).ok_or_else(fail)
}

/// Waits until the GPU has done what was queued: a fence and an event where the
/// driver has them (no spinning), else an event query polled.
pub(crate) struct GpuWait {
    fence: Option<(ID3D11Fence, ID3D11DeviceContext4, HANDLE)>,
    value: u64,
    query: ID3D11Query,
}

impl GpuWait {
    pub(crate) fn new(device: &ID3D11Device, context: &ID3D11DeviceContext) -> Result<Self> {
        let fence = unsafe {
            (|| -> Result<_> {
                let mut fence: Option<ID3D11Fence> = None;
                device.cast::<ID3D11Device5>()?.CreateFence(0, D3D11_FENCE_FLAG_NONE, &mut fence)?;
                let fence = fence.ok_or_else(fail)?;
                let context = context.cast::<ID3D11DeviceContext4>()?;
                let event = CreateEventW(None, false, false, None)?;
                Ok((fence, context, event))
            })()
            .ok()
        };
        let mut query = None;
        let desc = D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 };
        unsafe { device.CreateQuery(&desc, Some(&mut query))? };
        if fence.is_none() {
            crate::log::write("direct3d: no fence here, GPU waits poll an event query");
        }
        Ok(Self { fence, value: 0, query: query.ok_or_else(fail)? })
    }

    /// False if the GPU did not finish within `ms`.
    pub(crate) fn wait(&mut self, context: &ID3D11DeviceContext, ms: u32) -> bool {
        unsafe {
            if let Some((fence, context4, event)) = &self.fence {
                self.value += 1;
                if context4.Signal(fence, self.value).is_ok() {
                    context.Flush();
                    if fence.SetEventOnCompletion(self.value, *event).is_ok() {
                        // the event may still carry a timed-out wait's late signal:
                        // only the fence says whether this one is done
                        let until = std::time::Instant::now() + std::time::Duration::from_millis(u64::from(ms));
                        loop {
                            let left = until.saturating_duration_since(std::time::Instant::now());
                            let woke = WaitForSingleObject(*event, left.as_millis() as u32) == WAIT_OBJECT_0;
                            if fence.GetCompletedValue() >= self.value {
                                return true;
                            }
                            if !woke {
                                return false;
                            }
                        }
                    }
                }
            }
            context.End(&self.query);
            context.Flush();
            let until = std::time::Instant::now() + std::time::Duration::from_millis(u64::from(ms));
            loop {
                let mut done = 0i32;
                let r = context.GetData(&self.query, Some((&raw mut done).cast()), 4, 0);
                if r.is_err() {
                    return false;
                }
                if done != 0 {
                    return true;
                }
                if std::time::Instant::now() >= until {
                    return false;
                }
                std::thread::yield_now();
            }
        }
    }
}

impl Drop for GpuWait {
    fn drop(&mut self) {
        if let Some((_, _, event)) = &self.fence {
            let _ = unsafe { CloseHandle(*event) };
        }
    }
}

/// Take a shared texture's keyed mutex (key 0) within `ms`. Not the wrapped
/// `AcquireSync`: its time-out is a success code, which would read as taken.
pub(crate) fn acquire(key: &IDXGIKeyedMutex, ms: u32) -> bool {
    let hr = unsafe { (Interface::vtable(key).AcquireSync)(Interface::as_raw(key), 0, ms) };
    hr == windows::Win32::Foundation::S_OK
}

/// Gives a keyed mutex back when dropped.
pub(crate) struct Release<'a>(pub(crate) &'a IDXGIKeyedMutex);

impl Drop for Release<'_> {
    fn drop(&mut self) {
        let _ = unsafe { self.0.ReleaseSync(0) };
    }
}

/// Copy from a texture shared by the capture thread, under its keyed mutex.
fn copy_shared(context: &ID3D11DeviceContext, to: &ID3D11Texture2D, from: &ID3D11Texture2D) -> bool {
    let Ok(key) = from.cast::<IDXGIKeyedMutex>() else { return false };
    // held by the capture thread only while it queues a copy or a compare
    if !acquire(&key, 100) {
        crate::log::write("direct3d: a shared capture stayed locked");
        return false;
    }
    let _key = Release(&key);
    unsafe { context.CopyResource(to, from) };
    true
}

/// The adapter to draw on: the chosen make if it is here, else the one that
/// drives the screen, else the first. `adapters`: (PCI vendor, drives the screen).
fn pick(choice: usize, adapters: &[(u32, bool)]) -> Option<usize> {
    const VENDORS: [Option<u32>; 3] = [None, Some(0x1002), Some(0x10DE)];
    let forced = VENDORS.get(choice).copied().flatten();
    forced
        .and_then(|v| adapters.iter().position(|a| a.0 == v))
        .or_else(|| adapters.iter().position(|a| a.1))
        .or((!adapters.is_empty()).then_some(0))
}

unsafe fn adapter_for(hwnd: HWND, choice: usize) -> Result<IDXGIAdapter1> {
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut all = Vec::new();
        for adapter in (0..).map_while(|a| factory.EnumAdapters1(a).ok()) {
            let desc = adapter.GetDesc1()?;
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let drives = (0..)
                .map_while(|o| adapter.EnumOutputs(o).ok())
                .any(|o| o.GetDesc().is_ok_and(|d| d.Monitor == monitor));
            all.push((adapter, desc.VendorId, drives));
        }
        let keys: Vec<(u32, bool)> = all.iter().map(|a| (a.1, a.2)).collect();
        let i = pick(choice, &keys).ok_or_else(fail)?;
        Ok(all.swap_remove(i).0)
    }
}

struct Tex {
    tex: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    target: Option<ID3D11RenderTargetView>,
}

fn tex(d: &ID3D11Device, format: DXGI_FORMAT, w: u32, h: u32, render: bool) -> Result<Tex> {
    let bind = D3D11_BIND_SHADER_RESOURCE.0 | if render { D3D11_BIND_RENDER_TARGET.0 } else { 0 };
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w.max(1),
        Height: h.max(1),
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind as u32,
        ..Default::default()
    };
    unsafe {
        let mut t = None;
        d.CreateTexture2D(&desc, None, Some(&mut t))?;
        let tex = t.ok_or_else(fail)?;
        let mut view = None;
        d.CreateShaderResourceView(&tex, None, Some(&mut view))?;
        let mut target = None;
        if render {
            d.CreateRenderTargetView(&tex, None, Some(&mut target))?;
        }
        Ok(Tex { tex, view: view.ok_or_else(fail)?, target })
    }
}

/// A backdrop and its blur (as wgpu's `sharp` and `Frost`): `frost[0]` holds
/// the result.
struct Backdrop {
    sharp: Tex,
    frost: [Tex; 2],
}

impl Backdrop {
    fn new(d: &ID3D11Device, w: u32, h: u32) -> Result<Self> {
        // screen captures arrive as BGRA; the blur is RGBA, as in frost.rs
        let sharp = tex(d, DXGI_FORMAT_B8G8R8A8_UNORM, w, h, false)?;
        let (qw, qh) = ((w / 4).max(1), (h / 4).max(1));
        let frost = [tex(d, DXGI_FORMAT_R8G8B8A8_UNORM, qw, qh, true)?, tex(d, DXGI_FORMAT_R8G8B8A8_UNORM, qw, qh, true)?];
        Ok(Self { sharp, frost })
    }

    fn size(&self) -> (u32, u32) {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { self.sharp.tex.GetDesc(&mut desc) };
        (desc.Width, desc.Height)
    }
}

pub struct D3d {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    swap: IDXGISwapChain1,
    back: Option<ID3D11RenderTargetView>,
    size: (u32, u32),
    vs: ID3D11VertexShader,
    glass: ID3D11PixelShader,
    /// down, across, along
    blur: [ID3D11PixelShader; 3],
    raster: ID3D11RasterizerState,
    uniforms: ID3D11Buffer,
    mirror: ID3D11SamplerState,
    clamp: ID3D11SamplerState,
    live: Backdrop,
    labels: Tex,
    /// Set while dragged: one picture of the whole screen.
    still: Option<Backdrop>,
    blur_due: bool,
    wait: GpuWait,
    lost: Cell<bool>,
    on_lost: Box<dyn Fn(String)>,
    /// The capture thread takes textures from this device.
    shares: bool,
}

impl D3d {
    /// On the adapter that drives the window's screen (or the chosen make).
    pub fn new(window: &winit::window::Window, choice: usize, on_lost: impl Fn(String) + 'static) -> Result<Self> {
        let hwnd = live::hwnd(window).ok_or_else(fail)?;
        let size = window.inner_size();
        let size = (size.width.max(1), size.height.max(1));
        unsafe {
            let adapter = adapter_for(hwnd, choice)?;
            let (mut device, mut context) = (None, None);
            let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let (device, context): (ID3D11Device, ID3D11DeviceContext) = (device.ok_or_else(fail)?, context.ok_or_else(fail)?);
            // the capture thread opens its shared textures on this device
            let shares = true;
            device.cast::<IDXGIDevice1>()?.SetMaximumFrameLatency(1)?;
            let factory: IDXGIFactory2 = adapter.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: size.0,
                Height: size.1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                ..Default::default()
            };
            let swap = factory.CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)?;
            let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER | DXGI_MWA_NO_WINDOW_CHANGES);
            // the same full-target triangle as blur.wgsl's `vs`
            let mut vs = None;
            device.CreateVertexShader(hlsl::GLASS_VS, None, Some(&mut vs))?;
            let pixel = |code: &[u8]| -> Result<ID3D11PixelShader> {
                let mut ps = None;
                device.CreatePixelShader(code, None, Some(&mut ps))?;
                ps.ok_or_else(fail)
            };
            let glass = pixel(hlsl::GLASS_FS)?;
            let blur = [pixel(hlsl::BLUR_DOWN)?, pixel(hlsl::BLUR_ACROSS)?, pixel(hlsl::BLUR_ALONG)?];
            // one triangle over the target, whichever way it winds
            let rd = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                DepthClipEnable: true.into(),
                ..Default::default()
            };
            let mut raster = None;
            device.CreateRasterizerState(&rd, Some(&mut raster))?;
            let bd = D3D11_BUFFER_DESC {
                ByteWidth: size_of::<super::Globals>() as u32,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            };
            let mut uniforms = None;
            device.CreateBuffer(&bd, None, Some(&mut uniforms))?;
            // as wgpu's: glass mirror-repeat linear, blur clamp linear, no mips
            let sampler = |mode| -> Result<ID3D11SamplerState> {
                let sd = D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
                    AddressU: mode,
                    AddressV: mode,
                    AddressW: mode,
                    ComparisonFunc: D3D11_COMPARISON_NEVER,
                    MaxLOD: 32.0,
                    ..Default::default()
                };
                let mut s = None;
                device.CreateSamplerState(&sd, Some(&mut s))?;
                s.ok_or_else(fail)
            };
            let (mirror, clamp) = (sampler(D3D11_TEXTURE_ADDRESS_MIRROR)?, sampler(D3D11_TEXTURE_ADDRESS_CLAMP)?);
            let m = 2 * MARGIN as u32;
            let live_backdrop = Backdrop::new(&device, size.0 + m, size.1 + m)?;
            let labels = tex(&device, DXGI_FORMAT_R8G8B8A8_UNORM, size.0, size.1, false)?;
            let wait = GpuWait::new(&device, &context)?;
            let mut me = Self {
                device,
                context,
                swap,
                back: None,
                size,
                vs: vs.ok_or_else(fail)?,
                glass,
                blur,
                raster: raster.ok_or_else(fail)?,
                uniforms: uniforms.ok_or_else(fail)?,
                mirror,
                clamp,
                live: live_backdrop,
                labels,
                still: None,
                blur_due: false,
                wait,
                lost: Cell::new(false),
                on_lost: Box::new(on_lost),
                shares,
            };
            me.back = Some(me.back_view()?);
            if shares {
                live::share(Some(&me.device));
            }
            let name = String::from_utf16_lossy(&adapter.GetDesc1()?.Description);
            crate::log::write(&format!("direct3d 11 on {}, capture on the GPU: {shares}", name.trim_end_matches('\0')));
            Ok(me)
        }
    }

    fn back_view(&self) -> Result<ID3D11RenderTargetView> {
        unsafe {
            let back: ID3D11Texture2D = self.swap.GetBuffer(0)?;
            let mut view = None;
            self.device.CreateRenderTargetView(&back, None, Some(&mut view))?;
            view.ok_or_else(fail)
        }
    }

    /// Captures may come as textures of this device.
    pub fn takes_textures(&self) -> bool {
        self.shares && !self.lost()
    }

    fn lost(&self) -> bool {
        self.lost.get()
    }

    /// A call failed: if the device is gone, say so once; either way log it.
    fn failed(&self, what: &str, e: &windows::core::Error) {
        let removed = unsafe { self.device.GetDeviceRemovedReason() };
        if let Err(why) = removed {
            if !self.lost.replace(true) {
                live::share(None);
                (self.on_lost)(format!("{what}: {why}"));
            }
        } else {
            crate::log::write(&format!("direct3d {what} failed: {e}"));
        }
    }

    fn ok<T>(&self, what: &str, r: Result<T>) -> Option<T> {
        r.map_err(|e| self.failed(what, &e)).ok()
    }

    /// Draw over this picture of the whole screen until `thaw` (BGRA).
    pub fn freeze(&mut self, bgra: &[u8], w: u32, h: u32) {
        if self.lost() || bgra.len() != (w * h * 4) as usize {
            return;
        }
        let Some(b) = self.ok("freeze", Backdrop::new(&self.device, w, h)) else { return };
        unsafe { self.context.UpdateSubresource(&b.sharp.tex, 0, None, bgra.as_ptr().cast(), w * 4, 0) };
        self.run_blur(&b);
        self.still = Some(b);
    }

    /// `freeze`, from a texture of this device.
    pub fn freeze_texture(&mut self, t: &ID3D11Texture2D) -> bool {
        if self.lost() {
            return false;
        }
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { t.GetDesc(&mut desc) };
        let Some(b) = self.ok("freeze", Backdrop::new(&self.device, desc.Width, desc.Height)) else { return false };
        if !copy_shared(&self.context, &b.sharp.tex, t) {
            return false;
        }
        self.run_blur(&b);
        self.still = Some(b);
        true
    }

    pub fn thaw(&mut self) {
        self.still = None;
    }

    pub fn frozen(&self) -> bool {
        self.still.is_some()
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        self.size = (w.max(1), h.max(1));
        if self.lost() {
            return;
        }
        self.blur_due = false;
        self.still = None;
        unsafe {
            // the buffers can only be resized once nothing refers to them
            self.back = None;
            self.context.OMSetRenderTargets(None, None);
            self.context.Flush();
            let r = self.swap.ResizeBuffers(0, self.size.0, self.size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0));
            if self.ok("resize", r).is_none() {
                return;
            }
        }
        self.back = self.ok("back buffer", self.back_view());
        let m = 2 * MARGIN as u32;
        if let Some(b) = self.ok("backdrop", Backdrop::new(&self.device, self.size.0 + m, self.size.1 + m)) {
            self.live = b;
        }
        if let Some(l) = self.ok("labels", tex(&self.device, DXGI_FORMAT_R8G8B8A8_UNORM, self.size.0, self.size.1, false)) {
            self.labels = l;
        }
    }

    /// New pixels from behind the window (BGRA, frame size plus `MARGIN`).
    pub fn backdrop(&mut self, bgra: &[u8]) {
        if self.lost() {
            return;
        }
        let _time = crate::log::stage("backdrop upload");
        let (w, h) = self.live.size();
        if bgra.len() != (w * h * 4) as usize {
            return;
        }
        unsafe { self.context.UpdateSubresource(&self.live.sharp.tex, 0, None, bgra.as_ptr().cast(), w * 4, 0) };
        self.blur_due = true;
    }

    /// New pixels from behind the window, as a texture of this device. False if
    /// they could not be copied: they have to come again.
    pub fn backdrop_texture(&mut self, t: &ID3D11Texture2D) -> bool {
        if self.lost() {
            return true;
        }
        let _time = crate::log::stage("backdrop gpu copy");
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { t.GetDesc(&mut desc) };
        if (desc.Width, desc.Height) != self.live.size() {
            return true;
        }
        let copied = copy_shared(&self.context, &self.live.sharp.tex, t);
        self.blur_due |= copied;
        copied
    }

    /// Text, frame sized RGBA.
    pub fn ink(&self, rgba: &[u8]) {
        // against the texture's own size: after a failed resize it is still the old one
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { self.labels.tex.GetDesc(&mut desc) };
        if self.lost() || !fills(rgba.len(), desc.Width, desc.Height) {
            return;
        }
        let _time = crate::log::stage("text upload");
        unsafe { self.context.UpdateSubresource(&self.labels.tex, 0, None, rgba.as_ptr().cast(), desc.Width * 4, 0) };
    }

    pub fn globals(&self, origin: [f32; 2], screen: [f32; 2], scale: f32, look: super::Look) {
        if self.lost() {
            return;
        }
        let g = super::uniforms(self.size, self.still.is_some(), origin, screen, scale, look);
        unsafe { self.context.UpdateSubresource(&self.uniforms, 0, None, std::ptr::from_ref(&g).cast(), 0, 0) };
    }

    /// One full-target triangle with `ps`.
    fn pass(&self, ps: &ID3D11PixelShader, views: [Option<ID3D11ShaderResourceView>; 4], target: &ID3D11RenderTargetView, (w, h): (u32, u32), sampler: &ID3D11SamplerState, slot: u32) {
        let c = &self.context;
        unsafe {
            // a texture cannot be read and written at once
            c.PSSetShaderResources(0, Some(&[None, None, None, None]));
            c.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            c.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: w as f32, Height: h as f32, MaxDepth: 1.0, ..Default::default() }]));
            c.RSSetState(&self.raster);
            c.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.IASetInputLayout(None);
            c.VSSetShader(&self.vs, None);
            c.PSSetShader(ps, None);
            c.PSSetConstantBuffers(0, Some(&[Some(self.uniforms.clone())]));
            c.PSSetSamplers(slot, Some(&[Some(sampler.clone())]));
            c.PSSetShaderResources(0, Some(&views));
            c.Draw(3, 0);
            c.PSSetShaderResources(0, Some(&[None, None, None, None]));
        }
    }

    /// sharp -> frost[0] (shrink) -> frost[1] (across) -> frost[0] (along)
    fn run_blur(&self, b: &Backdrop) {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { b.frost[0].tex.GetDesc(&mut desc) };
        let q = (desc.Width, desc.Height);
        let steps = [(&b.sharp, &b.frost[0]), (&b.frost[0], &b.frost[1]), (&b.frost[1], &b.frost[0])];
        for (ps, (from, to)) in self.blur.iter().zip(steps) {
            let Some(target) = &to.target else { return };
            // blur.wgsl: src t0, samp s1
            self.pass(ps, [Some(from.view.clone()), None, None, None], target, q, &self.clamp, 1);
        }
    }

    fn encode(&mut self, target: &ID3D11RenderTargetView) {
        if std::mem::take(&mut self.blur_due) {
            self.run_blur(&self.live);
        }
        let b = self.still.as_ref().unwrap_or(&self.live);
        // glass.wgsl: G b0, wall t1, frosted t2, labels t3, samp s4
        let views = [None, Some(b.sharp.view.clone()), Some(b.frost[0].view.clone()), Some(self.labels.view.clone())];
        self.pass(&self.glass, views, target, self.size, &self.mirror, 4);
    }

    pub fn draw(&mut self) {
        if self.lost() {
            return;
        }
        let _time = crate::log::stage("draw+present");
        if self.back.is_none() {
            self.back = self.ok("back buffer", self.back_view());
        }
        let Some(back) = self.back.clone() else { return };
        self.encode(&back);
        let r = unsafe { self.swap.Present(0, DXGI_PRESENT(0)) };
        if r.is_err() {
            self.failed("present", &windows::core::Error::from(r));
            return;
        }
        if crate::log::timing() {
            let _gpu = crate::log::stage("wait for GPU");
            self.wait();
        }
    }

    /// Until the GPU has done all that was handed to it.
    pub fn wait(&mut self) {
        if !self.lost() && !self.wait.wait(&self.context, 1000) {
            crate::log::write("direct3d: GPU did not finish within 1 s");
        }
    }

    /// The frame as a BMP: the window is hidden from screenshots.
    pub fn dump(&mut self, path: &Path) -> Option<()> {
        if self.lost() {
            return None;
        }
        let (w, h) = self.size;
        let target = self.ok("dump", tex(&self.device, DXGI_FORMAT_B8G8R8A8_UNORM, w, h, true))?;
        self.encode(target.target.as_ref()?);
        let desc = D3D11_TEXTURE2D_DESC {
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
        let mut bmp = super::bmp_header(w, h);
        unsafe {
            let mut staging = None;
            self.ok("dump", self.device.CreateTexture2D(&desc, None, Some(&mut staging)))?;
            let staging = staging?;
            self.context.CopyResource(&staging, &target.tex);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.ok("dump", self.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map)))?;
            for y in 0..h as usize {
                let line = std::slice::from_raw_parts(map.pData.cast::<u8>().add(y * map.RowPitch as usize), w as usize * 4);
                for p in line.chunks_exact(4) {
                    bmp.extend_from_slice(&[p[0], p[1], p[2], 255]);
                }
            }
            self.context.Unmap(&staging, 0);
        }
        std::fs::write(path, bmp).ok()
    }
}

impl Drop for D3d {
    fn drop(&mut self) {
        if self.shares {
            live::share(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AMD: u32 = 0x1002;
    const NV: u32 = 0x10DE;

    #[test]
    fn draws_on_the_screens_adapter_unless_a_make_is_chosen() {
        let a = [(AMD, false), (NV, true)];
        assert_eq!(pick(0, &a), Some(1));
        assert_eq!(pick(1, &a), Some(0));
        assert_eq!(pick(2, &[(AMD, true), (NV, false)]), Some(1));
        // a make not here: the screen's
        assert_eq!(pick(2, &[(AMD, false), (0x8086, true)]), Some(1));
        // no adapter drives it (a screen just changed): the first
        assert_eq!(pick(0, &[(AMD, false), (NV, false)]), Some(0));
        assert_eq!(pick(0, &[]), None);
    }
}


/// Whether `bytes` of BGRA or RGBA fill a `w` by `h` texture.
fn fills(bytes: usize, w: u32, h: u32) -> bool {
    bytes == w as usize * h as usize * 4
}

#[cfg(test)]
mod size_tests {
    #[test]
    fn text_is_only_uploaded_when_it_fills_the_texture() {
        // a shrunken buffer after a failed resize must not be read as the old size
        assert!(super::fills(4 * 6, 3, 2));
        assert!(!super::fills(4 * 4, 3, 2));
    }
}
