//! Where the strip may be: monitors, clamping, saved positions and fitting.
//! Rectangles are `[left, top, right, bottom]` in physical desktop pixels.


use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromRect,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR};

/// Space kept free around a shape that had to be shrunk, in unscaled pixels.
const EDGE: f64 = 8.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    /// The device interface path, which survives a renumbering of the screens;
    /// `\\.\DISPLAYn` if Windows gives none.
    pub name: String,
    pub work: [i32; 4],
    /// 1.0 is 96 dpi.
    pub scale: f64,
    pub primary: bool,
}

fn wide(text: &[u16]) -> String {
    let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

/// The screens attached now. Needs a DPI-aware process for true pixels.
pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn add(m: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        let list = unsafe { &mut *(list.0 as *mut Vec<Monitor>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let base = (&raw mut info).cast::<MONITORINFO>();
        if unsafe { GetMonitorInfoW(m, base) }.as_bool() {
            let mut device = DISPLAY_DEVICEW {
                cb: size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            let found = unsafe {
                EnumDisplayDevicesW(
                    PCWSTR(info.szDevice.as_ptr()),
                    0,
                    &mut device,
                    EDD_GET_DEVICE_INTERFACE_NAME,
                )
            }
            .as_bool();
            let mut name = if found { wide(&device.DeviceID) } else { String::new() };
            if name.is_empty() {
                name = wide(&info.szDevice);
            }
            let (mut x, mut y) = (96, 96);
            let _ = unsafe { GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut x, &mut y) };
            let r = info.monitorInfo.rcWork;
            list.push(Monitor {
                name,
                work: [r.left, r.top, r.right, r.bottom],
                scale: f64::from(x) / 96.0,
                primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            });
        }
        true.into()
    }
    let mut list: Vec<Monitor> = Vec::new();
    let data = LPARAM((&raw mut list) as isize);
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(add), data) };
    list
}

fn overlap(a: [i32; 4], b: [i32; 4]) -> i64 {
    let w = i64::from(a[2].min(b[2])) - i64::from(a[0].max(b[0]));
    let h = i64::from(a[3].min(b[3])) - i64::from(a[1].max(b[1]));
    w.max(0) * h.max(0)
}

/// Squared distance between two rectangles, 0 if they touch.
fn distance(a: [i32; 4], b: [i32; 4]) -> i64 {
    let x = i64::from((b[0] - a[2]).max(a[0] - b[2]).max(0));
    let y = i64::from((b[1] - a[3]).max(a[1] - b[3]).max(0));
    x * x + y * y
}

/// The monitor holding most of `window`, else the nearest one.
pub fn holding(window: [i32; 4], monitors: &[Monitor]) -> Option<&Monitor> {
    monitors.iter().min_by_key(|m| (-overlap(window, m.work), distance(window, m.work)))
}

/// Keeps a span of `len` inside `from..to`; one too long starts at `from`.
fn within(at: i32, len: i32, from: i32, to: i32) -> i32 {
    at.min(to - len).max(from)
}

/// The corner nearest `window`'s at which it is wholly inside one work area.
/// Without monitors it stays where it is.
pub fn clamp(window: [i32; 4], monitors: &[Monitor]) -> (i32, i32) {
    let [l, t, r, b] = window;
    holding(window, monitors).map_or((l, t), |m| {
        let [left, top, right, bottom] = m.work;
        (within(l, r - l, left, right), within(t, b - t, top, bottom))
    })
}

/// A position that means the same on any resolution or scale: the monitor, and
/// how far along its free space (work area less window) the corner sits.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub monitor: String,
    pub fx: f64,
    pub fy: f64,
}

impl Saved {
    /// The record of where `window` is now. Call only for a move by the user.
    pub fn capture(window: [i32; 4], monitors: &[Monitor]) -> Option<Self> {
        let m = holding(window, monitors)?;
        let [l, t, r, b] = window;
        let part = |at: i32, len: i32, from: i32, to: i32| {
            let free = to - from - len;
            if free > 0 { (f64::from(at - from) / f64::from(free)).clamp(0.0, 1.0) } else { 0.0 }
        };
        Some(Self {
            monitor: m.name.clone(),
            fx: part(l, r - l, m.work[0], m.work[2]),
            fy: part(t, b - t, m.work[1], m.work[3]),
        })
    }

