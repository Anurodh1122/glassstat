//! A small always-on-top stat strip for this laptop.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod cputemp;
mod extra;
mod fps;
mod graphics;
mod icon;
mod install;
mod log;
mod glass;
mod menu;
mod pane;
mod placement;
mod plain;
mod reopen;
mod sensors;
mod strip;
mod tray;

use std::path::PathBuf;

use sensors::Sampler;
use strip::Settings;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, SetEvent, WaitForSingleObject,
};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, w};

pub fn settings_path() -> PathBuf {
    test_path("GLASSSTAT_SETTINGS").unwrap_or_else(install::settings_path)
}

/// A file the tests redirect by a variable. The elevated installed copy does
/// not: any program of the user could set it and have that file written.
pub fn test_path(name: &str) -> Option<PathBuf> {
    let value = std::env::var_os(name)?;
    trusted(value, elevated() && install::installed())
}

fn trusted(value: std::ffi::OsString, protected: bool) -> Option<PathBuf> {
    (!protected).then(|| PathBuf::from(value))
}

pub fn load() -> Settings {
    Settings::parse(&std::fs::read_to_string(settings_path()).unwrap_or_default())
}

/// A copy with redirected settings (a test) is its own single instance.
fn object_name(base: &str) -> HSTRING {
    let test = test_path("GLASSSTAT_SETTINGS").is_some();
    HSTRING::from(if test { format!("{base}-test") } else { base.to_string() })
}

/// Signalled by a second launch, which also turns click-through off.
fn unlock_event() -> Option<HANDLE> {
    unsafe { CreateEventW(None, false, false, &object_name("glassstat-unlock")) }.ok()
}

/// Whether a second launch asked for the strip to take clicks again.
pub fn unlock_asked(event: Option<HANDLE>) -> bool {
    event.is_some_and(|e| unsafe { WaitForSingleObject(e, 0) } == WAIT_OBJECT_0)
}

/// The extended style the glass window needs, whatever winit last wrote:
/// never activated, out of Alt+Tab, and click-through when asked.
fn strip_style(current: u32, click_through: bool) -> u32 {
    let pass = (WS_EX_TRANSPARENT | WS_EX_LAYERED).0;
    let style = (current & !(pass | WS_EX_APPWINDOW.0)) | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW).0;
    if click_through { style | pass } else { style }
}

pub fn set_strip_style(hwnd: HWND, click_through: bool) {
    unsafe {
        let now = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, strip_style(now, click_through) as isize);
        // a layered window has to be told how opaque it is
        if click_through {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        }
    }
}

pub fn elevated() -> bool {
    unsafe { IsUserAnAdmin() }.as_bool()
}

/// Starts a copy that takes over, with the same rights. It tries the glass
/// again, also after a fall back to the plain strip.
pub fn restart() -> bool {
    let _ = std::fs::remove_file(pane::marker());
    replacement().is_ok_and(|mut c| c.env_remove("GLASSSTAT_PLAIN").spawn().is_ok())
}

/// How long `--replace` waits for the old copy to leave: if it gives up first,
/// no strip is left.
const REPLACE_WAIT_MS: u64 = 15_000;

/// The single-instance mutex of this copy.
static SINGLE: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Lets another copy start although this process may not end.
pub fn release_single() {
    let mutex = SINGLE.swap(0, std::sync::atomic::Ordering::SeqCst);
    if mutex != 0 {
        let _ = unsafe { CloseHandle(HANDLE(mutex as *mut _)) };
    }
}

/// `restart`, with a variable set for the new copy.
pub fn restart_with(name: &str, value: &str) -> bool {
    replacement().is_ok_and(|mut c| c.env(name, value).spawn().is_ok())
}

fn replacement() -> std::io::Result<std::process::Command> {
    let mut command = std::process::Command::new(std::env::current_exe()?);
    command.arg("--replace");
    Ok(command)
}

/// Starts an elevated copy that takes over; false if the prompt was refused.
pub fn restart_as_admin() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let started = unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            &HSTRING::from(exe.as_os_str()),
            w!("--replace"),
            None,
            SW_SHOWNOACTIVATE,
        )
    };
    started.0 as usize > 32
}

/// The part of `hwnd`'s screen not covered by taskbars, and its scale.
pub fn work_area(hwnd: HWND) -> Option<[i32; 4]> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let found = unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool();
    let r = info.rcWork;
    found.then_some([r.left, r.top, r.right, r.bottom])
}

/// `--report <file>`: a few samples as text, with no window.
fn report(path: &str) {
    let Some(mut sampler) = Sampler::new(load().acpi_temp) else { return };
    let mut out = format!("GlassStat {}\n", env!("CARGO_PKG_VERSION"));
    for _ in 0..3 {
        std::thread::sleep(std::time::Duration::from_secs(1));
        out += &format!("{:?}\n", sampler.sample());
    }
    let _ = std::fs::write(path, out);
    if elevated() {
        fps::stop();
    }
}

