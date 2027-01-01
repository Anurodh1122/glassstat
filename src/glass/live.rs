//! Live backdrop: the capture part of the dock app `live.rs`, unchanged.
#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{E_FAIL, POINT, HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::core::Interface;
use windows::Win32::UI::WindowsAndMessaging::{
    SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

pub(crate) fn hwnd(window: &Window) -> Option<HWND> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
        _ => None,
    }
}

/// Hide the window from screen captures, or show it again. Returns success.
pub fn exclude(window: &Window, on: bool) -> bool {
    let affinity = if on { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
    hwnd(window).is_some_and(|h| unsafe { SetWindowDisplayAffinity(h, affinity) }.is_ok())
}

/// Cut the window to a rounded rectangle so clicks outside it go to what is
/// behind; `None` restores the full rectangle.
pub fn clip(window: &Window, shape: Option<([i32; 4], i32)>) {
    let Some(h) = hwnd(window) else { return };
    unsafe {
        // the glass's corners are a squircle, which no rounded rectangle follows
        let region = shape.map(|([x, y, w, h], r)| CreatePolygonRgn(&squircle([x, y, w, h], r), WINDING));
        // the system owns the region after this call
        SetWindowRgn(h, region, true);
    }
}

/// The "corner" setting (the superellipse's order), as f32 bits.
static CORNER: AtomicU32 = AtomicU32::new(0x404c_cccd); // 3.2

pub fn set_corner(k: f32) {
    CORNER.store(k.to_bits(), Ordering::Relaxed);
}

/// The outline of a rectangle with squircle corners of radius `r`, as drawn by
/// the shader (a superellipse of the same order).
fn squircle([x, y, w, h]: [i32; 4], r: i32) -> Vec<POINT> {
    const STEPS: i32 = 16;
    let k = f32::from_bits(CORNER.load(Ordering::Relaxed));
    let r = r.clamp(0, w.min(h) / 2) as f32;
    let (left, top, right, bottom) = (x as f32, y as f32, (x + w) as f32, (y + h) as f32);
    let corners = [
        (right - r, top + r, 1.0, -1.0, true),
        (right - r, bottom - r, 1.0, 1.0, false),
        (left + r, bottom - r, -1.0, 1.0, true),
        (left + r, top + r, -1.0, -1.0, false),
    ];
    let mut out = Vec::with_capacity(4 * (STEPS as usize + 1));
    for (cx, cy, sx, sy, from_top) in corners {
        for i in 0..=STEPS {
            let t = std::f32::consts::FRAC_PI_2 * i as f32 / STEPS as f32;
            let (a, b) = (t.sin().powf(2.0 / k), t.cos().max(0.0).powf(2.0 / k));
            let (u, v) = if from_top { (a, b) } else { (b, a) };
            out.push(POINT { x: (cx + sx * r * u).round() as i32, y: (cy + sy * r * v).round() as i32 });
        }
    }
    out
}

/// The screen as Desktop Duplication delivers it. One worker thread per
/// process owns the duplication and its D3D11 device: it sleeps in
/// AcquireNextFrame, keeps the newest frame on the GPU and reads back only the
/// capture regions that a frame's dirty or move rectangles touch. The UI
/// thread never waits on the GPU; `set_waker` tells it when pixels are ready.
struct Desktop {
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    /// The renderer's device when it is on this adapter (see `share`): frames
    /// can be handed over on the GPU.
    renderer: Option<ID3D11Device>,
    output: IDXGIOutput1,
    /// None only if reopening it failed: the next `update` reports it lost.
    duplication: Option<IDXGIOutputDuplication>,
    /// A copy of the screen, current only inside `fresh` (see `plan`).
    image: ID3D11Texture2D,
    fresh: Option<Rect>,
    /// When the last frame that changed much of the screen came.
    big: Option<Instant>,
    /// A read waits since then for pixels `image` does not hold.
    waiting: Option<Instant>,
    reopened: Option<Instant>,
    /// When the duplication was last started.
    started: Instant,
    /// When a region was last on this display.
    wanted: Instant,
    width: i32,
    height: i32,
    /// Where this display sits on the desktop.
    left: i32,
    top: i32,
    /// Counts new frames.
    generation: u64,
    /// When Windows showed the newest frame (performance counter).
    presented: i64,
    /// What the newest frame changed, as [left, top, right, bottom].
    changed: Vec<[i32; 4]>,
    /// The change list was unavailable: treat the whole screen as changed.
    everything: bool,
    dirty: Vec<RECT>,
    moves: Vec<DXGI_OUTDUPL_MOVE_RECT>,
}

fn texture(device: &ID3D11Device, width: i32, height: i32, staging: bool) -> Option<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width as u32,
        Height: height as u32,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: if staging { D3D11_USAGE_STAGING } else { D3D11_USAGE_DEFAULT },
        CPUAccessFlags: if staging { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
        ..Default::default()
    };
    let mut out = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut out)) }.ok()?;
    out
}

/// [left, top, right, bottom].
type Rect = [i32; 4];

fn overlap(a: Rect, b: Rect) -> Option<Rect> {
    let r = [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])];
    (r[0] < r[2] && r[1] < r[3]).then_some(r)
}

fn contains(outer: Rect, inner: Rect) -> bool {
    outer[0] <= inner[0] && outer[1] <= inner[1] && outer[2] >= inner[2] && outer[3] >= inner[3]
}

/// The smallest rectangle holding both.
fn around(a: Option<Rect>, b: Rect) -> Rect {
    a.map_or(b, |a| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
}

fn area(r: Rect) -> i64 {
    i64::from(r[2] - r[0]) * i64::from(r[3] - r[1])
}

/// The screen rectangle of a capture region.
fn region((x, y): (i32, i32), (w, h): (i32, i32)) -> Rect {
    [x, y, x.saturating_add(w), y.saturating_add(h)]
}

/// The screen with most of the capture region on it.
fn best_screen(screens: &[Rect], at: (i32, i32), size: (i32, i32)) -> Option<usize> {
    let r = region(at, size);
    let on = |i: usize| overlap(screens[i], r).map_or(0, area);
    (0..screens.len()).rev().max_by_key(|&i| on(i)).filter(|&i| on(i) > 0)
}

/// How long after a large change the screen counts as still streaming.
const STREAM: Duration = Duration::from_millis(500);
/// How long a read waits for a new frame before the duplication is reopened,
/// which gives a whole frame at once; and how often that may happen.
const REFILL: Duration = Duration::from_millis(50);
const REOPEN_GAP: Duration = Duration::from_secs(1);
/// The duplication is started afresh this often, so that a change it never
/// reported cannot stay on the glass.
const REFRESH: Duration = Duration::from_secs(5);

fn refresh_due(age: Duration) -> bool {
    age >= REFRESH
}

/// The capture thread has work and has not moved on for too long.
fn hung(step: u8, quiet: Duration) -> bool {
    step != 0 && quiet >= Duration::from_secs(10)
}

/// A picture not drawn for this long is worth a line in the log.
const LATE: Duration = Duration::from_secs(2);

/// Read only because it was time to look again: Windows reported no change
/// there, so a difference found now was never reported.
fn only_due(want: bool, moved: bool, touched: bool, owed: bool) -> bool {
    !(want || moved || touched || owed)
}

/// One line about a glass that fell behind the screen, not more than twice a
/// minute for each cause.
fn note(last: &Mutex<Option<Instant>>, line: &str) {
    let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_none_or(|t| t.elapsed() >= Duration::from_secs(30)) {
        *last = Some(Instant::now());
        crate::log::write(line);
    }
}

static NOTED_LATE: Mutex<Option<Instant>> = Mutex::new(None);
static NOTED_UNREPORTED: Mutex<Option<Instant>> = Mutex::new(None);

/// Pictures the UI has taken, for `Rates`.
static DRAWN: AtomicU32 = AtomicU32::new(0);
const RATE_SPAN: Duration = Duration::from_secs(10);

/// How the glass kept up over one span, to find where video frames are lost.
#[derive(Default)]
struct Rates {
    /// Screen frames that changed something behind the glass.
    changed: u32,
    /// Pictures read and handed to the UI.
    read: u32,
    slowest: Duration,
}

impl Rates {
    /// Only for a moving picture: a still screen says nothing.
    fn line(&self, drawn: u32, span: Duration) -> Option<String> {
        let per = |n: u32| f64::from(n) / span.as_secs_f64();
        (per(self.read) >= 5.0).then(|| {
            format!(
                "moving picture behind: {:.0} changes/s, {:.0} read/s, {:.0} drawn/s, slowest read {:.0?}",
                per(self.changed),
                per(self.read),
                per(drawn),
                self.slowest
            )
        })
    }
}

/// The screens capture can read (rotated ones are left out); None until listed.
static CAPTURED: Mutex<Option<Vec<Rect>>> = Mutex::new(None);

fn captured() -> MutexGuard<'static, Option<Vec<Rect>>> {
    CAPTURED.lock().unwrap_or_else(|e| e.into_inner())
}