    /// The monitor this record goes on now: its own, else the primary.
    pub fn target<'a>(&self, monitors: &'a [Monitor]) -> Option<&'a Monitor> {
        monitors
            .iter()
            .find(|m| m.name == self.monitor)
            .or_else(|| monitors.iter().find(|m| m.primary))
            .or_else(|| monitors.first())
    }

    /// The corner for a window of `size`. The record is not changed, so the
    /// strip goes back when a missing monitor returns.
    pub fn resolve(&self, monitors: &[Monitor], size: (i32, i32)) -> Option<(i32, i32)> {
        let [left, top, right, bottom] = self.target(monitors)?.work;
        let at = |from: i32, to: i32, len: i32, f: f64| {
            from + (f64::from((to - from - len).max(0)) * f).round() as i32
        };
        Some((at(left, right, size.0, self.fx), at(top, bottom, size.1, self.fy)))
    }

    /// `fx,fy,monitor`: the name is last, so it may hold anything but a newline.
    pub fn write(&self) -> String {
        format!("{:.5},{:.5},{}", self.fx, self.fy, self.monitor)
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.trim().splitn(3, ',');
        let mut part = || {
            let f: f64 = parts.next()?.parse().ok()?;
            f.is_finite().then(|| f.clamp(0.0, 1.0))
        };
        let (fx, fy) = (part()?, part()?);
        let monitor = parts.next().filter(|m| !m.is_empty())?.to_string();
        Some(Self { monitor, fx, fy })
    }
}

/// The size multiplier to draw with: `chosen`, or less if the shape would not
/// fit. `content` is its size in pixels at multiplier 1 and 96 dpi, `dpi` the
/// monitor's scale.
pub fn fit_scale(chosen: f32, content: (f32, f32), work: [i32; 4], dpi: f64) -> f32 {
    let room = |span: i32, len: f32| {
        let free = (f64::from(span) - 2.0 * EDGE * dpi).max(1.0);
        if len > 0.0 { (free / (f64::from(len) * dpi)) as f32 } else { f32::INFINITY }
    };
    chosen.min(room(work[2] - work[0], content.0)).min(room(work[3] - work[1], content.1))
}

/// Where the cursor took hold of the window, as a fraction of its size, so that
/// it holds when the size changes with the monitor's scale.
#[derive(Clone, Copy, Debug)]
pub struct Grab(f64, f64);

impl Grab {
    pub fn new(cursor: (i32, i32), window: [i32; 4]) -> Self {
        let part = |c: i32, from: i32, to: i32| {
            (f64::from(c - from) / f64::from((to - from).max(1))).clamp(0.0, 1.0)
        };
        Self(part(cursor.0, window[0], window[2]), part(cursor.1, window[1], window[3]))
    }

    /// The window rectangle for a drag now at `cursor`. It follows the cursor
    /// and not the last clamped place, so an edge or a gap cannot hold it.
    /// `inset` is the see-through margin that may leave the screen.
    pub fn drag(
        self,
        cursor: (i32, i32),
        size: (i32, i32),
        inset: i32,
        monitors: &[Monitor],
    ) -> [i32; 4] {
        let l = cursor.0 - (self.0 * f64::from(size.0)).round() as i32;
        let t = cursor.1 - (self.1 * f64::from(size.1)).round() as i32;
        let shown = [l + inset, t + inset, l + size.0 - inset, t + size.1 - inset];
        let (x, y) = clamp(shown, monitors);
        let (x, y) = (x - inset, y - inset);
        [x, y, x + size.0, y + size.1]
    }
}

/// What [`subclass`] reports. They run inside the window procedure: set a flag
/// or post a message, and do not destroy the window from them.
pub struct Hooks {
    /// The window's see-through margin in pixels.
    pub inset: Box<dyn Fn() -> i32>,
    /// Screens, resolution or work area changed.
    pub display_changed: Box<dyn Fn()>,
    /// The user finished a move; the window rectangle is final.
    pub move_ended: Box<dyn Fn()>,
}

struct Hooked {
    hooks: Hooks,
    grab: std::cell::Cell<Option<Grab>>,
    /// The screens, read once when a move starts rather than at every step.
    screens: std::cell::RefCell<Vec<Monitor>>,
}