fn main() {
    // the release build aborts on a panic: leave the reason in the log first
    std::panic::set_hook(Box::new(|info| log::write(&format!("panic: {info}"))));
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "--version") {
        println!("GlassStat {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if let [_, flag, path] = &args[..]
        && flag == "--report"
    {
        return report(path);
    }
    match args.get(1).map(String::as_str) {
        Some("--setup-done") => {
            let upgrade = args.get(3).is_some_and(|a| a == "--upgrade");
            std::process::exit(i32::from(!install::setup_done(args.get(2).map(String::as_str), upgrade)))
        }
        Some("--setup-remove") => return install::setup_remove(),
        None if install::hand_over_to_task() => return,
        _ => {}
    }
    let shot = match &args[..] {
        [_, flag, file] if flag == "--shot" => Some(PathBuf::from(file)),
        _ => None,
    };
    unsafe {
        let event = unlock_event();
        let replace = args.get(1).is_some_and(|a| a == "--replace");
        let mut mutex = CreateMutexW(None, true, &object_name("glassstat-single"));
        // the copy being replaced needs a moment to leave
        for _ in 0..REPLACE_WAIT_MS / 100 {
            if !replace || GetLastError() != ERROR_ALREADY_EXISTS {
                break;
            }
            if let Ok(m) = mutex {
                let _ = CloseHandle(m);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            mutex = CreateMutexW(None, true, &object_name("glassstat-single"));
        }
        // an elevated copy's mutex cannot be opened: that is one running too
        if mutex.is_err() || GetLastError() == ERROR_ALREADY_EXISTS {
            if let Some(e) = event {
                let _ = SetEvent(e);
            }
            return;
        }
        if let Ok(m) = mutex {
            SINGLE.store(m.0 as isize, std::sync::atomic::Ordering::SeqCst);
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        log::watch();
        menu::dark_menus();
        let (settings, path) = (load(), settings_path());
        // Only the drawing GPU's Vulkan driver is loaded, and no add-on layers.
        // Set before any thread exists.
        let (sx, sy) = graphics::spot(settings.x, settings.y, settings.saved.as_ref(), &placement::monitors());
        // asks every graphics driver: a stuck one must not stop the start here
        let choice = settings.graphics;
        let driver = sensors::bounded(std::time::Duration::from_secs(5), move || graphics::driver_at(choice, sx, sy)).flatten();
        match driver {
            Some(only) => std::env::set_var("VK_LOADER_DRIVERS_SELECT", only),
            None => std::env::remove_var("VK_LOADER_DRIVERS_SELECT"),
        }
        std::env::set_var("VK_LOADER_LAYERS_DISABLE", "~implicit~");
        log::write(&format!(
            "start {} driver={:?} glass={} graphics={} at {},{}",
            env!("CARGO_PKG_VERSION"),
            driver,
            settings.glass,
            settings.graphics,
            settings.x,
            settings.y
        ));
        // set after the graphics device kept getting lost (see `pane`)
        let glass = settings.glass && std::env::var_os("GLASSSTAT_PLAIN").is_none();
        if !(glass && pane::run(settings.clone(), path.clone(), shot, event)) {
            let _ = plain::run(settings, path, event);
        }
        tray::remove();
        if elevated() {
            fps::stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_elevated_installed_copy_ignores_redirected_files() {
        assert_eq!(trusted(r"C:\x.ini".into(), true), None);
        assert_eq!(trusted(r"C:\x.ini".into(), false), Some(PathBuf::from(r"C:\x.ini")));
    }
    /// An unquoted YAML value ending in ':' makes GitHub reject the whole file.
    #[test]
    fn the_release_workflow_has_no_unquoted_trailing_colon() {
        for line in include_str!("../.github/workflows/release.yml").lines() {
            let line = line.trim();
            if let Some(command) = line.strip_prefix("- run: ") {
                assert!(command.starts_with(['"', '|']) || !command.ends_with(':'), "{line}");
            }
        }
    }


    #[test]
    fn a_replacing_copy_waits_for_a_slow_old_one() {
        assert!(REPLACE_WAIT_MS >= 15_000);
    }

    #[test]
    fn a_stuck_copy_gives_up_its_name() {
        let name = HSTRING::from(format!("glassstat-test-{}", std::process::id()));
        let taken = || unsafe {
            let m = CreateMutexW(None, true, &name).unwrap();
            (m, GetLastError() == ERROR_ALREADY_EXISTS)
        };
        let (first, _) = taken();
        SINGLE.store(first.0 as isize, std::sync::atomic::Ordering::SeqCst);
        release_single();
        let (second, exists) = taken();
        assert!(!exists);
        let _ = unsafe { CloseHandle(second) };
    }

    #[test]
    fn the_glass_window_keeps_its_styles() {
        // what winit leaves behind after changing the window level
        let winit = (WS_EX_APPWINDOW | WS_EX_TOPMOST).0;
        let keep = (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST).0;
        let pass = (WS_EX_TRANSPARENT | WS_EX_LAYERED).0;
        assert_eq!(strip_style(winit, false), keep);
        assert_eq!(strip_style(winit, true), keep | pass);
        assert_eq!(strip_style(keep | pass, false), keep);
    }
}