/// The strip (the middle of the region, which has a margin) is on no screen that
/// capture reads: only GDI can show it.
fn uncaptured(screens: Option<&[Rect]>, at: (i32, i32), size: (i32, i32)) -> bool {
    let (x, y) = (at.0 + size.0 / 2, at.1 + size.1 / 2);
    screens.is_some_and(|s| !s.iter().any(|r| x >= r[0] && x < r[2] && y >= r[1] && y < r[3]))
}

/// Why nobody can see the strip, as bits; 0: it can be seen.
static AWAY: AtomicU8 = AtomicU8::new(0);
pub const LOCKED: u8 = 1;
pub const DISPLAY_OFF: u8 = 2;

pub fn away() -> bool {
    AWAY.load(Ordering::SeqCst) != 0
}

/// Capture and sampling stop while any reason holds.
pub fn set_away(why: u8, on: bool) {
    if on {
        AWAY.fetch_or(why, Ordering::SeqCst);
    } else {
        AWAY.fetch_and(!why, Ordering::SeqCst);
    }
    // under the lock, so the worker cannot miss it between looking and sleeping
    let _slots = slots();
    SHARED.signal.notify_all();
}

/// Whether the capture thread has nothing to do.
fn rests(away: bool, reading: bool) -> bool {
    away || !reading
}

/// How long to wait for a frame, in ms. Longer than 10 only with one screen
/// open and nothing pending; a request made meanwhile waits that long at most.
/// `due`: time until the next look-again read.
fn frame_wait(open: usize, pending: bool, due: Duration) -> u32 {
    if open != 1 || pending {
        return 10;
    }
    due.as_millis().clamp(10, 50) as u32
}

/// A read with no change reported is made this often.
const LOOK_AGAIN: Duration = Duration::from_millis(400);

static AFRESH: AtomicBool = AtomicBool::new(false);

/// Read the whole screen again, whatever Windows reported as changed.
pub fn start_afresh() {
    AFRESH.store(true, Ordering::SeqCst);
}

pub fn stalled() -> bool {
    let beat = *BEAT.lock().unwrap_or_else(|e| e.into_inner());
    SHARED.state.load(Ordering::SeqCst) == RUNNING && beat.is_some_and(|t| hung(STEP.load(Ordering::SeqCst), t.elapsed()))
}

/// What to copy from a new frame, and where the copy of the screen is current
/// afterwards. `keep`: what is being read on this screen; it is always current
/// after a frame. While much of the screen changes again and again (video), only
/// `keep` is followed; otherwise all of the screen is, by its changes alone.
fn plan(screen: Rect, fresh: Option<Rect>, keep: Option<Rect>, changed: &[Rect], streaming: bool) -> (Vec<Rect>, Option<Rect>) {
    let within = |to: Rect| changed.iter().filter_map(|&c| overlap(c, to)).collect::<Vec<_>>();
    if !streaming {
        return match fresh {
            Some(f) if f == screen => (within(screen), fresh),
            _ => (vec![screen], Some(screen)),
        };
    }
    let Some(keep) = keep.and_then(|k| overlap(k, screen)) else {
        // nothing is read here: what changes is left behind
        let missed = fresh.is_some_and(|f| !within(f).is_empty());
        return (Vec::new(), if missed { None } else { fresh });
    };
    match fresh {
        Some(f) if contains(f, keep) => {
            let missed = within(f).iter().any(|&c| !contains(keep, c));
            (within(keep), Some(if missed { keep } else { f }))
        }
        _ => (vec![keep], Some(keep)),
    }
}

/// The Direct3D 11 renderer's device, made known to the capture thread so a
/// capture on the same adapter goes from the screen to the glass without
/// leaving the GPU. Capture keeps its own device (`AcquireNextFrame` holds its
/// device's lock while it waits, which would stall the UI's drawing): frames
/// cross in textures shared between the two devices, guarded by keyed mutexes.
/// Only device methods (free threaded) are called on it here, never its context.
pub(crate) struct Shared3d {
    device: ID3D11Device,
    luid: windows::Win32::Foundation::LUID,
}
// SAFETY: a D3D11 device's methods are free threaded; the capture thread only
// opens shared textures on it.
unsafe impl Send for Shared3d {}

/// A texture opened on the renderer's device, handed from the capture thread to
/// the UI; its keyed mutex (key 0) guards it against the capture's writes.
struct Tex(ID3D11Texture2D);
// SAFETY: as Shared3d; the texture is used by the UI thread only.
unsafe impl Send for Tex {}

/// A region read on the capture device; when shared with the renderer, its
/// keyed mutex and the renderer's view of it.
struct Pair {
    mine: ID3D11Texture2D,
    key: Option<IDXGIKeyedMutex>,
    theirs: Option<ID3D11Texture2D>,
}

/// Holds a pair's keyed mutex (if shared) until dropped.
fn hold(p: &Pair) -> Option<Option<super::d3d::Release<'_>>> {
    match &p.key {
        Some(k) => super::d3d::acquire(k, 500).then(|| Some(super::d3d::Release(k))),
        None => Some(None),
    }
}

static SHARE: Mutex<(u64, Option<Shared3d>)> = Mutex::new((0, None));

/// Lend the renderer's device to the capture thread, or take it back (None).
/// Whatever was opened with the old one is closed and opened again.
pub fn share(device: Option<&ID3D11Device>) {
    let s = device.and_then(|d| unsafe {
        let luid = d.cast::<IDXGIDevice>().ok()?.GetAdapter().ok()?.GetDesc().ok()?.AdapterLuid;
        Some(Shared3d { device: d.clone(), luid })
    });
    {
        let mut g = SHARE.lock().unwrap_or_else(|e| e.into_inner());
        g.0 += 1;
        g.1 = s;
    }
    SHARED.signal.notify_all();
}

fn shared_device() -> (u64, Option<Shared3d>) {
    let g = SHARE.lock().unwrap_or_else(|e| e.into_inner());
    (g.0, g.1.as_ref().map(|s| Shared3d { device: s.device.clone(), luid: s.luid }))
}

/// Compares two textures of one size on the GPU, exactly (as `==` on the
/// bytes): one compute pass sets a flag where any texel differs.
struct Compare {
    shader: ID3D11ComputeShader,
    flag: ID3D11Buffer,
    flag_view: ID3D11UnorderedAccessView,
    staging: ID3D11Buffer,
    wait: super::d3d::GpuWait,
}

impl Compare {
    fn new(device: &ID3D11Device, context: &ID3D11DeviceContext) -> windows::core::Result<Self> {
        let none = || windows::core::Error::from(E_FAIL);
        unsafe {
            let mut shader = None;
            device.CreateComputeShader(super::hlsl::COMPARE_CS, None, Some(&mut shader))?;
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: 16,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_UNORDERED_ACCESS.0 as u32,
                ..Default::default()
            };
            let mut flag = None;
            device.CreateBuffer(&desc, None, Some(&mut flag))?;
            let flag = flag.ok_or_else(none)?;
            let view = D3D11_UNORDERED_ACCESS_VIEW_DESC {
                Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_UINT,
                ViewDimension: D3D11_UAV_DIMENSION_BUFFER,
                Anonymous: D3D11_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: D3D11_BUFFER_UAV { FirstElement: 0, NumElements: 4, Flags: 0 },
                },
            };
            let mut flag_view = None;
            device.CreateUnorderedAccessView(&flag, Some(&view), Some(&mut flag_view))?;
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: 16,
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..Default::default()
            };
            let mut staging = None;
            device.CreateBuffer(&desc, None, Some(&mut staging))?;
            Ok(Self {
                shader: shader.ok_or_else(none)?,
                flag,
                flag_view: flag_view.ok_or_else(none)?,
                staging: staging.ok_or_else(none)?,
                wait: super::d3d::GpuWait::new(device, context)?,
            })
        }
    }

    /// Whether `a` and `b` differ anywhere. Err: could not tell.
    fn differ(&mut self, device: &ID3D11Device, context: &ID3D11DeviceContext, a: &Pair, b: &Pair, (w, h): (i32, i32)) -> windows::core::Result<bool> {
        let _time = crate::log::stage("gpu compare");
        let busy = || windows::core::Error::from(E_FAIL);
        // a first, then b: the UI holds one key at a time, so this cannot deadlock
        at_step(6);
        let key_a = hold(a).ok_or_else(busy)?;
        let key_b = hold(b).ok_or_else(busy)?;
        at_step(8);
        unsafe {
            let (mut va, mut vb) = (None, None);
            device.CreateShaderResourceView(&a.mine, None, Some(&mut va))?;
            device.CreateShaderResourceView(&b.mine, None, Some(&mut vb))?;
            context.ClearUnorderedAccessViewUint(&self.flag_view, &[0; 4]);
            context.CSSetShader(&self.shader, None);
            context.CSSetShaderResources(0, Some(&[va, vb]));
            context.CSSetUnorderedAccessViews(0, 1, Some(&Some(self.flag_view.clone())), None);
            context.Dispatch((w as u32).div_ceil(16), (h as u32).div_ceil(16), 1);
            // let go, so the renderer's state is not disturbed
            context.CSSetShaderResources(0, Some(&[None, None]));
            context.CSSetUnorderedAccessViews(0, 1, Some(&None), None);
            context.CSSetShader(None, None);
            context.CopyResource(&self.staging, &self.flag);
            drop((key_b, key_a));
            // waits here, on the capture thread, without holding the device
            at_step(11);
            if !self.wait.wait(context, 250) {
                return Err(windows::core::Error::from(E_FAIL));
            }
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            at_step(12);
            // never wait here: it has no time limit, and a driver held it for minutes.
            // Not ready is "could not tell", which hands the picture over.
            context.Map(&self.staging, 0, D3D11_MAP_READ, D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32, Some(&mut map))?;
            let flag = *map.pData.cast::<u32>();
            context.Unmap(&self.staging, 0);
            Ok(flag != 0)
        }
    }
}

