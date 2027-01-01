//! The strip as a pane of liquid glass over the live screen.
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::w;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VIRTUAL_KEY, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, SM_CXDRAG, SM_CYDRAG, SM_SWAPBUTTON, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    SetWindowPos, FindWindowW, GetClassNameW, GetForegroundWindow, HWND_TOPMOST, IsWindowVisible, SWP_NOMOVE,
};
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, DeviceEvents, EventLoop, EventLoopProxy};
use winit::platform::windows::{CornerPreference, WindowAttributesExtWindows};
use winit::window::{Window, WindowId, WindowLevel};

use windows::Win32::System::StationsAndDesktops::{CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, OpenInputDesktop};

use crate::graphics;
use crate::log;
use crate::glass::{self, Gpu, INSET, MARGIN, Renderer, live, snip};
use crate::menu::{self, Action};
use crate::placement::{self, Grab, Hooks, Monitor, Saved};
use crate::sensors::{Readings, Sampler};
use crate::strip::{self, Ink, Level, Piece, Settings, Shape};

enum Wake {
    /// A drag ended.
    Moved,
    /// Screens, resolution or taskbar changed.
    Displays,
    Backdrop,
    Readings(Readings),
    /// Something was chosen in the tray icon's menu.
    Menu,
    /// The graphics device is gone.
    Lost(String),
}

/// A second lost device falls back to wgpu; `history` as `lost_restart`'s.
fn try_d3d11(history: &str) -> bool {
    history.split(',').filter(|s| !s.is_empty()).count() < 2
}

/// Restarts allowed for a lost graphics device, and over how many seconds.
const LOST_TRIES: usize = 3;
const LOST_WINDOW: u64 = 600;

/// `history`: when earlier copies restarted for a lost device (seconds, comma
/// separated). The history to hand on if one more restart is allowed, else
/// None: the device keeps failing and restarting would only loop.
fn lost_restart(history: &str, now: u64) -> Option<String> {
    let mut times: Vec<u64> = history
        .split(',')
        .filter_map(|t| t.parse().ok())
        .filter(|&t| now.saturating_sub(t) < LOST_WINDOW)
        .collect();
    if times.len() >= LOST_TRIES {
        return None;
    }
    times.push(now);
    Some(times.iter().map(u64::to_string).collect::<Vec<_>>().join(","))
}


/// One draw that has run this long is hung (a driver that never answers): the
/// plain strip takes over.
const HANG: Duration = Duration::from_secs(8);
/// The same for a start that has not begun to draw. Longer: opening a healthy
/// graphics device took up to 6.5 s here on a first run.
const HANG_START: Duration = Duration::from_secs(20);
/// Starts that never drew a frame, in a file beside the settings: from two the
/// glass is skipped for a day, so a bad driver costs no more waiting.
const GIVE_UP_AFTER: u32 = 2;
const GIVE_UP_FOR: u64 = 86_400;

static DREW: AtomicBool = AtomicBool::new(false);
/// When the running draw began (ms on `clock`, plus one); 0 when none runs.
static BUSY: AtomicU64 = AtomicU64::new(0);

/// Milliseconds the watchdog has seen pass. Not the wall clock: that runs on
/// through sleep, and a draw cut by it would look hung on waking.
static AWAKE: AtomicU64 = AtomicU64::new(0);
/// The glass has ended by itself: nothing to watch any more.
static ENDED: AtomicBool = AtomicBool::new(false);

const POLL: Duration = Duration::from_millis(250);

fn clock() -> u64 {
    AWAKE.load(Ordering::SeqCst)
}

/// What one poll adds to `AWAKE`: a long gap was sleep or a frozen process.
fn awake_step(gap: Duration) -> u64 {
    gap.min(POLL * 2).as_millis() as u64
}

/// Marks a redraw as running until dropped; the first one finished is the
/// first frame.
struct Busy;

impl Busy {
    fn start() -> Self {
        BUSY.store(clock() + 1, Ordering::SeqCst);
        Busy
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.store(0, Ordering::SeqCst);
        DREW.store(true, Ordering::SeqCst);
    }
}

/// Whether the glass is hung: no draw within `HANG_START` of the start, or one
/// running (since `busy`, ms + 1, 0 = none) for `HANG`.
fn hung(drew: bool, now: u64, busy: u64) -> bool {
    if busy != 0 {
        return now.saturating_sub(busy - 1) >= HANG.as_millis() as u64;
    }
    !drew && now >= HANG_START.as_millis() as u64
}

/// Whether earlier starts that never drew (`text`: their count, `age` seconds
/// old) mean the glass should not be tried.
fn give_up(text: &str, age: u64) -> bool {
    age < GIVE_UP_FOR && text.trim().parse::<u32>().is_ok_and(|n| n >= GIVE_UP_AFTER)
}

pub fn marker() -> PathBuf {
    crate::settings_path().with_extension("hang")
}

/// Ends this copy and starts the plain strip. Runs on its own thread because
/// the UI thread is the one that is stuck.
fn watchdog() {
    let mark = marker();
    std::thread::spawn(move || {
        let mut marked = true;
        loop {
            let slept = Instant::now();
            std::thread::sleep(POLL);
            AWAKE.fetch_add(awake_step(slept.elapsed()), Ordering::SeqCst);
            if ENDED.load(Ordering::SeqCst) {
                return;
            }
            if marked && DREW.load(Ordering::SeqCst) {
                marked = false;
                let _ = std::fs::remove_file(&mark);
            }
            if hung(DREW.load(Ordering::SeqCst), clock(), BUSY.load(Ordering::SeqCst)) {
                break;
            }
        }
        log::write("glass did not draw in time (driver stuck?): continuing as the plain strip");
        replace_with("GLASSSTAT_PLAIN", "1");
    });
}

/// Starts a new copy with this variable set and ends this one outright, though
/// a thread of it may be stuck in a driver.
fn replace_with(name: &str, value: &str) -> ! {
    // the icon would stay until the pointer crosses it; never wait on it
    std::thread::spawn(crate::tray::remove);
    std::thread::sleep(Duration::from_millis(300));
    // a stuck thread can keep this process, and with it the single-instance
    // name, alive after its end: the new copy needs it
    crate::release_single();
    let started = crate::restart_with(name, value);
    log::write(&format!("new copy started: {started}"));
    // a normal exit would wait for the stuck thread
    unsafe {
        let _ = windows::Win32::System::Threading::TerminateProcess(
            windows::Win32::System::Threading::GetCurrentProcess(),
            1,
        );
    }
    std::process::exit(1);
}

