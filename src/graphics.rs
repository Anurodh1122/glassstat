//! Which GPU draws the glass, and whether something full screen is in front.
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect, WS_CAPTION,
};

pub const NVIDIA: u32 = 0x10DE;
pub const AMD: u32 = 0x1002;

/// (name in the settings file, menu label)
pub const CHOICES: [(&str, &str); 3] = [("auto", "Auto"), ("amd", "AMD"), ("nvidia", "NVIDIA")];
pub const AUTO: usize = 0;

/// The Vulkan driver to load: the chosen GPU if this machine has it, else the
/// one that drives the screen, so no frame is copied between two. None (any
/// driver) for other makes, such as Intel.
pub fn driver(choice: usize, screen: Option<u32>, present: &[u32]) -> Option<&'static str> {
    let forced = [None, Some(AMD), Some(NVIDIA)][choice].filter(|v| present.contains(v));
    match forced.or(screen) {
        Some(AMD) => Some("*amd*"),
        Some(NVIDIA) => Some("*nv*"),
        _ => None,
    }
}

/// PCI vendors of the adapters here, and of the one driving this monitor.
fn vendors(monitor: HMONITOR) -> (Option<u32>, Vec<u32>) {
    let (mut screen, mut present) = (None, Vec::new());
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return (screen, present);
        };
        for adapter in (0..).map_while(|a| factory.EnumAdapters1(a).ok()) {
            let Ok(vendor) = adapter.GetDesc1().map(|d| d.VendorId) else { continue };
            present.push(vendor);
            let drives = (0..)
                .map_while(|o| adapter.EnumOutputs(o).ok())
                .any(|o| o.GetDesc().is_ok_and(|d| d.Monitor == monitor));
            if drives {
                screen = Some(vendor);
            }
        }
    }
    (screen, present)
}

/// PCI vendors of the graphics adapters here.
pub fn present() -> Vec<u32> {
    vendors(HMONITOR::default()).1
}

/// The driver for the screen holding this point.
pub fn driver_at(choice: usize, x: i32, y: i32) -> Option<&'static str> {
    let monitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTOPRIMARY) };
    let (screen, present) = vendors(monitor);
    driver(choice, screen, &present)
}

/// The point whose screen picks the GPU. The saved screen's middle when there
/// is one: the stored corner is the window's outer corner, which lies in the
/// see-through margin and may be off every screen or on the neighbouring one.
pub fn spot(x: i32, y: i32, saved: Option<&crate::placement::Saved>, screens: &[crate::placement::Monitor]) -> (i32, i32) {
    saved.and_then(|s| s.target(screens)).map_or((x, y), |m| {
        let [l, t, r, b] = m.work;
        ((l + r) / 2, (t + b) / 2)
    })
}

/// Whether a running copy with `loaded` (its driver filter) must hand over to
/// one with `wanted`. An unknown screen (None, as during a display change)
/// never asks for a restart: any loaded driver still draws.
pub fn needs_restart(wanted: Option<&str>, loaded: &str) -> bool {
    wanted.is_some_and(|w| w != loaded)
}

/// Waits for the next refresh of the screen the window is on, for at most
/// `VBLANK_LIMIT`. `WaitForVBlank` can block for good (display asleep, remote
/// session, a driver without vblank), so it runs on a helper thread; after one
/// miss it is not used again.
pub fn wait_vblank(window: HWND) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{Sender, SyncSender, channel, sync_channel};
    use std::sync::{Mutex, OnceLock};
    static BROKEN: AtomicBool = AtomicBool::new(false);
    static HELPER: OnceLock<Mutex<(Sender<isize>, std::sync::mpsc::Receiver<()>)>> = OnceLock::new();
    if BROKEN.load(Ordering::Relaxed) {
        return;
    }
    let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) }.0 as isize;
    let helper = HELPER.get_or_init(|| {
        let (ask, asked) = channel::<isize>();
        let (answer, answered): (SyncSender<()>, _) = sync_channel(1);
        std::thread::spawn(move || {
            let mut kept: Option<(isize, windows::Win32::Graphics::Dxgi::IDXGIOutput)> = None;
            while let Ok(m) = asked.recv() {
                if kept.as_ref().is_none_or(|k| k.0 != m) {
                    kept = unsafe { output_of(HMONITOR(m as *mut _)) }.map(|o| (m, o));
                }
                if let Some((_, output)) = &kept {
                    let _ = unsafe { output.WaitForVBlank() };
                }
                if answer.send(()).is_err() {
                    break;
                }
            }
        });
        Mutex::new((ask, answered))
    });
    let Ok(h) = helper.lock() else { return };
    if h.0.send(monitor).is_err() || h.1.recv_timeout(VBLANK_LIMIT).is_err() {
        BROKEN.store(true, Ordering::Relaxed);
        crate::log::write("vblank wait did not return: not waiting for it any more");
    }
}