/// An upright display and the adapter that drives it.
struct Output {
    adapter: IDXGIAdapter1,
    output: IDXGIOutput,
    rect: Rect,
}

/// Every upright output, the primary first. The factory tells when they change.
fn outputs() -> windows::core::Result<(IDXGIFactory1, Vec<Output>)> {
    let mut all = Vec::new();
    let factory = unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut a = 0;
        while let Ok(adapter) = factory.EnumAdapters1(a) {
            a += 1;
            let mut o = 0;
            while let Ok(output) = adapter.EnumOutputs(o) {
                o += 1;
                let Ok(desc) = output.GetDesc() else { continue };
                if desc.Rotation.0 > 1 {
                    continue; // neither unspecified nor identity
                }
                let r = desc.DesktopCoordinates;
                all.push(Output { adapter: adapter.clone(), output, rect: [r.left, r.top, r.right, r.bottom] });
            }
        }
        factory
    };
    all.sort_by_key(|o| (o.rect[0], o.rect[1]) != (0, 0));
    Ok((factory, all))
}

impl Desktop {
    /// `shared`: the renderer's device, used if it is on this adapter.
    unsafe fn open(adapter: &IDXGIAdapter1, output: &IDXGIOutput, r: RECT, shared: Option<&Shared3d>) -> windows::core::Result<Self> {
        let none = || windows::core::Error::from(E_FAIL);
        unsafe {
            let luid = adapter.GetDesc1()?.AdapterLuid;
            let renderer = shared.filter(|s| (s.luid.LowPart, s.luid.HighPart) == (luid.LowPart, luid.HighPart)).map(|s| s.device.clone());
            let (device, context) = {
                let mut device = None;
                let mut context = None;
                D3D11CreateDevice(
                    adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )?;
                (device.ok_or_else(none)?, context.ok_or_else(none)?)
            };
            let output = output.cast::<IDXGIOutput1>()?;
            let duplication = Some(output.DuplicateOutput(&device)?);
            let (width, height) = (r.right - r.left, r.bottom - r.top);
            let image = texture(&device, width, height, false).ok_or_else(none)?;
            Ok(Self {
                context,
                device,
                renderer,
                output,
                duplication,
                image,
                fresh: None,
                big: None,
                waiting: None,
                reopened: None,
                started: Instant::now(),
                wanted: Instant::now(),
                width,
                height,
                left: r.left,
                top: r.top,
                generation: 0,
                presented: 0,
                changed: Vec::with_capacity(64),
                everything: true,
                dirty: Vec::with_capacity(64),
                moves: Vec::with_capacity(16),
            })
        }
    }

    fn screen(&self) -> Rect {
        [0, 0, self.width, self.height]
    }

    /// Whether `image` holds the current pixels of this capture region.
    fn holds(&self, (x, y): (i32, i32), size: (i32, i32)) -> bool {
        match overlap(region((x - self.left, y - self.top), size), self.screen()) {
            Some(r) => self.fresh.is_some_and(|f| contains(f, r)),
            None => true, // off this screen: nothing to read
        }
    }

    /// Start the duplication afresh: its first frame is the whole screen.
    fn reopen(&mut self) {
        // the old one must be gone before there can be another
        self.duplication = None;
        self.duplication = unsafe { self.output.DuplicateOutput(&self.device) }.ok();
        (self.fresh, self.big, self.waiting) = (None, None, None);
        self.reopened = Some(Instant::now());
        self.started = Instant::now();
    }