struct Pane {
    window: Arc<Window>,
    gpu: Renderer,
    capture: Option<live::Capture>,
    frame: Vec<u8>,
    /// A snip held the backdrop: what is held may show the strip itself.
    snipped: bool,
    /// Forced reads in a row that brought nothing (see `stuck`).
    missed: u32,
    /// Readings in a row that found the capture thread hung.
    quiet: u32,
    /// The screen of the frozen picture: corner and size.
    frozen_on: Option<[i32; 4]>,
    scale: f32,
    /// What the last full redraw used, so a move or new pixels need no layout.
    drawn: Option<Drawn>,
}

#[derive(Clone, Copy)]
struct Drawn {
    scale: f32,
    look: glass::Look,
    screen: [i32; 4],
}

/// The left button is down on the glass: a click, or a drag once it moves.
struct Press {
    cursor: (i32, i32),
    grab: Grab,
    /// Read once at the press, not at every step.
    screens: Vec<Monitor>,
    moving: bool,
}

/// Screens changed with the button down: the list read at the press is out of
/// date, and a drag must not go to a screen that is gone.
fn reread(press: &mut Option<Press>, screens: impl FnOnce() -> Vec<Monitor>) {
    if let Some(press) = press {
        press.screens = screens();
    }
}

/// Shortest time between two drag steps: about one refresh at 144 Hz. Mouse
/// moves come far more often, and each step draws a frame.
const STEP: Duration = Duration::from_millis(6);

struct App {
    settings: Settings,
    path: PathBuf,
    look: glass::Look,
    /// When the dock app's settings file was last written.
    dock: Option<SystemTime>,
    /// The taskbar's theme when the dock's settings were last taken up.
    light: bool,
    unlock: Option<HANDLE>,
    font: fontdue::Font,
    readings: Readings,
    pane: Option<Pane>,
    /// The glass window did open.
    started: bool,
    moved: bool,
    /// A drag is in progress: the window is the user's to place.
    dragging: bool,
    /// Width of the see-through margin, for the drag limits.
    inset: Rc<Cell<i32>>,
    press: Option<Press>,
    /// When the last drag step was drawn, and a cursor spot still to draw.
    stepped: Instant,
    pending: Option<(i32, i32)>,
    proxy: EventLoopProxy<Wake>,
    /// `--shot`: save a frame shortly after the second readings, then exit.
    shot: Option<(Option<Instant>, PathBuf)>,
    /// `GLASSSTAT_DUMP`: when and where to save one live frame.
    dump_at: Option<(Instant, PathBuf)>,
}

/// Paints the pieces (placed from the glass's corner) into `buf`, RGBA of `size`.
fn ink(font: &fontdue::Font, pieces: &[Piece], scale: f32, light: bool, size: (u32, u32), buf: &mut [u8]) {
    let px = 13.0 * scale;
    let inset = INSET * scale;
    for piece in pieces {
        let rgb = match piece.ink {
            Ink::Label => [120, 200, 255],
            Ink::Value(Level::Normal) => [255, 255, 255],
            Ink::Value(Level::High) => [255, 176, 48],
            Ink::Value(Level::Critical) => [255, 80, 80],
        };
        let mut x = inset + piece.x;
        let baseline = inset + piece.y + px * 0.35;
        for ch in piece.text.chars() {
            let (m, bitmap) = font.rasterize(ch, px);
            let left = (x + m.xmin as f32).round() as i32;
            let top = (baseline - m.height as f32 - m.ymin as f32).round() as i32;
            for (i, &a) in bitmap.iter().enumerate() {
                let (gx, gy) = (left + (i % m.width) as i32, top + (i / m.width) as i32);
                if a == 0 || gx < 0 || gy < 0 || gx >= size.0 as i32 || gy >= size.1 as i32 {
                    continue;
                }
                let at = (gy as usize * size.0 as usize + gx as usize) * 4;
                let ink = &mut buf[at..at + 4];
                let a = a.max(ink[3]);
                ink.copy_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
            }
            x += m.advance_width;
        }
    }
    if light {
        halo(buf, size, (1.7 * scale).max(1.0));
    }
}

/// A soft dark rim `radius` px wide around the text, so that the white text
/// still reads where the light look's glass is bright. Straight alpha, RGBA.
fn halo(buf: &mut [u8], (w, h): (u32, u32), radius: f32) {
    let (w, h) = (w as i32, h as i32);
    let text: Vec<u8> = buf.chunks_exact(4).map(|p| p[3]).collect();
    let r = radius.ceil() as i32;
    // full strength next to the text, fading to nothing just past the radius
    let spread: Vec<(i32, i32, f32)> = (-r..=r)
        .flat_map(|y| (-r..=r).map(move |x| (x, y)))
        .filter_map(|(x, y)| {
            let weight = (radius + 1.0 - ((x * x + y * y) as f32).sqrt()).min(1.0);
            (weight > 0.0).then_some((x, y, weight))
        })
        .collect();
    let mut rim = vec![0.0f32; text.len()];
    for (at, &a) in text.iter().enumerate().filter(|(_, a)| **a > 0) {
        let (gx, gy) = (at as i32 % w, at as i32 / w);
        for &(x, y, weight) in &spread {
            let (x, y) = (gx + x, gy + y);
            if x >= 0 && y >= 0 && x < w && y < h {
                let to = &mut rim[(y * w + x) as usize];
                // thin strokes have faint edges: lift them so the rim stays even
                *to = to.max((f32::from(a) / 255.0 * 1.5).min(1.0) * weight * 0.85);
            }
        }
    }
    for (p, under) in buf.chunks_exact_mut(4).zip(rim) {
        if under == 0.0 {
            continue;
        }
        let over = f32::from(p[3]) / 255.0;
        let out = over + under * (1.0 - over);
        for c in &mut p[..3] {
            *c = (f32::from(*c) * over / out).round() as u8;
        }
        p[3] = (out * 255.0).round() as u8;
    }
}