const VBLANK_LIMIT: std::time::Duration = std::time::Duration::from_millis(250);

unsafe fn output_of(monitor: HMONITOR) -> Option<windows::Win32::Graphics::Dxgi::IDXGIOutput> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    (0..)
        .map_while(|a| unsafe { factory.EnumAdapters1(a) }.ok())
        .find_map(|adapter| {
            (0..)
                .map_while(|o| unsafe { adapter.EnumOutputs(o) }.ok())
                .find(|o| unsafe { o.GetDesc() }.is_ok_and(|d| d.Monitor == monitor))
        })
}

/// Whether a window of this rectangle, style and class fills its screen the way
/// a game or a full-screen video does.
fn full_screen(window: [i32; 4], screen: [i32; 4], captioned: bool, class: &str) -> bool {
    let shell = ["Progman", "WorkerW", "Shell_TrayWnd", "XamlExplorerHostIslandWindow"];
    !captioned
        && !shell.contains(&class)
        && window[0] <= screen[0]
        && window[1] <= screen[1]
        && window[2] >= screen[2]
        && window[3] >= screen[3]
}

/// Something full screen is in front on the strip's own screen.
pub fn full_screen_on(strip: HWND) -> bool {
    unsafe {
        let front = GetForegroundWindow();
        if front.is_invalid() || front == strip {
            return false;
        }
        let monitor = MonitorFromWindow(strip, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut r = RECT::default();
        if !GetMonitorInfoW(monitor, &mut info).as_bool() || GetWindowRect(front, &mut r).is_err() {
            return false;
        }
        let mut class = [0u16; 64];
        let len = GetClassNameW(front, &mut class).max(0) as usize;
        let captioned = GetWindowLongW(front, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0;
        let s = info.rcMonitor;
        full_screen(
            [r.left, r.top, r.right, r.bottom],
            [s.left, s.top, s.right, s.bottom],
            captioned,
            &String::from_utf16_lossy(&class[..len]),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_draws_on_the_gpu_that_drives_the_screen() {
        let both = [AMD, NVIDIA];
        assert_eq!(driver(AUTO, Some(AMD), &both), Some("*amd*"));
        assert_eq!(driver(AUTO, Some(NVIDIA), &both), Some("*nv*"));
        assert_eq!(driver(1, Some(NVIDIA), &both), Some("*amd*"));
        assert_eq!(driver(2, Some(AMD), &both), Some("*nv*"));
    }

    #[test]
    fn other_makes_load_any_driver() {
        const INTEL: u32 = 0x8086;
        assert_eq!(driver(AUTO, Some(INTEL), &[INTEL]), None);
        // a choice this machine cannot honour follows the screen
        assert_eq!(driver(2, Some(INTEL), &[INTEL]), None);
        assert_eq!(driver(AUTO, None, &[]), None);
    }

    #[test]
    fn the_gpu_follows_the_saved_screen_not_the_outer_corner() {
        use crate::placement::{Monitor, Saved};
        let screens = [
            Monitor { name: "laptop".into(), work: [0, 0, 1920, 1040], scale: 1.0, primary: true },
            Monitor { name: "ext".into(), work: [1920, 0, 6016, 2120], scale: 3.0, primary: false },
        ];
        let saved = Saved { monitor: "ext".into(), fx: 0.0, fy: 0.0 };
        // snapped to the external's left edge: the outer corner is on the laptop
        let (x, y) = spot(1902, 10, Some(&saved), &screens);
        assert!((1920..6016).contains(&x) && (0..2120).contains(&y));
        assert_eq!(spot(5, 6, None, &screens), (5, 6));
    }

    #[test]
    fn an_unknown_screen_does_not_restart() {
        assert!(!needs_restart(None, "*nv*"));
        assert!(!needs_restart(Some("*nv*"), "*nv*"));
        assert!(needs_restart(Some("*amd*"), "*nv*"));
        assert!(needs_restart(Some("*amd*"), ""));
    }

    #[test]
    fn games_are_full_screen_but_the_desktop_and_maximised_windows_are_not() {
        let screen = [0, 0, 1920, 1080];
        assert!(full_screen(screen, screen, false, "UnrealWindow"));
        assert!(!full_screen(screen, screen, false, "Progman"));
        assert!(!full_screen([-8, -8, 1928, 1088], screen, true, "Notepad"));
        assert!(!full_screen([0, 0, 1920, 1040], screen, false, "Chrome_WidgetWin_1"));
    }
}