    /// Take over a new frame if one comes within `wait` ms. Ok(true): a new
    /// frame. Err: the duplication is lost (resolution change, lock screen).
    fn update(&mut self, wait: u32, keep: Option<Rect>) -> Result<bool, ()> {
        let Some(duplication) = self.duplication.clone() else { return Err(()) };
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource = None;
            match duplication.AcquireNextFrame(wait, &mut info, &mut resource) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
                Err(_) => return Err(()),
            }
            let mut new = false;
            // zero: only the mouse pointer moved
            if info.LastPresentTime != 0
                && let Some(frame) = resource.and_then(|r| r.cast::<ID3D11Texture2D>().ok())
            {
                // the first frame has no useful change list
                self.everything = self.fresh.is_none() && self.big.is_none() || !self.collect();
                self.follow(&frame, keep);
                self.generation += 1;
                self.presented = info.LastPresentTime;
                new = true;
            }
            let _ = duplication.ReleaseFrame();
            Ok(new)
        }
    }

    /// Copy what `plan` asks of the new frame.
    unsafe fn follow(&mut self, frame: &ID3D11Texture2D, keep: Option<Rect>) {
        let screen = self.screen();
        let whole = [screen];
        let changed: &[Rect] = if self.everything { &whole } else { &self.changed };
        let streaming = self.big.is_some_and(|t| t.elapsed() < STREAM);
        let (copies, fresh) = plan(screen, self.fresh, keep, changed, streaming);
        let much: i64 = changed.iter().filter_map(|&c| overlap(c, screen)).map(area).sum();
        if much * 4 > area(screen) {
            self.big = Some(Instant::now());
        }
        for r in copies {
            unsafe {
                if r == screen {
                    self.context.CopyResource(&self.image, frame);
                    continue;
                }
                let area = D3D11_BOX { left: r[0] as u32, top: r[1] as u32, front: 0, right: r[2] as u32, bottom: r[3] as u32, back: 1 };
                self.context.CopySubresourceRegion(&self.image, 0, r[0] as u32, r[1] as u32, 0, frame, 0, Some(&area));
            }
        }
        (self.fresh, self.waiting) = (fresh, None);
    }

    /// Gather the frame's dirty and moved rectangles into `changed`.
    unsafe fn collect(&mut self) -> bool {
        let Some(duplication) = self.duplication.clone() else { return false };
        self.changed.clear();
        let mut need = 0u32;
        loop {
            self.dirty.clear();
            let room = (self.dirty.capacity() * size_of::<RECT>()) as u32;
            match unsafe { duplication.GetFrameDirtyRects(room, self.dirty.as_mut_ptr(), &mut need) } {
                Ok(()) => {
                    unsafe { self.dirty.set_len(need as usize / size_of::<RECT>()) };
                    break;
                }
                Err(e) if e.code() == DXGI_ERROR_MORE_DATA => self.dirty.reserve(need as usize / size_of::<RECT>() + 1),
                Err(_) => return false,
            }
        }
        loop {
            self.moves.clear();
            let room = (self.moves.capacity() * size_of::<DXGI_OUTDUPL_MOVE_RECT>()) as u32;
            match unsafe { duplication.GetFrameMoveRects(room, self.moves.as_mut_ptr(), &mut need) } {
                Ok(()) => {
                    unsafe { self.moves.set_len(need as usize / size_of::<DXGI_OUTDUPL_MOVE_RECT>()) };
                    break;
                }
                Err(e) if e.code() == DXGI_ERROR_MORE_DATA => {
                    self.moves.reserve(need as usize / size_of::<DXGI_OUTDUPL_MOVE_RECT>() + 1)
                }
                Err(_) => return false,
            }
        }
        for r in &self.dirty {
            self.changed.push([r.left, r.top, r.right, r.bottom]);
        }
        for m in &self.moves {
            let d = m.DestinationRect;
            self.changed.push([d.left, d.top, d.right, d.bottom]);
            let (sx, sy) = (m.SourcePoint.x, m.SourcePoint.y);
            self.changed.push([sx, sy, sx + d.right - d.left, sy + d.bottom - d.top]);
        }
        true
    }

    /// Whether the newest frame changed anything inside the rectangle.
    fn touches(&self, (x, y): (i32, i32), (w, h): (i32, i32)) -> bool {
        let (x, y) = (x - self.left, y - self.top);
        self.everything || self.changed.iter().any(|&[l, t, r, b]| l < x + w && r > x && t < y + h && b > y)
    }

    /// Read the rectangle at `at` back into `out` (w * h * 4 bytes, BGRA).
    fn read(&self, at: (i32, i32), size: (i32, i32), staging: &mut Option<ID3D11Texture2D>, out: &mut Vec<u8>) -> bool {
        let _time = crate::log::stage("screen read to RAM");
        let ((x, y), (w, h)) = ((at.0 - self.left, at.1 - self.top), size);
        // the part of the rectangle that is on the screen
        let (left, top) = (x.max(0), y.max(0));
        let (right, bottom) = ((x + w).min(self.width), (y + h).min(self.height));
        if right <= left || bottom <= top {
            return false;
        }
        if staging.is_none() {
            *staging = texture(&self.device, w, h, true);
        }
        let Some(staging) = staging.as_ref() else { return false };
        out.resize((w * h * 4) as usize, 0);
        if (left, top, right, bottom) != (x, y, x + w, y + h) {
            out.fill(0); // off screen: black, not an older frame
        }
        let area = D3D11_BOX { left: left as u32, top: top as u32, front: 0, right: right as u32, bottom: bottom as u32, back: 1 };
        unsafe {
            self.context.CopySubresourceRegion(staging, 0, (left - x) as u32, (top - y) as u32, 0, &self.image, 0, Some(&area));
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            // waits for the copy: fine here, this is not the UI thread
            if self.context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut map)).is_err() {
                return false;
            }
            let len = ((right - left) * 4) as usize;
            for row in (top - y)..(bottom - y) {
                let at = (((left - x) + row * w) * 4) as usize;
                let src = map.pData.cast::<u8>().add(row as usize * map.RowPitch as usize + ((left - x) * 4) as usize);
                out[at..at + len].copy_from_slice(std::slice::from_raw_parts(src, len));
            }
            self.context.Unmap(staging, 0);
        }
        true
    }

    /// Read a texture of `size` (made by `read_gpu`) back into `out`.
    fn read_texture(&self, from: &ID3D11Texture2D, (w, h): (i32, i32), staging: &mut Option<ID3D11Texture2D>, out: &mut Vec<u8>) -> bool {
        at_step(9);
        let _time = crate::log::stage("screen read to RAM");
        if staging.is_none() {
            *staging = texture(&self.device, w, h, true);
        }
        let Some(staging) = staging.as_ref() else { return false };
        out.resize((w * h * 4) as usize, 0);
        unsafe {
            self.context.CopyResource(staging, from);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            if self.context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut map)).is_err() {
                return false;
            }
            let len = (w * 4) as usize;
            for row in 0..h as usize {
                let src = map.pData.cast::<u8>().add(row * map.RowPitch as usize);
                out[row * len..][..len].copy_from_slice(std::slice::from_raw_parts(src, len));
            }
            self.context.Unmap(staging, 0);
        }
        true
    }

    /// Copy the rectangle at `at` into `into` on the GPU (made if missing;
    /// with `share`, shared with the renderer's device).
    fn read_gpu(&self, at: (i32, i32), size: (i32, i32), into: &mut Option<Pair>, share: bool) -> bool {
        let _time = crate::log::stage("screen copy on GPU");
        let ((x, y), (w, h)) = ((at.0 - self.left, at.1 - self.top), size);
        let (left, top) = (x.max(0), y.max(0));
        let (right, bottom) = ((x + w).min(self.width), (y + h).min(self.height));
        if right <= left || bottom <= top || w <= 0 || h <= 0 {
            return false;
        }
        let renderer = if share {
            let Some(r) = &self.renderer else { return false };
            Some(r)
        } else {
            None
        };
        if into.is_none() {
            at_step(5);
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w as u32,
                Height: h as u32,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                MiscFlags: if share { D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0 as u32 } else { 0 },
                ..Default::default()
            };
            *into = unsafe {
                (|| -> windows::core::Result<Pair> {
                    let mut t = None;
                    self.device.CreateTexture2D(&desc, None, Some(&mut t))?;
                    let mine = t.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
                    let Some(renderer) = renderer else { return Ok(Pair { mine, key: None, theirs: None }) };
                    let handle = mine.cast::<IDXGIResource>()?.GetSharedHandle()?;
                    let mut theirs: Option<ID3D11Texture2D> = None;
                    renderer.OpenSharedResource(handle, &mut theirs)?;
                    let theirs = theirs.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
                    Ok(Pair { key: Some(mine.cast()?), mine, theirs: Some(theirs) })
                })()
                .ok()
            };
        }
        let Some(pair) = into.as_ref() else { return false };
        let texture = &pair.mine;
        // the UI may be copying it: wait for its key (it is only ever briefly held)
        at_step(6);
        let Some(_key) = hold(pair) else { return false };
        at_step(7);
        unsafe {
            if (left, top, right, bottom) != (x, y, x + w, y + h) {
                // off screen: black, not an older frame (as `read`)
                let mut view = None;
                if self.device.CreateRenderTargetView(texture, None, Some(&mut view)).is_err() {
                    return false;
                }
                let Some(view) = view else { return false };
                self.context.ClearRenderTargetView(&view, &[0.0; 4]);
            }
            let area = D3D11_BOX { left: left as u32, top: top as u32, front: 0, right: right as u32, bottom: bottom as u32, back: 1 };
            self.context.CopySubresourceRegion(texture, 0, (left - x) as u32, (top - y) as u32, 0, &self.image, 0, Some(&area));
        }
        true
    }
}

/// One capture region, as the UI and the worker share it.
struct Slot {
    id: u64,
    at: (i32, i32),
    size: (i32, i32),
    /// The UI asks for a fresh read even if nothing changed.
    want: bool,
    /// Newest pixels, swapped out to the UI by `grab`.
    buf: Vec<u8>,
    /// `buf` holds pixels the UI has not taken yet, read at `filled_at`.
    fresh: bool,
    /// Since when a picture has waited to be taken.
    since: Option<Instant>,
    filled_at: (i32, i32),
    presented: i64,
    /// Not needed for now (the dock is hidden): the worker skips it.
    paused: bool,
    /// The renderer takes textures (Direct3D 11): hand pixels over on the GPU
    /// when the screen is on the renderer's adapter, else in `buf`.
    gpu: bool,
    /// Newest pixels on the GPU, when `fresh` came from there.
    tex: Option<Tex>,
}

const STARTING: u8 = 0;
const RUNNING: u8 = 1;
const FAILED: u8 = 2;

struct Shared {
    slots: Mutex<Vec<Slot>>,
    /// Signalled when a slot is filled, added or removed, or the state changes.
    signal: Condvar,
    state: AtomicU8,
    /// A wake-up is on its way to the UI and not yet answered by a `grab`.
    woken: AtomicBool,
}

static SHARED: Shared = Shared {
    slots: Mutex::new(Vec::new()),
    signal: Condvar::new(),
    state: AtomicU8::new(FAILED),
    woken: AtomicBool::new(false),
};
static WAKER: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Called from the capture thread whenever a region has new pixels, at most
/// once until the UI next calls `grab`; it should wake the event loop.
pub fn set_waker(wake: impl Fn() + Send + Sync + 'static) {
    let _ = WAKER.set(Box::new(wake));
}

fn slots() -> MutexGuard<'static, Vec<Slot>> {
    SHARED.slots.lock().unwrap_or_else(|e| e.into_inner())
}

/// Start the capture thread unless it runs; wait until it knows whether
/// duplication works here.
fn start() -> bool {
    if SHARED.state.compare_exchange(FAILED, STARTING, Ordering::SeqCst, Ordering::SeqCst).is_ok()
        && std::thread::Builder::new().name("capture".into()).spawn(worker).is_err()
    {
        SHARED.state.store(FAILED, Ordering::SeqCst);
    }
    let mut guard = slots();
    let until = Instant::now() + Duration::from_secs(2);
    while SHARED.state.load(Ordering::SeqCst) == STARTING && Instant::now() < until {
        guard = SHARED.signal.wait_timeout(guard, Duration::from_millis(50)).unwrap_or_else(|e| e.into_inner()).0;
    }
    SHARED.state.load(Ordering::SeqCst) == RUNNING
}