impl App {
    fn open(&self, el: &ActiveEventLoop) -> Option<Pane> {
        let attrs = Window::default_attributes()
            .with_title("GlassStat")
            .with_decorations(false)
            .with_resizable(false)
            .with_visible(false)
            .with_active(false)
            .with_skip_taskbar(true)
            .with_corner_preference(CornerPreference::DoNotRound)
            .with_position(PhysicalPosition::new(self.settings.x, self.settings.y))
            .with_inner_size(PhysicalSize::new(600, 40));
        let window = Arc::new(el.create_window(attrs).ok()?);
        // without this the glass would bend its own picture
        if !live::exclude(&window, true) {
            return None;
        }
        let hwnd = live::hwnd(&window)?;
        snip::no_title_bar(hwnd);
        snip::install(hwnd);
        let inset = self.inset.clone();
        let (moved, changed) = (self.proxy.clone(), self.proxy.clone());
        placement::subclass(
            hwnd,
            Hooks {
                inset: Box::new(move || inset.get()),
                display_changed: Box::new(move || {
                    let _ = changed.send_event(Wake::Displays);
                }),
                move_ended: Box::new(move || {
                    let _ = moved.send_event(Wake::Moved);
                }),
            },
        );
        let scale = window.scale_factor() as f32;
        let lost = self.proxy.clone();
        let d3d = if self.settings.d3d11 && try_d3d11(&std::env::var("GLASSSTAT_LOST").unwrap_or_default()) {
            let tell = self.proxy.clone();
            let made = glass::d3d::D3d::new(&window, self.settings.graphics, move |why| {
                let _ = tell.send_event(Wake::Lost(why));
            });
            made.map_err(|e| log::write(&format!("direct3d 11 not available, using wgpu: {e}"))).ok()
        } else {
            None
        };
        let gpu = match d3d {
            Some(g) => Renderer::D3d(g),
            None => Renderer::Wgpu(Gpu::new(window.clone(), move |why| {
                let _ = lost.send_event(Wake::Lost(why));
            })?),
        };
        log::write(&format!("renderer {}", gpu.name()));
        Some(Pane {
            window,
            gpu,
            capture: None,
            frame: Vec::new(),
            snipped: false,
            missed: 0,
            quiet: 0,
            frozen_on: None,
            scale,
            drawn: None,
        })
    }

    /// Fit the window to the text, then draw what changed. `force`: the window
    /// moved or was uncovered, so draw even if nothing else changed.
    fn redraw(&mut self, force: bool, new_text: bool) {
        // switched off: nothing is captured or drawn
        if !self.settings.on && self.shot.is_none() {
            // nothing to draw is not a hang
            DREW.store(true, Ordering::SeqCst);
            if let Some(p) = &mut self.pane {
                (p.capture, p.drawn) = (None, None);
            }
            return;
        }
        let Some(p) = &mut self.pane else { return };
        let _time = log::stage("redraw");
        let _busy = Busy::start();
        let mut text_due = new_text;
        let font = &self.font;
        let screens = placement::monitors();
        let now = window_rect(&p.window);
        let inset_now = self.inset.get();
        let glass_now = [now[0] + inset_now, now[1] + inset_now, now[2] - inset_now, now[3] - inset_now];
        // the screen it belongs to; during a drag, the one it is over
        let screen_of = match &self.settings.saved {
            Some(saved) if !self.dragging => saved.target(&screens),
            _ => placement::holding(glass_now, &screens),
        };
        let (dpi, work) = screen_of.map_or((f64::from(p.scale), None), |m| (m.scale, Some(m.work)));
        // screen scale times the chosen size, but never more than fits
        let size = work.map_or(self.settings.size, |work| {
            let measure = |t: &str| {
                t.chars().map(|c| font.metrics(c, 13.0).advance_width).sum::<f32>()
            };
            let (cw, ch, _) = strip::layout(&self.readings, &self.settings, &measure, 1.0);
            let content = (cw + 2.0 * INSET, ch + 2.0 * INSET);
            placement::fit_scale(self.settings.size, content, work, dpi)
        });
        let scale = dpi as f32 * size;
        let measure = |t: &str| {
            t.chars().map(|c| font.metrics(c, 13.0 * scale).advance_width).sum::<f32>()
        };
        let (cw, ch, pieces) = strip::layout(&self.readings, &self.settings, &measure, scale);
        let w = (cw + 2.0 * INSET * scale).ceil() as u32;
        let h = (ch + 2.0 * INSET * scale).round() as u32;
        // the strip is a pill as the dock is; the taller shapes get its flyouts' corners
        let mut look = self.look;
        if self.settings.shape != Shape::Strip {
            look[18] = (18.0 * scale / (cw.min(ch) / 2.0)).clamp(0.05, 1.0);
        }
        look[20] = glass::strip_look(look[20], self.settings.frosted);
        if self.settings.frosted {
            // no bend, no colour split, well blurred
            (look[0], look[2], look[3], look[4]) = (0.0, 0.0, 0.85, 0.9);
        }
        // a snip makes the strip visible: reading now would show it inside itself
        let snipping = snip::active() && p.drawn.is_some();
        if !snipping && !self.dragging && p.capture.as_ref().is_some_and(live::Capture::retry_due) {
            p.capture = None;
        }
        // a new size or capture needs a new picture: after the snip
        if snipping && (p.capture.is_none() || p.gpu.size() != (w, h)) {
            p.snipped = true;
            return;
        }
        if p.capture.is_none() || p.gpu.size() != (w, h) {
            let _ = p.window.request_inner_size(PhysicalSize::new(w, h));
            p.gpu.resize(w, h);
            // as the dock clips: barely larger than the glass, on its own curve
            let inset = (INSET * scale).round() as i32;
            let (gw, gh) = (w as i32 - 2 * inset, h as i32 - 2 * inset);
            let round = gw.min(gh) as f32 / 2.0 * look[18];
            live::set_corner(look[17]);
            let outline = [inset - 1, inset - 1, gw + 3, gh + 3];
            live::clip(&p.window, Some((outline, round as i32 + 1)));
            // kept over a change of size: it holds the whole display
            p.frame.clear();
            p.capture = live::Capture::new_on(w as i32 + 2 * MARGIN, h as i32 + 2 * MARGIN, p.gpu.takes_textures());
            text_due = true;
        }
        let inset = (INSET * scale).round() as i32;
        self.inset.set(inset);
        let glass = (w as i32 - 2 * inset, h as i32 - 2 * inset);
        // held to a side, or back to its saved place: a change of shape or
        // screen never leaves it outside
        if !self.dragging
            && let Some(work) = work
        {
            let target = if self.settings.held() {
                let gap = (strip::MARGIN_TO_EDGE as f64 * dpi).round() as i32;
                Some(strip::place(self.settings.anchor, work, glass, gap))
            } else if let Some(saved) = &self.settings.saved {
                saved.resolve(&screens, glass)
            } else {
                // first run: keep the old position, inside the screen
                let (x, y) = (self.settings.x + inset, self.settings.y + inset);
                Some(placement::clamp([x, y, x + glass.0, y + glass.1], &screens))
            };
            if let Some((x, y)) = target {
                let to = PhysicalPosition::new(x - inset, y - inset);
                if p.window.outer_position().is_ok_and(|now| now != to) {
                    p.window.set_outer_position(to);
                }
                if self.settings.saved.is_none() {
                    let rect = [x, y, x + glass.0, y + glass.1];
                    self.settings.saved = Saved::capture(rect, &screens);
                }
            }
        }
        let Ok(at) = p.window.inner_position() else { return };
        let force = force || p.frame.is_empty();
        // dragged, it moves over one picture of the screen, as the dock does
        let screen = p.window.current_monitor().map(|m| {
            let (o, s) = (m.position(), m.size());
            [o.x, o.y, s.width as i32, s.height as i32]
        });
        if self.dragging
            && let Some(m) = screen
        {
            freeze_on(p, m);
        }
        let held = snipping;
        let fresh = !held && !p.gpu.frozen() && {
            let again = std::mem::take(&mut p.snipped) || p.frame.is_empty();
            let got = take_backdrop(p, (at.x - MARGIN, at.y - MARGIN), again);
            if again && desktop_reachable() && stuck(&mut p.missed, got) {
                self.unstick();
                return;
            }
            got
        };
        p.snipped |= held;
        if text_due {
            let size = p.gpu.size();
            let mut buf = vec![0u8; (size.0 * size.1 * 4) as usize];
            ink(&self.font, &pieces, scale, self.look[20] > 1.5, size, &mut buf);
            p.gpu.ink(&buf);
        }
        if fresh || text_due || force {
            let [mx, my, mw, mh] = screen.unwrap_or([0, 0, 1920, 1080]);
            // the shader places a frozen picture from its screen's corner
            let (ox, oy) = if p.gpu.frozen() { (mx, my) } else { (0, 0) };
            let origin = [(at.x - ox) as f32, (at.y - oy) as f32];
            p.gpu.globals(origin, [mw as f32, mh as f32], scale, look);
            p.gpu.draw();
            dump_due(&mut self.dump_at, &mut p.gpu);
        }
        p.drawn = Some(Drawn { scale, look, screen: screen.unwrap_or([0, 0, 1920, 1080]) });
    }