/// The whole rectangle (`x, y, w, h`) of the screen that holds most of `window`.
pub fn screen_of(window: [i32; 4]) -> Option<[i32; 4]> {
    let r = RECT { left: window[0], top: window[1], right: window[2], bottom: window[3] };
    let m = unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !unsafe { GetMonitorInfoW(m, &mut info) }.as_bool() {
        return None;
    }
    let s = info.rcMonitor;
    Some([s.left, s.top, s.right - s.left, s.bottom - s.top])
}

/// Whether the pointer went far enough from where it was pressed to start a drag.
pub fn beyond(threshold: (i32, i32), from: (i32, i32), to: (i32, i32)) -> bool {
    (to.0 - from.0).abs() > threshold.0 || (to.1 - from.1).abs() > threshold.1
}

const SUBCLASS: usize = 0x5753;

/// Holds drags of `hwnd` to the screens and reports changes. Call once, on the
/// window's thread; it is undone when the window is destroyed.
pub fn subclass(hwnd: HWND, hooks: Hooks) -> bool {
    let data = Box::into_raw(Box::new(Hooked { hooks, grab: Default::default(), screens: Default::default() }));
    let set = unsafe { SetWindowSubclass(hwnd, Some(procedure), SUBCLASS, data as usize) };
    if !set.as_bool() {
        drop(unsafe { Box::from_raw(data) });
    }
    set.as_bool()
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    unsafe {
        let hooked = &*(data as *const Hooked);
        let cursor = || {
            let mut p = POINT::default();
            GetCursorPos(&mut p).ok().map(|()| (p.x, p.y))
        };
        match msg {
            WM_ENTERSIZEMOVE => {
                let mut r = RECT::default();
                if let Some(c) = cursor()
                    && GetWindowRect(hwnd, &mut r).is_ok()
                {
                    hooked.grab.set(Some(Grab::new(c, [r.left, r.top, r.right, r.bottom])));
                    *hooked.screens.borrow_mut() = monitors();
                }
            }
            WM_MOVING => {
                if let Some(grab) = hooked.grab.get()
                    && let Some(c) = cursor()
                {
                    let r = &mut *(lp.0 as *mut RECT);
                    let size = (r.right - r.left, r.bottom - r.top);
                    let [left, top, right, bottom] =
                        grab.drag(c, size, (hooked.hooks.inset)(), &hooked.screens.borrow());
                    *r = RECT { left, top, right, bottom };
                    DefSubclassProc(hwnd, msg, wp, lp);
                    return LRESULT(1);
                }
            }
            WM_EXITSIZEMOVE => {
                if hooked.grab.take().is_some() {
                    (hooked.hooks.move_ended)();
                }
            }
            WM_DISPLAYCHANGE => (hooked.hooks.display_changed)(),
            // the taskbar moved or changed size
            WM_SETTINGCHANGE if wp.0 == SPI_SETWORKAREA.0 as usize => {
                (hooked.hooks.display_changed)();
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(hwnd, Some(procedure), SUBCLASS);
                drop(Box::from_raw(data as *mut Hooked));
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(name: &str, work: [i32; 4], primary: bool) -> Monitor {
        Monitor { name: name.into(), work, scale: 1.0, primary }
    }

    /// A primary, and a second screen past a gap and lower down.
    fn two() -> Vec<Monitor> {
        vec![screen("a", [0, 0, 1920, 1040], true), screen("b", [2100, 200, 3380, 920], false)]
    }

    #[test]
    fn clamping_keeps_the_window_inside_one_work_area() {
        let m = two();
        assert_eq!(clamp([-50, -9, 150, 31], &m), (0, 0));
        assert_eq!(clamp([1800, 1030, 2000, 1070], &m), (1720, 1000));
        // mostly on the second
        assert_eq!(clamp([2050, 100, 2350, 140], &m), (2100, 200));
        // in the gap: the nearer side
        assert_eq!(clamp([1930, 500, 1950, 540], &m), (1900, 500));
        assert_eq!(clamp([2070, 500, 2090, 540], &m), (2100, 500));
        // too big: the top left stays reachable
        assert_eq!(clamp([10, 10, 3000, 2000], &m), (0, 0));
        assert_eq!(clamp([5, 6, 7, 8], &[]), (5, 6));
        let left = [screen("l", [-1280, 0, 0, 720], false)];
        assert_eq!(clamp([-2000, 700, -1900, 740], &left), (-1280, 680));
    }

    #[test]
    fn a_drag_crosses_a_gap_and_never_leaves_the_screens() {
        let m = two();
        let grab = Grab::new((110, 510), [100, 500, 500, 540]);
        let mut seen = [false; 2];
        for x in (0..3400).step_by(7).chain((0..3400).rev().step_by(7)) {
            let r = grab.drag((x, 510), (400, 40), 0, &m);
            let on = m.iter().position(|m| overlap(r, m.work) == 400 * 40);
            seen[on.expect("wholly on one screen")] = true;
            if x == 3395 {
                assert_eq!(on, Some(1));
            }
            if x < 100 {
                assert_eq!(on, Some(0));
            }
        }
        assert_eq!(seen, [true; 2]);
        // the see-through margin may hang over the edge, and only that
        let r = Grab::new((0, 0), [0, 0, 100, 40]).drag((-500, -500), (100, 40), 6, &m);
        assert_eq!(r, [-6, -6, 94, 34]);
    }

    #[test]
    fn a_saved_position_follows_resolution_and_comes_back() {
        let m = two();
        let saved = Saved::capture([3080, 560, 3380, 600], &m).unwrap();
        assert_eq!((saved.monitor.as_str(), saved.fx, saved.fy), ("b", 1.0, 0.5294117647058824));
        assert_eq!(saved.resolve(&m, (300, 40)), Some((3080, 560)));
        let larger = [m[0].clone(), screen("b", [1920, 0, 4480, 1400], false)];
        assert_eq!(saved.resolve(&larger, (600, 80)), Some((3880, 699)));
        // unplugged: the primary, at the same fraction
        let before = saved.clone();
        assert_eq!(saved.resolve(&m[..1], (300, 40)), Some((1620, 529)));
        assert_eq!(saved, before);
        assert_eq!(saved.resolve(&m, (300, 40)), Some((3080, 560)));
        assert_eq!(saved.resolve(&[], (300, 40)), None);
        assert_eq!(saved.resolve(&m, (5000, 5000)), Some((2100, 200)));
    }

    #[test]
    fn the_saved_text_reads_back() {
        let saved = Saved {
            monitor: r"\\?\DISPLAY#BOE0A1C#4&1,2=3#{e6f07b5f}".into(),
            fx: 0.25,
            fy: 1.0,
        };
        assert_eq!(Saved::parse(&saved.write()), Some(saved));
        for bad in ["", "0.5,0.5", "0.5,0.5,", "x,0.5,a", "NaN,0,a"] {
            assert_eq!(Saved::parse(bad), None, "{bad}");
        }
        assert_eq!(Saved::parse("-1,7,a").map(|s| (s.fx, s.fy)), Some((0.0, 1.0)));
    }

    #[test]
    fn a_shape_is_shrunk_only_to_fit() {
        let work = [0, 0, 1920, 1040];
        assert_eq!(fit_scale(2.0, (400.0, 100.0), work, 1.5), 2.0);
        // height binds: (1040 - 24) / (600 * 1.5)
        let s = fit_scale(3.0, (200.0, 600.0), work, 1.5);
        assert!((s - 1016.0 / 900.0).abs() < 1e-6);
        // width binds, below the chosen size
        let s = fit_scale(1.0, (3808.0, 10.0), work, 1.0);
        assert!((s - 0.5).abs() < 1e-6);
    }

    #[test]
    fn a_drag_starts_only_past_the_threshold() {
        assert!(!beyond((4, 4), (100, 100), (100, 100)));
        assert!(!beyond((4, 4), (100, 100), (104, 96)));
        assert!(beyond((4, 4), (100, 100), (105, 100)));
        assert!(beyond((4, 4), (100, 100), (100, 95)));
    }

    #[test]
    fn the_real_screens_are_listed() {
        let m = monitors();
        // a machine with no desktop has none
        if !m.is_empty() {
            assert_eq!(m.iter().filter(|m| m.primary).count(), 1);
            assert!(m.iter().all(|m| !m.name.is_empty() && m.scale >= 1.0));
        }
    }
}