/// The worker's own record of a slot.
struct Reader {
    read_at: Instant,
    id: u64,
    staging: Option<ID3D11Texture2D>,
    staged: (i32, i32),
    scratch: Vec<u8>,
    /// The pixels last handed over. The dock's own repaint also marks its
    /// area dirty even though it is left out of the capture; comparing here,
    /// off the UI thread, stops that from looping.
    last: Vec<u8>,
    /// Where the slot was last read, and from which frame.
    done: Option<(i32, i32)>,
    seen: u64,
    /// Changed while the UI still held unread pixels: read once it takes them.
    owed: bool,
    /// The display it is read from.
    display: usize,
    /// GPU reads: the texture written next, and the one last handed over (the
    /// GPU's `last`). `next` is never the one in the slot, and each side holds
    /// a texture's keyed mutex while it writes or copies it.
    next: Option<Pair>,
    prev: Option<Pair>,
}

impl Reader {
    /// Its textures belong to a device or size that is no longer current.
    fn forget(&mut self) {
        (self.staging, self.done, self.next, self.prev) = (None, None, None, None);
        self.last.clear();
    }
}

/// What to do about a region now.
#[derive(Debug, PartialEq)]
enum Pace {
    /// Nothing calls for a read.
    Rest,
    /// The UI still holds unread pixels: remember, and read once it takes them,
    /// so reads follow what is drawn and the last change is not lost.
    Owe,
    Read,
}

/// `called`: something asks for a read. `unread`: the last one is not taken.
/// `forced`: the region moved or the UI asked, so the unread one is no use.
fn pace(called: bool, unread: bool, forced: bool) -> Pace {
    match (called, unread && !forced) {
        (false, _) => Pace::Rest,
        (true, true) => Pace::Owe,
        (true, false) => Pace::Read,
    }
}

/// How long the duplication is kept after the last reader paused.
const HOLD: Duration = Duration::from_secs(3);

fn keep_desktops(idle: Duration) -> bool {
    idle < HOLD
}

/// A read that stays on the GPU: copy into `r.next`, drop it if it equals the
/// last one handed over (the strip's own presents mark its area changed, and
/// would otherwise loop), else hand it to the slot. True if handed over; None
/// if the texture cannot be shared.
fn hand_on_gpu(d: &Desktop, r: &mut Reader, at: (i32, i32), size: (i32, i32), forced: bool, compare: &mut Option<Compare>) -> Option<bool> {
    if !d.read_gpu(at, size, &mut r.next, true) {
        return None;
    }
    let next = r.next.as_ref()?;
    if !forced && let Some(prev) = &r.prev {
        if compare.is_none() {
            *compare = Compare::new(&d.device, &d.context).ok();
        }
        // could not tell (no compare, GPU timeout): hand it over, as a change
        let same = compare.as_mut().is_some_and(|c| c.differ(&d.device, &d.context, next, prev, size).is_ok_and(|x| !x));
        if same {
            drop(crate::log::stage("read unchanged, dropped"));
            return Some(false);
        }
    }
    let theirs = next.theirs.clone()?;
    at_step(10);
    let mut guard = slots();
    let Some(s) = guard.iter_mut().find(|s| s.id == r.id && s.size == size) else { return Some(false) };
    s.tex = Some(Tex(theirs));
    s.fresh = true;
    s.since.get_or_insert_with(Instant::now);
    s.filled_at = at;
    s.presented = d.presented;
    drop(guard);
    // `next` is now in the slot: write into the other one next time
    std::mem::swap(&mut r.next, &mut r.prev);
    Some(true)
}
/// For a read to RAM: copy the region on the GPU into `r.next` and compare it
/// with the last one handed over. Some(true): unchanged, nothing to read.
/// Some(false): read `r.next`. None: not possible here, read the old way.
fn ram_on_gpu(d: &Desktop, r: &mut Reader, at: (i32, i32), size: (i32, i32), forced: bool, compare: &mut Option<Compare>) -> Option<bool> {
    if r.next.as_ref().is_some_and(|p| p.key.is_some()) {
        (r.next, r.prev) = (None, None); // shared ones belong to the GPU path
    }
    if !d.read_gpu(at, size, &mut r.next, false) {
        return None;
    }
    let (Some(next), Some(prev)) = (&r.next, &r.prev) else { return Some(false) };
    if forced {
        return Some(false);
    }
    if compare.is_none() {
        *compare = Compare::new(&d.device, &d.context).ok();
    }
    let c = compare.as_mut()?;
    Some(c.differ(&d.device, &d.context, next, prev, size).is_ok_and(|x| !x))
}

/// Where the capture thread is, and when it last moved on: for the log when
/// no picture comes.
static STEP: AtomicU8 = AtomicU8::new(0);
static BEAT: Mutex<Option<Instant>> = Mutex::new(None);
const STEPS: [&str; 13] = [
    "asleep",
    "listing screens",
    "opening the screen",
    "waiting for a frame",
    "reading",
    "making the shared texture",
    "waiting for the texture's lock",
    "copying the screen",
    "comparing with the last picture",
    "reading the picture back",
    "handing the picture over",
    "waiting for the graphics card to compare",
    "reading the comparison",
];

/// A capture step (not sleep) that took this long is logged, restart or not.
fn slow_step(step: u8, took: Duration) -> bool {
    step != 0 && took >= LATE
}

fn at_step(step: u8) {
    let was = STEP.swap(step, Ordering::SeqCst);
    let before = BEAT.lock().unwrap_or_else(|e| e.into_inner()).replace(Instant::now());
    if let Some(took) = before.map(|t| t.elapsed()).filter(|&t| slow_step(was, t)) {
        let name = STEPS.get(usize::from(was)).unwrap_or(&"?");
        crate::log::write(&format!("capture was stuck {took:.1?} {name}"));
    }
}

pub fn diagnose() -> String {
    let beat = *BEAT.lock().unwrap_or_else(|e| e.into_inner());
    let step = STEPS.get(usize::from(STEP.load(Ordering::SeqCst))).unwrap_or(&"?");
    let state = SHARED.state.load(Ordering::SeqCst);
    format!("capture state {state}, {step}, moved on {:?} ago", beat.map(|t| t.elapsed()))
}