    /// New pixels behind a window at rest: read them and draw, with no layout.
    fn fresh_backdrop(&mut self) {
        let _time = log::stage("backdrop");
        // dragged, the glass shows the picture taken at the start
        if self.dragging {
            return;
        }
        let light = self.pane.as_ref().is_some_and(|p| {
            !self.dragging && !p.gpu.frozen() && p.capture.is_some() && !p.frame.is_empty()
        });
        let _busy = Busy::start();
        let (true, Some(p)) = (light, &mut self.pane) else { return self.redraw(false, false) };
        let Some(d) = p.drawn else { return self.redraw(false, false) };
        if snip::active() {
            p.snipped = true;
            return;
        }
        let Ok(at) = p.window.inner_position() else { return };
        let again = std::mem::take(&mut p.snipped);
        let fresh = take_backdrop(p, (at.x - MARGIN, at.y - MARGIN), again);
        if fresh {
            let origin = [at.x as f32, at.y as f32];
            p.gpu.globals(origin, [d.screen[2] as f32, d.screen[3] as f32], d.scale, d.look);
            p.gpu.draw();
            dump_due(&mut self.dump_at, &mut p.gpu);
        }
    }

    /// One step of a drag: draw the glass as it will look at the new spot,
    /// wait for the GPU, then move the window (`tests/drag_lag.py` measures how
    /// far the picture is from the window).
    fn step(&mut self, cursor: (i32, i32)) {
        let _busy = Busy::start();
        let _time = log::stage("drag step");
        self.stepped = Instant::now();
        self.pending = None;
        let (Some(p), Some(press)) = (&mut self.pane, &self.press) else { return };
        let Some(d) = p.drawn else { return };
        let Some(hwnd) = live::hwnd(&p.window) else { return };
        let (Ok(outer), Ok(inner)) = (p.window.outer_position(), p.window.inner_position()) else {
            return;
        };
        let size = p.window.outer_size();
        let inset = self.inset.get();
        let r = press.grab.drag(cursor, (size.width as i32, size.height as i32), inset, &press.screens);
        if (r[0], r[1]) == (outer.x, outer.y) {
            return;
        }
        let glass = [r[0] + inset, r[1] + inset, r[2] - inset, r[3] - inset];
        let screen = placement::screen_of(glass).unwrap_or(d.screen);
        freeze_on(p, screen);
        let at = (inner.x - outer.x + r[0], inner.y - outer.y + r[1]);
        let (ox, oy) = if p.gpu.frozen() { (screen[0], screen[1]) } else { (0, 0) };
        let origin = [(at.0 - ox) as f32, (at.1 - oy) as f32];
        p.gpu.globals(origin, [screen[2] as f32, screen[3] as f32], d.scale, d.look);
        // wait for the screen's next composition first: the frame drawn now and
        // the move made after it then land in the same one
        // the screen's own refresh, then the compositor's: with screens of
        // different rates the compositor's alone is not the strip's screen's
        graphics::wait_vblank(hwnd);
        let _ = unsafe { DwmFlush() };
        p.gpu.draw();
        p.gpu.wait();
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        let _ = unsafe { SetWindowPos(hwnd, None, r[0], r[1], 0, 0, flags) };
        (self.settings.x, self.settings.y) = (r[0], r[1]);
    }