fn worker() {
    let mut factory: Option<IDXGIFactory1> = None;
    let mut screens: Vec<Output> = Vec::new();
    // one place per screen: opened only while a capture region is on it
    let mut desktops: Vec<Option<Desktop>> = Vec::new();
    let mut failed: Vec<Option<Instant>> = Vec::new();
    let mut readers: Vec<Reader> = Vec::new();
    let mut jobs: Vec<(usize, (i32, i32), (i32, i32), bool, bool, bool)> = Vec::new();
    let (mut share_seen, mut shared, mut compare): (u64, Option<Shared3d>, Option<Compare>) = (0, None, None);
    let (mut rates, mut since) = (Rates::default(), Instant::now());
    loop {
        if since.elapsed() >= RATE_SPAN {
            // a span with sleep in it would read low
            if since.elapsed() < RATE_SPAN * 2
                && let Some(line) = rates.line(DRAWN.swap(0, Ordering::SeqCst), since.elapsed())
            {
                crate::log::write(&line);
            }
            DRAWN.store(0, Ordering::SeqCst);
            (rates, since) = (Rates::default(), Instant::now());
        }
        // nobody captures: sleep, and let the duplication go once that lasts
        // (a drag pauses the strip and takes a whole-screen picture at its
        // start and on each screen it crosses: reopening every output for
        // that cost a UI-thread wait of up to 250 ms and churned the drivers)
        // (the first start still has to find out whether duplication works)
        let resting = |slots: &[Slot]| rests(away() && SHARED.state.load(Ordering::SeqCst) != STARTING, slots.iter().any(|s| !s.paused));
        if resting(&slots()) {
            at_step(0);
            if SHARED.state.load(Ordering::SeqCst) == STARTING {
                SHARED.state.store(RUNNING, Ordering::SeqCst);
                SHARED.signal.notify_all();
            }
            let idle = Instant::now();
            let mut guard = slots();
            while resting(&guard) {
                let open = desktops.iter().any(Option::is_some);
                // away: let go at once, so the graphics card can sleep
                if open && (away() || !keep_desktops(idle.elapsed())) {
                    desktops.iter_mut().for_each(|d| *d = None);
                    readers.clear();
                }
                guard = if desktops.iter().all(Option::is_none) {
                    SHARED.signal.wait(guard).unwrap_or_else(|e| e.into_inner())
                } else {
                    let left = HOLD.saturating_sub(idle.elapsed()).max(Duration::from_millis(1));
                    SHARED.signal.wait_timeout(guard, left).unwrap_or_else(|e| e.into_inner()).0
                };
            }
        }
        at_step(1);
        let first = SHARED.state.load(Ordering::SeqCst) == STARTING;
        // the renderer lent or took back its device: reopen with or without it
        let (generation, lent) = shared_device();
        if generation != share_seen {
            (share_seen, factory, compare) = (generation, None, None);
            shared = lent;
        }
        // screens added, removed or changed: all that was opened is out of date
        if factory.as_ref().is_none_or(|f| !unsafe { f.IsCurrent() }.as_bool()) {
            desktops.clear();
            readers.clear(); // staging textures of an old device
            (factory, screens) = match outputs() {
                Ok((f, all)) => (Some(f), all),
                Err(_) => (None, Vec::new()),
            };
            desktops.resize_with(screens.len(), || None);
            failed = vec![None; screens.len()];
            *captured() = factory.is_some().then(|| screens.iter().map(|o| o.rect).collect());
            SHARED.signal.notify_all();
        }
        let open = |i: usize| unsafe {
            let o: &Output = &screens[i];
            let r = RECT { left: o.rect[0], top: o.rect[1], right: o.rect[2], bottom: o.rect[3] };
            Desktop::open(&o.adapter, &o.output, r, shared.as_ref()).ok()
        };
        if first {
            // whether duplication works here at all: the first screen that opens
            let mut any = false;
            for i in 0..screens.len() {
                desktops[i] = open(i);
                if desktops[i].is_some() {
                    any = true;
                    break;
                }
            }
            if !any {
                SHARED.state.store(FAILED, Ordering::SeqCst);
                SHARED.signal.notify_all();
                return;
            }
            SHARED.state.store(RUNNING, Ordering::SeqCst);
            SHARED.signal.notify_all();
        }
        at_step(2);
        // which screens hold a region, and what is being read on each
        let rects: Vec<Rect> = screens.iter().map(|o| o.rect).collect();
        let mut wanted = vec![false; screens.len()];
        let mut keep: Vec<Option<Rect>> = vec![None; screens.len()];
        for s in slots().iter() {
            let Some(i) = best_screen(&rects, s.at, s.size) else { continue };
            wanted[i] = true;
            if !s.paused {
                let (left, top) = (rects[i][0], rects[i][1]);
                keep[i] = Some(around(keep[i], region((s.at.0 - left, s.at.1 - top), s.size)));
            }
        }
        for i in 0..screens.len() {
            match &mut desktops[i] {
                Some(d) if wanted[i] => d.wanted = Instant::now(),
                Some(d) if !keep_desktops(d.wanted.elapsed()) => desktops[i] = None,
                None if wanted[i] && failed[i].is_none_or(|t| t.elapsed() >= Duration::from_millis(250)) => {
                    desktops[i] = open(i);
                    failed[i] = desktops[i].is_none().then(Instant::now);
                    readers.iter_mut().filter(|r| r.display == i).for_each(Reader::forget);
                }
                _ => {}
            }
        }
        at_step(3);
        // wait on the first open one only; the others are looked at in passing
        let mut new = vec![false; screens.len()];
        let mut lost = false;
        let (mut pending, mut due) = (false, LOOK_AGAIN);
        for s in slots().iter().filter(|s| !s.paused && best_screen(&rects, s.at, s.size).is_some()) {
            match readers.iter().find(|r| r.id == s.id) {
                Some(r) if !s.want && !r.owed && r.done == Some(s.at) && r.staged == s.size => {
                    due = due.min(LOOK_AGAIN.saturating_sub(r.read_at.elapsed()));
                }
                _ => pending = true,
            }
        }
        pending |= desktops.iter().flatten().any(|d| d.waiting.is_some());
        let mut wait = frame_wait(desktops.iter().flatten().count(), pending, due);
        if AFRESH.swap(false, Ordering::SeqCst) {
            desktops.iter_mut().flatten().for_each(Desktop::reopen);
        }
        for (i, d) in desktops.iter_mut().enumerate() {
            let Some(d) = d else { continue };
            match d.update(std::mem::take(&mut wait), keep[i]) {
                Ok(n) => new[i] = n,
                Err(()) => lost = true,
            }
            // a read waits and nothing new comes: the screen stands still
            let starved = d.waiting.is_some_and(|t| t.elapsed() >= REFILL) && d.reopened.is_none_or(|t| t.elapsed() >= REOPEN_GAP);
            if starved || refresh_due(d.started.elapsed()) {
                d.reopen();
            }
        }
        if lost {
            // lost (lock screen, mode change): try again shortly; the UI
            // keeps the last pixels meanwhile
            factory = None;
            std::thread::sleep(Duration::from_millis(250));
            continue;
        }
        if wait != 0 {
            std::thread::sleep(Duration::from_millis(10)); // none is open
        }
        jobs.clear();
        {
            let mut guard = slots();
            readers.retain(|r| guard.iter().any(|s| s.id == r.id));
            for s in guard.iter_mut().filter(|s| !s.paused) {
                let i = match readers.iter().position(|r| r.id == s.id) {
                    Some(i) => i,
                    None => {
                        let fresh = Reader { id: s.id, staging: None, staged: s.size, scratch: Vec::new(), last: Vec::new(), done: None, seen: 0, owed: false, display: 0, read_at: Instant::now(), next: None, prev: None };
                        readers.push(fresh);
                        readers.len() - 1
                    }
                };
                let r = &mut readers[i];
                // the display with the most of the region on it
                let Some(on) = best_screen(&rects, s.at, s.size) else { continue };
                if on != r.display {
                    r.display = on;
                    r.forget();
                }
                let Some(d) = &mut desktops[on] else { continue };
                if d.generation == 0 {
                    continue;
                }
                let touched = new[on] && r.seen != d.generation && d.touches(s.at, s.size);
                r.seen = d.generation;
                rates.changed += u32::from(touched);
                let moved = r.done != Some(s.at) || r.staged != s.size;
                // a window that starts or stops hiding from capture may leave no
                // change behind it in the list, and the last read may be black
                // there: look again now and then (only a difference is passed on)
                let due = r.read_at.elapsed() > LOOK_AGAIN;
                let called = s.want || moved || touched || r.owed || due;
                if !called {
                    continue;
                }
                // moved or grown onto pixels not copied: wait for the next frame
                if !d.holds(s.at, s.size) {
                    d.waiting.get_or_insert_with(Instant::now);
                    r.owed = true;
                    continue;
                }
                if pace(called, s.fresh, s.want || moved) != Pace::Read {
                    r.owed = true;
                    continue;
                }
                if r.staged != s.size {
                    r.forget();
                    r.staged = s.size;
                }
                let quiet = only_due(s.want, moved, touched, r.owed);
                jobs.push((i, s.at, s.size, s.want || moved, s.gpu && d.renderer.is_some(), quiet));
                s.want = false;
                r.owed = false;
            }
        }
        if jobs.is_empty() {
            continue;
        }
        at_step(4);
        let mut filled = false;
        for &(i, at, size, forced, on_gpu, quiet) in &jobs {
            let r = &mut readers[i];
            let Some(d) = &desktops[r.display] else { continue };
            r.done = Some(at);
            r.read_at = Instant::now();
            let began = r.read_at;
            if on_gpu && let Some(handed) = hand_on_gpu(d, r, at, size, forced, &mut compare) {
                filled |= handed;
                rates.read += u32::from(handed);
                rates.slowest = rates.slowest.max(began.elapsed());
                if handed && quiet {
                    note(&NOTED_UNREPORTED, "glass behind: the screen changed without Windows saying so");
                }
                continue;
            }
            // compared on the GPU first, so a frame that changed nothing here (the
            // strip's own present marks its area changed) costs no readback
            match ram_on_gpu(d, r, at, size, forced, &mut compare) {
                Some(true) => {
                    drop(crate::log::stage("read unchanged, dropped"));
                    continue;
                }
                Some(false) => {
                    let Some(next) = &r.next else { continue };
                    if !d.read_texture(&next.mine, size, &mut r.staging, &mut r.scratch) {
                        continue;
                    }
                    // `next` is what is handed over now: compare with it next time
                    std::mem::swap(&mut r.next, &mut r.prev);
                    r.last.clear(); // the RAM comparison below is not current any more
                }
                None => {
                    if !d.read(at, size, &mut r.staging, &mut r.scratch) {
                        continue;
                    }
                    if !forced && r.scratch == r.last {
                        // counted when timing: reads that brought nothing new
                        drop(crate::log::stage("read unchanged, dropped"));
                        continue;
                    }
                    r.last.clone_from(&r.scratch);
                    (r.next, r.prev) = (None, None);
                }
            }
            let mut guard = slots();
            if let Some(s) = guard.iter_mut().find(|s| s.id == r.id && s.size == size) {
                std::mem::swap(&mut s.buf, &mut r.scratch);
                s.tex = None;
                s.fresh = true;
                s.since.get_or_insert_with(Instant::now);
                s.filled_at = at;
                s.presented = d.presented;
                filled = true;
                rates.read += 1;
                rates.slowest = rates.slowest.max(began.elapsed());
                if quiet {
                    note(&NOTED_UNREPORTED, "glass behind: the screen changed without Windows saying so");
                }
            }
        }
        if filled {
            SHARED.signal.notify_all();
            if !SHARED.woken.swap(true, Ordering::SeqCst)
                && let Some(wake) = WAKER.get()
            {
                wake();
            }
        }
    }
}