    /// Test hook (`GLASSSTAT_DRAG_STEPS`): drag the window along a path by the
    /// steps a real drag takes, without any mouse input, log each step's time
    /// (`GLASSSTAT_TIMING`) and exit.
    fn drag_steps(&mut self, el: &ActiveEventLoop) {
        let Some(p) = &self.pane else { return };
        let r = window_rect(&p.window);
        let c = ((r[0] + r[2]) / 2, (r[1] + r[3]) / 2);
        let grab = Grab::new(c, r);
        self.press = Some(Press { cursor: c, grab, screens: placement::monitors(), moving: true });
        self.dragging = true;
        let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<i32>().ok());
        // quick swings back and forth, as a hand shakes a window
        let pace = number("GLASSSTAT_DRAG_PACE").unwrap_or(4).max(1);
        let half = (320 / pace).max(1);
        for i in 0..number("GLASSSTAT_DRAG_STEPS").unwrap_or(180).max(180) {
            let k = i % (2 * half);
            let dx = pace * if k < half { k } else { 2 * half - k };
            let t = Instant::now();
            self.step((c.0 + dx, c.1 + i % 3));
            // to be measured by a screen capture, it must be in the captures
            if i == 1
                && std::env::var_os("GLASSSTAT_DRAG_SEEN").is_some()
                && let Some(p) = &self.pane
            {
                live::exclude(&p.window, false);
            }
            timing("step", t);
            std::thread::sleep(Duration::from_millis(8));
        }
        self.press = None;
        self.thaw();
        el.exit();
    }

    /// The pointer moved with the button down on the glass.
    fn pointer_moved(&mut self) {
        let Some(press) = &mut self.press else { return };
        let Some(cursor) = cursor() else { return };
        // the release went elsewhere (the capture was taken away)
        if abandoned(true, left_held()) {
            return self.released();
        }
        if !press.moving {
            let threshold = unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) };
            if !placement::beyond(threshold, press.cursor, cursor) {
                return;
            }
            // only now, not at a mere click, the picture of the screen is taken
            press.moving = true;
            self.dragging = true;
        }
        if self.stepped.elapsed() >= STEP {
            self.step(cursor);
        } else {
            self.pending = Some(cursor);
        }
    }

    /// The left button is up: a click does nothing, a drag ends.
    fn released(&mut self) {
        let Some(press) = self.press.take() else { return };
        if let Some(c) = self.pending.take() {
            self.press = Some(press);
            self.step(c);
            self.press.take();
        } else if !press.moving {
            return;
        }
        let _ = self.proxy.send_event(Wake::Moved);
    }

    /// Back to the live screen after a drag.
    fn thaw(&mut self) {
        self.dragging = false;
        if let Some(p) = &mut self.pane
            && p.gpu.frozen()
        {
            p.gpu.thaw();
            p.frame.clear();
            if let Some(c) = &mut p.capture {
                c.pause(false);
            }
        }
    }

    /// "Always on top" again: any later topmost window (the taskbar, the dock,
    /// another pinned app) lands above the strip. Not while a menu is open,
    /// which the strip would cover.
    /// No picture comes from behind the window: the glass would keep showing
    /// an old one. A new copy starts capture afresh, a few times at most.
    fn unstick(&mut self) {
        log::write(&format!("no picture from behind the strip: {}", live::diagnose()));
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
        let history = std::env::var("GLASSSTAT_STUCK").unwrap_or_default();
        if let Some(history) = lost_restart(&history, now) {
            self.moved = true;
            self.save();
            replace_with("GLASSSTAT_STUCK", &history);
        }
    }

    fn stay_on_top(&self) {
        let Some(hwnd) = self.pane.as_ref().and_then(|p| live::hwnd(&p.window)) else { return };
        if self.settings.on && raises(self.settings.topmost, self.dragging, popup_open()) {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let _ = unsafe { SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags) };
        }
    }

    /// Take up the dock's settings again if they were saved.
    fn follow_dock(&mut self) {
        let Some(path) = dock_settings() else { return };
        let stamp = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let light = windows_is_light();
        if stamp == self.dock && light == self.light {
            return;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { return };
        (self.dock, self.light) = (stamp, light);
        self.look = glass::look(&text, light);
        // the corners may have changed: clip and capture again
        if let Some(p) = &mut self.pane {
            p.capture = None;
        }
    }

    /// Stacking and click-through, then a redraw with the new choices.
    fn apply(&mut self) {
        if let Some(p) = &mut self.pane {
            p.capture = None;
        }
        crate::tray::set_shown(self.settings.on);
        crate::sensors::want(&self.settings);
        if let Some(p) = &self.pane {
            p.window.set_visible(self.settings.on || self.shot.is_some());
        }
        if let Some(p) = &self.pane {
            p.window.set_window_level(if self.settings.topmost {
                WindowLevel::AlwaysOnTop
            } else {
                WindowLevel::Normal
            });
            // last, as winit rewrites the style when the level changes
            if let Some(hwnd) = live::hwnd(&p.window) {
                crate::set_strip_style(hwnd, self.settings.click_through);
            }
        }
        self.redraw(true, true);
    }

    fn picked(&mut self, el: &ActiveEventLoop, action: Action) {
        match action {
            Action::Exit => {
                // ticks made before Exit are kept
                self.moved = true;
                self.save();
                el.exit();
            }
            Action::Restart => {
                self.moved = true;
                self.save();
                el.exit();
            }
            Action::Changed => {
                self.moved = true;
                self.apply();
                self.save();
            }
            Action::None => {}
        }
    }

    /// In Auto, a screen driven by the other GPU wants a new copy drawing on it.
    fn follow_screen(&mut self, el: &ActiveEventLoop) {
        // the wanted driver is not there: a new copy would end up here again
        if glass::ANY_DRIVER.load(Ordering::SeqCst) {
            return;
        }
        let _busy = Busy::start(); // asks the graphics driver
        let s = &self.settings;
        let (x, y) = graphics::spot(s.x, s.y, s.saved.as_ref(), &placement::monitors());
        let wanted = graphics::wanted_at(s.graphics, x, y);
        let loaded = std::env::var("VK_LOADER_DRIVERS_SELECT").unwrap_or_default();
        if graphics::needs_restart(wanted, &loaded) && crate::restart() {
            self.picked(el, Action::Restart);
        }
    }

    fn save(&mut self) {
        if std::mem::take(&mut self.moved) {
            let _ = std::fs::write(&self.path, self.settings.write());
        }
    }
}

impl ApplicationHandler<Wake> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        el.listen_device_events(DeviceEvents::Never);
        if self.pane.is_some() {
            return;
        }
        self.pane = self.open(el);
        if self.pane.is_none() {
            return el.exit();
        }
        self.started = true;
        self.redraw(true, true);
        self.apply();
    }

    fn user_event(&mut self, el: &ActiveEventLoop, wake: Wake) {
        match wake {
            Wake::Menu => {
                if let Some((action, mut settings)) = crate::tray::take() {
                    // the strip knows where it is better than the file does
                    (settings.x, settings.y) = (self.settings.x, self.settings.y);
                    settings.saved = self.settings.saved.clone();
                    self.settings = settings;
                    self.picked(el, action);
                }
            }
            Wake::Backdrop => {
                let t = Instant::now();
                self.fresh_backdrop();
                timing("backdrop", t);
            }
            Wake::Moved => {
                self.thaw();
                if let Some(p) = &self.pane {
                    let r = window_rect(&p.window);
                    let i = self.inset.get();
                    let glass = [r[0] + i, r[1] + i, r[2] - i, r[3] - i];
                    self.settings.saved = Saved::capture(glass, &placement::monitors());
                    (self.settings.x, self.settings.y) = (r[0], r[1]);
                    self.moved = true;
                }
                self.save();
                self.follow_screen(el);
                self.redraw(true, true);
            }
            Wake::Lost(why) => {
                log::write(&format!("graphics device lost: {why}"));
                let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
                let history = std::env::var("GLASSSTAT_LOST").unwrap_or_default();
                let started = match lost_restart(&history, now) {
                    Some(history) => crate::restart_with("GLASSSTAT_LOST", &history),
                    // it keeps failing: go on as the plain strip, with no GPU
                    None => crate::restart_with("GLASSSTAT_PLAIN", "1"),
                };
                if started {
                    self.picked(el, Action::Restart);
                }
            }
            Wake::Displays => {
                reread(&mut self.press, placement::monitors);
                self.follow_screen(el);
                if let Some(p) = &mut self.pane {
                    p.capture = None;
                }
                self.redraw(true, true);
            }
            Wake::Readings(r) => {
                // the second sample, so that every rate has a value
                if let Some((when, _)) = &mut self.shot
                    && self.readings.mem_pct.is_some()
                {
                    when.get_or_insert(Instant::now() + Duration::from_millis(100));
                }
                self.readings = r;
                // twice running, so that waking from sleep does not count
                if let Some(p) = &mut self.pane {
                    p.quiet = if p.capture.is_some() && live::stalled() { p.quiet + 1 } else { 0 };
                    if p.quiet > 0 && p.quiet % 2 == 0 && desktop_reachable() {
                        self.unstick();
                    }
                }
                // switched off, only a second launch is listened for
                if !self.settings.on && self.shot.is_none() {
                    if crate::unlock_asked(self.unlock) {
                        (self.settings.on, self.moved) = (true, true);
                        self.apply();
                        self.save();
                    }
                    return;
                }
                // test hook: the same text every run, to compare renderers
                if self.shot.is_some() && std::env::var_os("GLASSSTAT_SHOT_FIXED").is_some() {
                    self.readings = fixed_readings();
                }
                if crate::unlock_asked(self.unlock) && self.settings.click_through {
                    self.settings.click_through = false;
                    self.moved = true;
                    self.apply();
                }
                // a release that never reached us (lock screen, UAC, Ctrl+Alt+Del)
                // would leave the strip frozen and its readings stopped
                if abandoned(self.press.is_some(), left_held()) {
                    self.released();
                }
                self.save();
                self.follow_dock();
                self.stay_on_top();
                if !self.dragging {
                    self.redraw(false, true);
                }
                if std::env::var_os("GLASSSTAT_DRAG_STEPS").is_some() && self.readings.mem_pct.is_some() {
                    self.drag_steps(el);
                }
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::RedrawRequested => self.redraw(true, false),
            // drawn here because a drag runs its own loop
            WindowEvent::Moved(at) => {
                let t = Instant::now();
                // Windows also moves windows when a screen goes: only a drag is kept
                if self.dragging {
                    (self.settings.x, self.settings.y) = (at.x, at.y);
                }
                // our own drag step drew this spot before moving there
                if self.press.as_ref().is_some_and(|p| p.moving) {
                    return;
                }
                self.redraw(true, false);
                timing("moved", t);
            }
            WindowEvent::MouseInput { state: ElementState::Released, button: MouseButton::Left, .. } => {
                self.released();
            }
            WindowEvent::CursorMoved { .. } => self.pointer_moved(),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(p) = &mut self.pane {
                    (p.scale, p.capture) = (scale_factor as f32, None);
                }
                self.redraw(true, true);
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button, .. } => {
                let Some(p) = &self.pane else { return };
                if button == MouseButton::Left && self.settings.draggable() {
                    // moved by hand, not by Windows' move loop: see `step`
                    if let Some(c) = cursor() {
                        let grab = Grab::new(c, window_rect(&p.window));
                        let screens = placement::monitors();
                        self.press = Some(Press { cursor: c, grab, screens, moving: false });
                    }
                } else if button == MouseButton::Right
                    && let Some(hwnd) = live::hwnd(&p.window)
                {
                    let action = menu::show(hwnd, &mut self.settings);
                    self.picked(el, action);
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if let Some(c) = self.pending {
            let due = self.stepped + STEP;
            if Instant::now() >= due {
                self.step(c);
            } else {
                return el.set_control_flow(ControlFlow::WaitUntil(due));
            }
        }
        let Some((Some(when), path)) = &self.shot else {
            return el.set_control_flow(ControlFlow::Wait);
        };
        if Instant::now() < *when {
            return el.set_control_flow(ControlFlow::WaitUntil(*when));
        }
        let path = path.clone();
        // test hook: render the way a drag does, from one picture of the screen
        self.dragging = std::env::var_os("GLASSSTAT_SHOT_DRAG").is_some();
        self.redraw(true, true);
        if let Some(p) = &mut self.pane {
            let _ = p.gpu.dump(&path);
        }
        el.exit();
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.save();
        self.pane = None;
    }
}

/// While dragged the glass shows one picture of the screen it is over, as the
/// dock does; taken again only when it crosses to another screen.
fn freeze_on(p: &mut Pane, m: [i32; 4]) {
    if snip::active() || (p.gpu.frozen() && p.frozen_on == Some(m)) {
        return;
    }
    let mut all = Vec::new();
    let Some(mut c) = live::Capture::new_on(m[2], m[3], p.gpu.takes_textures()) else { return };
    let gpu = &mut p.gpu;
    let mut frozen = false;
    match c.take(m[0], m[1], &mut all, true, &mut |t| {
        frozen = gpu.freeze_texture(t);
        frozen
    }) {
        live::Got::Ram => {
            gpu.freeze(&all, m[2] as u32, m[3] as u32);
            frozen = true;
        }
        live::Got::Gpu | live::Got::Nothing => {}
    }
    drop(c);
    if frozen {
        p.frozen_on = Some(m);
        if let Some(c) = &mut p.capture {
            c.pause(true);
        }
    }
}

/// New pixels from behind the window, if any, handed to the renderer: as a
/// texture when the capture stayed on the GPU, else from RAM.
fn take_backdrop(p: &mut Pane, (x, y): (i32, i32), again: bool) -> bool {
    let Pane { capture, gpu, frame, .. } = p;
    let Some(c) = capture else { return false };
    match c.take(x, y, frame, again, &mut |t| gpu.backdrop_texture(t)) {
        live::Got::Ram => {
            gpu.backdrop(frame);
            true
        }
        live::Got::Gpu => {
            // `frame` empty means "no backdrop yet" (a forced read each time):
            // the pixels are on the GPU, so mark that there are some
            if frame.is_empty() {
                frame.push(0);
            }
            true
        }
        live::Got::Nothing => false,
    }
}

/// Test hook (`GLASSSTAT_DUMP=<file>`): once, 6.5 s after start, the live
/// frame as drawn, to show what a measurement ran over.
fn dump_due(at: &mut Option<(Instant, PathBuf)>, gpu: &mut Renderer) {
    if at.as_ref().is_some_and(|(when, _)| Instant::now() >= *when)
        && let Some((_, path)) = at.take()
    {
        let _ = gpu.dump(&path);
    }
}

/// Readings that never change, in every ink colour (normal, high, critical).
fn fixed_readings() -> Readings {
    Readings {
        cpu_pct: Some(12.0),
        cpu_ghz: Some(3.2),
        mem_pct: Some(97.0),
        gpu_pct: Some(85.0),
        gpu_temp: Some(64.0),
        gpu_mem_pct: Some(40.0),
        disk_read: Some(1.5e6),
        disk_write: Some(2.0e4),
        net_down: Some(3.0e5),
        net_up: Some(1.0e4),
        uptime_secs: Some(200_000.0),
        ..Readings::default()
    }
}

/// Reads that must bring nothing, in a row, before the capture is given up on:
/// each waits a quarter second, so a few seconds.
const STUCK: u32 = 12;

/// Count forced reads that brought nothing; true each time it is time to act
/// (`lost_restart` limits how often that restarts).
fn stuck(missed: &mut u32, fresh: bool) -> bool {
    *missed = if fresh { 0 } else { missed.saturating_add(1) };
    *missed > 0 && *missed % STUCK == 0
}

/// False on the lock screen or a UAC prompt, where nothing can be captured.
fn desktop_reachable() -> bool {
    unsafe {
        let Ok(d) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) else { return false };
        let _ = CloseDesktop(d);
        true
    }
}

/// A menu, a screen clipping or one of Windows' popups is up: something the
/// strip must not cover. Also asked by the plain strip.
pub(crate) fn popup_open() -> bool {
    let menu = unsafe { FindWindowW(w!("#32768"), None).is_ok_and(|m| IsWindowVisible(m).as_bool()) };
    // the plain strip has no key hook to say so: look at what is in front too
    menu || snip::active() || snip::snipping_in_front() || passing_window(&front_class())
}

pub(crate) fn raises(topmost: bool, dragging: bool, in_the_way: bool) -> bool {
    topmost && !dragging && !in_the_way
}

/// Windows' own popups, gone as soon as they are left: the tray's hidden icons,
/// Start, search, notifications, quick settings, Alt+Tab, a screen clipping.
/// The strip must not push itself over them.
fn passing_window(class: &str) -> bool {
    [
        "TopLevelWindowForOverflowXamlIsland",
        "NotifyIconOverflowWindow",
        "Windows.UI.Core.CoreWindow",
        "ControlCenterWindow",
        "XamlExplorerHostIslandWindow",
    ]
    .contains(&class)
}

fn front_class() -> String {
    let mut class = [0u16; 64];
    let len = unsafe { GetClassNameW(GetForegroundWindow(), &mut class) }.max(0) as usize;
    String::from_utf16_lossy(&class[..len])
}

/// The physical button that acts as the left one (swapped for left-handers).
fn left_key(swapped: bool) -> VIRTUAL_KEY {
    if swapped { VK_RBUTTON } else { VK_LBUTTON }
}

/// Whether the left button is down now. Not `GetKeyState`: that is this
/// thread's view, and stays "down" when the release went to another window.
fn left_held() -> bool {
    let key = left_key(unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0);
    (unsafe { GetAsyncKeyState(i32::from(key.0)) }) < 0
}

/// A press on the glass whose button is no longer held: its release was lost.
fn abandoned(pressed: bool, held: bool) -> bool {
    pressed && !held
}

fn cursor() -> Option<(i32, i32)> {
    let mut p = windows::Win32::Foundation::POINT::default();
    unsafe { GetCursorPos(&mut p) }.ok().map(|()| (p.x, p.y))
}

/// With `GLASSSTAT_TIMING` set, how long a step took goes to stderr.
fn timing(what: &str, since: Instant) {
    if std::env::var_os("GLASSSTAT_TIMING").is_some() {
        eprintln!("{what} {:.3} ms", since.elapsed().as_secs_f64() * 1e3);
    }
}

/// The window's outer rectangle on the desktop.
fn window_rect(window: &Window) -> [i32; 4] {
    let at = window.outer_position().unwrap_or_default();
    let size = window.outer_size();
    [at.x, at.y, at.x + size.width as i32, at.y + size.height as i32]
}

/// Whether the taskbar's theme is light, read as the dock app reads it.
fn windows_is_light() -> bool {
    let (mut value, mut size) = (0u32, 4u32);
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&raw mut size),
        )
    };
    read.is_ok() && value != 0
}