struct Gdi {
    screen: HDC,
    memory: HDC,
    bitmap: HBITMAP,
    bits: *const u8,
}

impl Gdi {
    fn new(width: i32, height: i32) -> Option<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let screen = GetDC(None);
            let memory = CreateCompatibleDC(Some(screen));
            let mut bits = std::ptr::null_mut();
            let Ok(bitmap) = CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(memory);
                ReleaseDC(None, screen);
                return None;
            };
            SelectObject(memory, bitmap.into());
            Some(Self { screen, memory, bitmap, bits: bits.cast() })
        }
    }
}

impl Drop for Gdi {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.memory);
            let _ = DeleteObject(self.bitmap.into());
            ReleaseDC(None, self.screen);
        }
    }
}

/// What `Capture::take` handed over.
#[derive(Debug, PartialEq, Eq)]
pub enum Got {
    Nothing,
    /// New pixels in the caller's buffer.
    Ram,
    /// New pixels given to the texture callback.
    Gpu,
}

pub struct Capture {
    pub width: i32,
    pub height: i32,
    /// The shared capture thread's slot (duplication); 0 when using GDI.
    id: u64,
    /// Fallback where duplication is unavailable.
    gdi: Option<Gdi>,
    /// GDI only: the last pixels handed out, to skip unchanged ones.
    last: Vec<u8>,
    presented: i64,
    made: Instant,
}

/// Captures in a row that had to use GDI.
static GDI_ROW: AtomicU32 = AtomicU32::new(0);

/// How long the `row`th GDI capture in a row is kept before duplication is
/// tried again: it also fails for a passing reason (lock screen, UAC, sign-in),
/// and GDI follows the screen only once per reading. None: it never works here.
fn gdi_for(row: u32) -> Option<Duration> {
    (1..=6).contains(&row).then(|| Duration::from_secs(5 << row))
}

impl Capture {
    /// On GDI for long enough: worth making a new one.
    pub fn retry_due(&self) -> bool {
        self.gdi.is_some()
            && SHARED.state.load(Ordering::SeqCst) == FAILED
            && gdi_for(GDI_ROW.load(Ordering::SeqCst)).is_some_and(|t| self.made.elapsed() >= t)
    }

    /// GLASSSTAT_CAPTURE=gdi forces the fallback (for comparison).
    pub fn new(width: i32, height: i32) -> Option<Self> {
        Self::new_on(width, height, false)
    }

    /// `gpu`: the renderer takes textures from the shared device (`share`).
    pub fn new_on(width: i32, height: i32, gpu: bool) -> Option<Self> {
        let force_gdi = std::env::var("GLASSSTAT_CAPTURE").is_ok_and(|v| v == "gdi");
        let mut c = Self { width, height, id: 0, gdi: None, last: Vec::new(), presented: 0, made: Instant::now() };
        if !force_gdi {
            c.id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
            let slot = Slot {
                id: c.id,
                at: (i32::MIN, i32::MIN),
                size: (width, height),
                want: false,
                buf: Vec::new(),
                fresh: false,
                since: None,
                filled_at: (0, 0),
                presented: 0,
                paused: false,
                gpu,
                tex: None,
            };
            slots().push(slot);
            SHARED.signal.notify_all();
            if start() {
                GDI_ROW.store(0, Ordering::SeqCst);
                return Some(c);
            }
            c.leave();
            GDI_ROW.fetch_add(1, Ordering::SeqCst);
        }
        c.gdi = Some(Gdi::new(width, height)?);
        Some(c)
    }

    /// Stop reading (`true`) while the window shows a still picture, and go on
    /// again (`false`). With every reader paused the thread lets go of the
    /// screen and sleeps.
    pub fn pause(&mut self, on: bool) {
        let id = self.id;
        if id != 0 {
            for s in slots().iter_mut().filter(|s| s.id == id) {
                s.paused = on;
            }
            SHARED.signal.notify_all();
        }
    }

    fn leave(&mut self) {
        if self.id != 0 {
            let id = self.id;
            slots().retain(|s| s.id != id);
            SHARED.signal.notify_all();
            self.id = 0;
        }
    }

    /// Hand over the screen rectangle starting at (x, y) into `bgra` (BGRA,
    /// width * height * 4) if it changed since the last call. Never waits for
    /// the screen, except that `force` (first frame, after a rebuild) waits up
    /// to a quarter second for a fresh read. `bgra`'s old buffer is recycled.
    pub fn grab(&mut self, x: i32, y: i32, bgra: &mut Vec<u8>, force: bool) -> bool {
        self.take(x, y, bgra, force, &mut |_| true) == Got::Ram
    }

    /// `grab`, for a renderer that also takes textures: pixels read on the
    /// GPU go to `gpu`, called while the capture thread cannot write that
    /// texture (it must only queue a copy from it). False from it: not taken,
    /// so the same pixels are handed over again.
    pub fn take(&mut self, x: i32, y: i32, bgra: &mut Vec<u8>, force: bool, gpu: &mut dyn FnMut(&ID3D11Texture2D) -> bool) -> Got {
        if self.id != 0 && SHARED.state.load(Ordering::SeqCst) == FAILED {
            self.leave();
            self.gdi = Gdi::new(self.width, self.height);
        }
        if self.id == 0 {
            return if self.grab_gdi(x, y, bgra, force) { Got::Ram } else { Got::Nothing };
        }
        SHARED.woken.store(false, Ordering::SeqCst);
        let mut guard = slots();
        let Some(i) = guard.iter().position(|s| s.id == self.id) else { return Got::Nothing };
        let s = &mut guard[i];
        if s.at != (x, y) || force {
            s.at = (x, y);
            s.want = true;
            s.fresh = false;
            s.since = None;
        }
        let off_capture = |x, y| uncaptured(captured().as_deref(), (x, y), (self.width, self.height));
        // away, the capture thread sleeps: a forced read must not wait for it
        if force && !away() {
            let until = Instant::now() + Duration::from_millis(250);
            loop {
                let s = &guard[i];
                let now = Instant::now();
                if (s.fresh && s.filled_at == (x, y)) || off_capture(x, y) || now >= until || SHARED.state.load(Ordering::SeqCst) != RUNNING {
                    break;
                }
                guard = SHARED.signal.wait_timeout(guard, until - now).unwrap_or_else(|e| e.into_inner()).0;
            }
        }
        // a rotated screen: GDI for this one, which is not a stuck capture
        if off_capture(x, y) || (force && away()) {
            drop(guard);
            if self.gdi.is_none() {
                self.gdi = Gdi::new(self.width, self.height);
            }
            return if self.grab_gdi(x, y, bgra, force) { Got::Ram } else { Got::Nothing };
        }
        // what GDI last showed is not what is on the glass any more
        self.last.clear();
        let s = &mut guard[i];
        if !s.fresh || s.filled_at != (x, y) {
            return Got::Nothing;
        }
        s.fresh = false;
        if let Some(waited) = s.since.take().map(|t| t.elapsed()).filter(|&w| w >= LATE) {
            note(&NOTED_LATE, &format!("glass behind: a new picture waited {waited:.1?} to be drawn"));
        }
        self.presented = s.presented;
        if let Some(t) = s.tex.take() {
            // under the lock: the worker writes only a texture not in a slot
            if gpu(&t.0) {
                DRAWN.fetch_add(1, Ordering::SeqCst);
                return Got::Gpu;
            }
            s.want = true;
            return Got::Nothing;
        }
        std::mem::swap(&mut s.buf, bgra);
        DRAWN.fetch_add(1, Ordering::SeqCst);
        Got::Ram
    }

    fn grab_gdi(&mut self, x: i32, y: i32, bgra: &mut Vec<u8>, force: bool) -> bool {
        let Some(g) = &self.gdi else { return false };
        let len = (self.width * self.height * 4) as usize;
        unsafe {
            if BitBlt(g.memory, 0, 0, self.width, self.height, Some(g.screen), x, y, SRCCOPY).is_err() {
                return false;
            }
            let _ = GdiFlush();
            let now = std::slice::from_raw_parts(g.bits, len);
            if !force && self.last.as_slice() == now {
                return false;
            }
            self.last.clear();
            self.last.extend_from_slice(now);
            bgra.clear();
            bgra.extend_from_slice(now);
        }
        true
    }

}

impl Drop for Capture {
    fn drop(&mut self) {
        self.leave();
    }
}


#[cfg(test)]
mod tests {
    #[test]
    fn a_slow_capture_step_is_named_but_sleep_is_not() {
        assert!(super::slow_step(7, super::LATE));
        assert!(!super::slow_step(0, super::LATE * 100) && !super::slow_step(7, super::LATE / 2));
    }

    #[test]
    fn rates_are_logged_only_for_a_moving_picture() {
        let ms = std::time::Duration::from_millis;
        let span = super::RATE_SPAN;
        let video = super::Rates { changed: 300, read: 120, slowest: ms(40) };
        assert_eq!(video.line(110, span).unwrap(), "moving picture behind: 30 changes/s, 12 read/s, 11 drawn/s, slowest read 40ms");
        assert!(super::Rates { changed: 20, read: 10, slowest: ms(1) }.line(10, span).is_none());
    }

    #[test]
    fn only_a_look_again_read_counts_as_an_unreported_change() {
        assert!(super::only_due(false, false, false, false));
        for i in 0..4 {
            let f = |n| n == i;
            assert!(!super::only_due(f(0), f(1), f(2), f(3)));
        }
    }

    #[test]
    fn the_screen_copy_is_refreshed_and_a_hung_thread_is_noticed() {
        use std::time::Duration;
        assert!(!super::refresh_due(Duration::from_secs(4)) && super::refresh_due(super::REFRESH));
        assert!(super::hung(4, Duration::from_secs(10)));
        assert!(!super::hung(4, Duration::from_secs(9)));
        assert!(!super::hung(0, Duration::from_secs(600))); // asleep by choice
    }

    use super::*;

    #[test]
    fn a_strip_on_a_screen_capture_skips_goes_to_gdi() {
        let listed = [[0, 0, 1920, 1080]];
        assert!(uncaptured(Some(&listed), (2000, 500), (600, 100)));
        assert!(uncaptured(Some(&[]), (0, 0), (600, 100)));
        assert!(!uncaptured(Some(&listed), (1500, 500), (600, 100)));
        // on a skipped screen, its margin reaching onto a listed one
        assert!(uncaptured(Some(&listed), (1830, 500), (600, 100)));
        assert!(!uncaptured(None, (2000, 500), (600, 100)));
    }

    #[test]
    fn a_failed_gdi_capture_leaves_no_device_context() {
        use windows::Win32::System::Threading::{GR_GDIOBJECTS, GetCurrentProcess, GetGuiResources};
        let count = || unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) };
        let before = count();
        for _ in 0..500 {
            assert!(Gdi::new(0, 0).is_none());
        }
        // other tests make a few objects meanwhile; a leak makes hundreds
        assert!(count() < before + 200, "{before} -> {}", count());
    }

    #[test]
    fn capture_rests_while_away() {
        assert!(rests(true, true) && rests(false, false) && !rests(false, true));
    }

    #[test]
    fn a_still_screen_is_waited_on_longer_only_with_nothing_pending() {
        let ms = Duration::from_millis;
        assert_eq!(frame_wait(1, false, ms(400)), 50);
        assert_eq!(frame_wait(1, false, ms(20)), 20); // the look-again is not put off
        assert_eq!(frame_wait(1, false, ms(0)), 10);
        assert_eq!(frame_wait(1, true, ms(400)), 10);
        assert_eq!(frame_wait(2, false, ms(400)), 10); // the second screen is polled
    }

    #[test]
    fn a_failed_duplication_is_tried_again_but_not_for_ever() {
        assert_eq!(gdi_for(0), None); // forced GDI
        assert_eq!(gdi_for(1), Some(Duration::from_secs(10)));
        assert!(gdi_for(6) > gdi_for(2));
        assert_eq!(gdi_for(7), None);
    }

    #[test]
    fn a_short_pause_keeps_the_duplication() {
        assert!(keep_desktops(Duration::from_millis(500)));
        assert!(!keep_desktops(HOLD));
    }

    #[test]
    fn no_read_while_one_waits_and_the_last_change_is_not_lost() {
        assert_eq!(pace(false, false, false), Pace::Rest);
        assert_eq!(pace(true, true, false), Pace::Owe);
        // the owed change calls again once the UI has taken the waiting read
        assert_eq!(pace(true, false, false), Pace::Read);
        assert_eq!(pace(true, true, true), Pace::Read);
    }

    const SCREEN: Rect = [0, 0, 4096, 2160];
    const STRIP: Rect = [100, 100, 900, 400];

    #[test]
    fn a_quiet_screen_is_followed_by_its_changes_alone() {
        let changed = [[2000, 2000, 2100, 2040], [4000, 0, 5000, 10]];
        let (copies, fresh) = plan(SCREEN, Some(SCREEN), Some(STRIP), &changed, false);
        assert_eq!(copies, [[2000, 2000, 2100, 2040], [4000, 0, 4096, 10]]);
        assert_eq!(fresh, Some(SCREEN));
        // behind or never copied: the whole frame once, which mends it
        for behind in [None, Some(STRIP)] {
            assert_eq!(plan(SCREEN, behind, Some(STRIP), &changed, false), (vec![SCREEN], Some(SCREEN)));
        }
    }

    #[test]
    fn a_streaming_screen_is_copied_only_where_it_is_read() {
        let (copies, fresh) = plan(SCREEN, Some(SCREEN), Some(STRIP), &[SCREEN], true);
        assert_eq!((copies, fresh), (vec![STRIP], Some(STRIP)));
        // changes inside what is read leave the rest current
        let small = [[200, 200, 300, 300]];
        assert_eq!(plan(SCREEN, Some(SCREEN), Some(STRIP), &small, true), (small.to_vec(), Some(SCREEN)));
        // the strip moved or grew: all of the new region is copied
        let moved = [100, 100, 1000, 500];
        assert_eq!(plan(SCREEN, Some(STRIP), Some(moved), &small, true), (vec![moved], Some(moved)));
        // the whole screen is read for a drag
        let (copies, fresh) = plan(SCREEN, Some(STRIP), Some(SCREEN), &small, true);
        assert_eq!((copies, fresh), (vec![SCREEN], Some(SCREEN)));
        // nothing read here: nothing copied, and what changed counts as stale
        assert_eq!(plan(SCREEN, Some(SCREEN), None, &small, true), (vec![], None));
    }

    #[test]
    fn a_region_belongs_to_the_screen_with_most_of_it() {
        let screens = [[0, 0, 1920, 1080], [1920, 0, 6016, 2160]];
        assert_eq!(best_screen(&screens, (1800, 0), (600, 100)), Some(1));
        assert_eq!(best_screen(&screens, (-50, 0), (600, 100)), Some(0));
        assert_eq!(best_screen(&screens, (i32::MIN, i32::MIN), (600, 100)), None);
    }

    /// The capture's GPU comparison, on WARP (software Direct3D, no GPU woken):
    /// equal pixels are equal, one changed byte is a change. It is what stops
    /// the strip's own presents from looping, and saves their readback.
    #[test]
    fn the_gpu_comparison_is_exact() {
        use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
        unsafe {
            let (mut device, mut context) = (None, None);
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context)).unwrap();
            let (device, context): (ID3D11Device, ID3D11DeviceContext) = (device.unwrap(), context.unwrap());
            let (w, h) = (37, 19);
            let make = |pixels: &[u8]| {
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: w as u32,
                    Height: h as u32,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    ..Default::default()
                };
                let data = D3D11_SUBRESOURCE_DATA { pSysMem: pixels.as_ptr().cast(), SysMemPitch: (w * 4) as u32, SysMemSlicePitch: 0 };
                let mut t = None;
                device.CreateTexture2D(&desc, Some(&data), Some(&mut t)).unwrap();
                Pair { mine: t.unwrap(), key: None, theirs: None }
            };
            let a: Vec<u8> = (0..w * h * 4).map(|i| (i * 7 % 251) as u8).collect();
            let mut b = a.clone();
            let mut c = Compare::new(&device, &context).unwrap();
            // "could not tell" is allowed while other tests load the machine:
            // asked again, the answer itself must be exact
            let mut answer = |a: &[u8], b: &[u8]| {
                let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
                loop {
                    match c.differ(&device, &context, &make(a), &make(b), (w, h)) {
                        Ok(d) => return d,
                        Err(e) => assert!(std::time::Instant::now() < until, "never answered: {e}"),
                    }
                }
            };
            assert!(!answer(&a, &b));
            // the last pixel's alpha only: the far corner is covered too
            *b.last_mut().unwrap() ^= 1;
            assert!(answer(&a, &b));
        }
    }
}