/// the dock app's settings file, found as the dock app finds it.
fn dock_settings() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("WIN_GLASS_SETTINGS") {
        return Some(p.into());
    }
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(r"win-glass\settings.txt"))
}

/// False if glass cannot start here (the caller falls back to the plain strip).
pub fn run(
    settings: Settings,
    path: PathBuf,
    shot: Option<PathBuf>,
    unlock: Option<HANDLE>,
) -> bool {
    let font = std::fs::read(crate::install::windows_folder().join(r"Fonts\seguisb.ttf"))
        .ok()
        .and_then(|b| fontdue::Font::from_bytes(b, fontdue::FontSettings::default()).ok());
    let (Some(font), Ok(events)) = (font, EventLoop::<Wake>::with_user_event().build()) else {
        return false;
    };
    let _ = menu::startup_cached(); // read now, so the menu never waits for it
    if shot.is_none() {
        let mark = marker();
        let age = std::fs::metadata(&mark)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .map_or(u64::MAX, |d| d.as_secs());
        let text = std::fs::read_to_string(&mark).unwrap_or_default();
        if give_up(&text, age) {
            log::write("glass hung on earlier starts: plain strip for now");
            return false;
        }
        let n = text.trim().parse::<u32>().unwrap_or(0).saturating_add(1);
        let _ = std::fs::write(&mark, n.to_string());
        watchdog();
    }
    let proxy = events.create_proxy();
    live::set_waker(move || {
        let _ = proxy.send_event(Wake::Backdrop);
    });
    // a --shot run is a test: it puts nothing in the tray
    if shot.is_none() {
        let proxy = events.create_proxy();
        crate::tray::spawn(move || {
            let _ = proxy.send_event(Wake::Menu);
        });
    }
    // sensors on their own thread: a slow counter must not stall a drag
    let proxy = events.create_proxy();
    let (acpi, interval) = (settings.acpi_temp, settings.interval_ms);
    crate::sensors::want(&settings);
    std::thread::spawn(move || {
        let Some(mut sampler) = Sampler::new(acpi) else { return };
        std::thread::sleep(Duration::from_millis(200));
        // off, the tick goes on (a second launch is heard by it) but reads nothing
        let mut read = || if crate::tray::shown() { sampler.fresh() } else { sampler.sample() };
        // locked or display off: nothing is read or drawn
        loop {
            // still read while away: that is what closes the sources
            let readings = read();
            if !crate::glass::live::away() && proxy.send_event(Wake::Readings(readings)).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(u64::from(interval)));
        }
    });
    let mut app = App {
        look: glass::look("", false),
        dock: None,
        light: false,
        unlock,
        settings,
        path,
        font,
        readings: Readings::default(),
        pane: None,
        started: false,
        moved: false,
        dragging: false,
        inset: Rc::default(),
        press: None,
        stepped: Instant::now(),
        pending: None,
        proxy: events.create_proxy(),
        shot: shot.map(|p| (None, p)),
        dump_at: crate::test_path("GLASSSTAT_DUMP").map(|f| (Instant::now() + Duration::from_millis(6500), f)),
    };
    app.follow_dock();
    let watched = app.shot.is_none();
    let ran = events.run_app(&mut app).is_ok() && app.started;
    ENDED.store(true, Ordering::SeqCst);
    if watched {
        // it ended by itself, so it did not hang
        let _ = std::fs::remove_file(marker());
    }
    // the tray icon and shortcut report to the event loop that is gone now:
    // a new copy runs the plain strip with its own
    if !ran && watched && crate::restart_with("GLASSSTAT_PLAIN", "1") {
        log::write("glass could not start: continuing as the plain strip");
        return true;
    }
    ran
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glass_that_never_draws_or_stalls_is_hung() {
        assert!(!hung(false, 10_000, 0));
        assert!(hung(false, 20_000, 0));
        assert!(!hung(true, 600_000, 0)); // idle for hours is fine
        assert!(!hung(true, 600_000, 599_000 + 1)); // a draw begun 1 s ago
        assert!(hung(true, 600_000, 590_000 + 1)); // a draw stuck for 10 s
        assert!(hung(false, 20_000, 1)); // stuck in the very first draw
    }

    #[test]
    fn sleep_does_not_count_as_a_hang() {
        let night = Duration::from_secs(8 * 3600);
        assert!(!hung(true, 1000 + awake_step(night), 1000 + 1));
        assert_eq!(awake_step(POLL), 250);
    }

    #[test]
    fn two_hung_starts_skip_the_glass_for_a_day() {
        assert!(!give_up("", 5));
        assert!(!give_up("1", 5));
        assert!(give_up("2", 5));
        assert!(!give_up("2", GIVE_UP_FOR + 1));
        assert!(!give_up("junk", 5));
    }

    #[test]
    fn white_text_gets_a_dark_rim() {
        let mut buf = vec![0u8; 9 * 9 * 4];
        buf[(4 * 9 + 4) * 4..][..4].copy_from_slice(&[255, 255, 255, 255]);
        super::halo(&mut buf, (9, 9), 2.0);
        let at = |x: usize, y: usize| &buf[(y * 9 + x) * 4..][..4];
        assert_eq!(at(4, 4), [255, 255, 255, 255]);
        assert_eq!(&at(5, 4)[..3], [0, 0, 0]);
        assert!(at(5, 4)[3] > 180 && at(0, 0)[3] == 0);
    }

    #[test]
    fn the_strip_is_raised_only_when_asked_and_not_over_a_menu() {
        assert!(super::raises(true, false, false));
        assert!(!super::raises(false, false, false) && !super::raises(true, true, false) && !super::raises(true, false, true));
    }

    #[test]
    fn a_screen_change_mid_drag_rereads_the_screens() {
        let screen = |name: &str| Monitor { name: name.into(), work: [0, 0, 800, 600], scale: 1.0, primary: true };
        let grab = Grab::new((0, 0), [0, 0, 10, 10]);
        let mut press = Some(Press { cursor: (0, 0), grab, screens: vec![screen("a"), screen("gone")], moving: true });
        reread(&mut press, || vec![screen("a")]);
        assert_eq!(press.unwrap().screens, vec![screen("a")]);
        reread(&mut None, || panic!("read with no press"));
    }

    #[test]
    fn the_strip_stays_off_windows_own_popups() {
        assert!(super::passing_window("TopLevelWindowForOverflowXamlIsland"));
        assert!(super::passing_window("Windows.UI.Core.CoreWindow"));
        // the taskbar and ordinary programs may not keep it underneath
        assert!(!super::passing_window("Shell_TrayWnd") && !super::passing_window("Chrome_WidgetWin_1"));
    }

    #[test]
    fn a_lost_release_ends_the_press() {
        assert!(abandoned(true, false));
        assert!(!abandoned(true, true));
        assert!(!abandoned(false, false));
    }

    #[test]
    fn a_capture_that_brings_nothing_is_acted_on_now_and_then() {
        let mut missed = 0;
        let acts: Vec<bool> = (0..30).map(|_| super::stuck(&mut missed, false)).collect();
        assert_eq!(acts.iter().filter(|a| **a).count(), 2);
        assert!(acts[super::STUCK as usize - 1]);
        assert!(!super::stuck(&mut missed, true) && missed == 0);
    }

    #[test]
    fn a_second_lost_device_falls_back_to_wgpu() {
        assert!(super::try_d3d11("") && super::try_d3d11("1000"));
        assert!(!super::try_d3d11("1000,1001"));
    }

    #[test]
    fn a_lost_device_restarts_a_few_times_and_no_more() {
        let mut history = String::new();
        for now in [1000, 1001, 1002] {
            history = lost_restart(&history, now).expect("allowed");
        }
        assert_eq!(history, "1000,1001,1002");
        assert_eq!(lost_restart(&history, 1003), None);
        // old ones are forgotten
        assert_eq!(lost_restart(&history, 1000 + LOST_WINDOW).as_deref(), Some("1001,1002,1600"));
    }

    #[test]
    fn swapped_buttons_watch_the_right_key() {
        assert_eq!(left_key(false), VK_LBUTTON);
        assert_eq!(left_key(true), VK_RBUTTON);
    }
}
