//! Lets the strip appear in screenshots, after the dock app `snip.rs`, and stops
//! Windows painting a title bar over it (the dock app `live::no_title_bar`).
//! Live glass is hidden from screen capture (or it would bend its own image),
//! so it shows itself while a snip is taken; the backdrop holds still meanwhile.
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, KEYEVENTF_KEYUP, keybd_event,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PWSTR, w};

const VK_SNAPSHOT: u32 = 0x2C;

static STRIP: AtomicIsize = AtomicIsize::new(0);
static SNIP: Mutex<Snip> = Mutex::new(Snip::None);
static JOBS: OnceLock<Sender<Job>> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq)]
enum Snip {
    None,
    /// The strip shows itself to captures since then.
    Shown(Instant),
    /// It is hidden again since then, but the newest picture of the screen may
    /// be from before.
    Hidden(Instant),
}

/// The overlay takes a moment to appear.
const START: Duration = Duration::from_secs(2);
/// The snipping tool's own window may stay in front long after the snip (its
/// overlay froze the screen at the start, so nothing is lost by ending).
const LONGEST: Duration = Duration::from_secs(15);
/// Until the screen has been composed without the strip (12 to 32 ms measured).
const SETTLE: Duration = Duration::from_millis(150);

/// The state that follows; `front`: the snipping tool is in front.
fn next(now: Instant, state: Snip, front: impl FnOnce() -> bool) -> Snip {
    match state {
        Snip::Shown(t) if now - t < START || (now - t < LONGEST && front()) => state,
        Snip::Shown(_) => Snip::Hidden(now),
        Snip::Hidden(t) if now - t < SETTLE => state,
        _ => Snip::None,
    }
}

fn state() -> std::sync::MutexGuard<'static, Snip> {
    SNIP.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    /// Not ours.
    Pass,
    /// Windows does its own thing; the strip shows itself in case that is in time.
    ShowAndPass,
    /// The key is kept and the snip started once the strip is on the screen.
    Take,
}

/// What to do with a key going down. `snips`: plain PrtScn opens snipping;
/// `shown`: the strip is switched on.
fn decide(
    key: u32,
    shift: bool,
    win: bool,
    alt: bool,
    snips: impl FnOnce() -> bool,
    shown: bool,
) -> Action {
    let print = key == VK_SNAPSHOT;
    if !shown || !(print || (key == u32::from(b'S') && shift && win)) {
        Action::Pass
    } else if print && (alt || win || !snips()) {
        // copy the window, save a file, copy the screen
        Action::ShowAndPass
    } else {
        Action::Take
    }
}

/// The setting "Use the Print screen key to open screen capture". With no
/// value it is on from Windows 11 22H2 (build 22621), off before.
fn setting_on(value: Option<u32>, build: u32) -> bool {
    value.map_or(build >= 22621, |v| v != 0)
}

fn windows_build() -> u32 {
    let mut text = [0u16; 16];
    let mut size = size_of_val(&text) as u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&raw mut size),
        )
    };
    let digits = String::from_utf16_lossy(&text);
    read.is_ok().then(|| digits.trim_end_matches('\0').parse().ok()).flatten().unwrap_or(0)
}

fn print_screen_snips() -> bool {
    let mut value = 0u32;
    let mut size = 4u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\Keyboard"),
            w!("PrintScreenKeyForSnippingEnabled"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&raw mut size),
        )
    };
    setting_on(read.is_ok().then_some(value), windows_build())
}

fn down(key: i32) -> bool {
    unsafe { GetAsyncKeyState(key) < 0 }
}

/// Work the hook hands over, so that it can return at once.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Job {
    Show,
    Launch,
}

/// A thread doing the jobs in the order they are sent; sending never waits.
fn worker(mut run: impl FnMut(Job) + Send + 'static) -> Sender<Job> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for job in rx {
            run(job);
        }
    });
    tx
}

/// The hook's part: post the work, ask the other hooks, and say what to answer.
fn handle(action: Action, post: impl Fn(Job), next: impl FnOnce() -> LRESULT) -> LRESULT {
    if action == Action::Pass {
        return next();
    }
    post(Job::Show);
    // another hook (a dock app) may take the key and start the snip
    let taken = next();
    if action == Action::ShowAndPass || taken.0 != 0 {
        return taken;
    }
    post(Job::Launch);
    LRESULT(1)
}

fn show() {
    let strip = HWND(STRIP.load(Ordering::SeqCst) as *mut _);
    let already = {
        let mut s = state();
        let already = matches!(*s, Snip::Shown(_));
        *s = Snip::Shown(Instant::now());
        let _ = unsafe { SetWindowDisplayAffinity(strip, WDA_NONE) };
        already
    };
    // a held key repeats: the strip is there already
    if already {
        return;
    }
    unsafe {
        // Windows freezes the screen as soon as the snip starts: the change
        // must have reached the screen by then, and one frame is not enough
        for _ in 0..3 {
            let _ = DwmFlush();
        }
        std::thread::sleep(Duration::from_millis(60));
    }
}

/// A held key or a second press just after must not start a second snip.
fn repeat(last: Option<Instant>, now: Instant) -> bool {
    last.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(600))
}

fn start_worker() -> Sender<Job> {
    let mut last = None;
    worker(move |job| match job {
        Job::Show => show(),
        Job::Launch => {
            let now = Instant::now();
            if !repeat(last.replace(now), now) {
                // Windows would freeze the screen before the strip is on it,
                // so the snip is started a moment later
                std::thread::sleep(Duration::from_millis(150));
                let _ = std::process::Command::new("explorer.exe").arg("ms-screenclip:").spawn();
            }
        }
    })
}

unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let next = || unsafe { CallNextHookEx(None, code, wparam, lparam) };
    if code < 0 || !matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
        return next();
    }
    let key = unsafe { (*(lparam.0 as *const KBDLLHOOKSTRUCT)).vkCode };
    let action = decide(
        key,
        down(0x10),
        down(0x5B) || down(0x5C),
        down(0x12),
        print_screen_snips,
        crate::tray::shown(),
    );
    let post = |job| {
        if let Some(jobs) = JOBS.get() {
            let _ = jobs.send(job);
        }
    };
    let answer = handle(action, post, next);
    if action == Action::Take && answer.0 == 1 {
        // another key in between, or letting go of Win opens Start
        unsafe { keybd_event(0xFF, 0, KEYEVENTF_KEYUP, 0) };
    }
    answer
}

/// Watch for the snip keys on this strip's behalf. The hook has a thread of its
/// own: Windows silently drops a hook that is slow to answer.
pub fn install(strip: HWND) {
    STRIP.store(strip.0 as isize, Ordering::SeqCst);
    JOBS.get_or_init(|| {
        let jobs = start_worker();
        std::thread::spawn(|| unsafe {
            if SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), None, 0).is_ok() {
                let mut message = MSG::default();
                while GetMessageW(&mut message, None, 0, 0).as_bool() {}
            }
        });
        jobs
    });
}

pub(crate) fn snipping_in_front() -> bool {
    let mut name = [0u16; 520];
    let mut len = name.len() as u32;
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let name = PWSTR(name.as_mut_ptr());
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, name, &mut len).is_ok();
        let _ = CloseHandle(process);
        if !ok {
            return false;
        }
    }
    let name = String::from_utf16_lossy(&name[..len as usize]).to_ascii_lowercase();
    name.ends_with("snippingtool.exe") || name.ends_with("screenclippinghost.exe")
}

/// True while a snip is being taken and until the screen can be read without
/// the strip on it. Hides the strip from capture again after a snip.
pub fn active() -> bool {
    let mut s = state();
    let before = *s;
    *s = next(Instant::now(), before, snipping_in_front);
    match (before, *s) {
        (Snip::Shown(_), Snip::Hidden(_)) => {
            let strip = HWND(STRIP.load(Ordering::SeqCst) as *mut _);
            let _ = unsafe { SetWindowDisplayAffinity(strip, WDA_EXCLUDEFROMCAPTURE) };
        }
        // Windows does not always report the strip's going as a change
        (Snip::Hidden(_), Snip::None) => super::live::start_afresh(),
        _ => {}
    }
    *s != Snip::None
}

/// Stop Windows painting its own title bar over the frameless window, which it
/// does for a moment on clicks and focus changes.
pub fn no_title_bar(hwnd: HWND) {
    unsafe extern "system" fn proc(
        h: HWND,
        msg: u32,
        w: WPARAM,
        l: LPARAM,
        _: usize,
        _: usize,
    ) -> LRESULT {
        // two undocumented messages that also draw the caption
        const DRAW_CAPTION: u32 = 0x00AE;
        const DRAW_FRAME: u32 = 0x00AF;
        match msg {
            WM_NCPAINT | DRAW_CAPTION | DRAW_FRAME => LRESULT(0),
            // lParam -1: change the active state without repainting
            WM_NCACTIVATE => unsafe { DefSubclassProc(h, msg, w, LPARAM(-1)) },
            _ => unsafe { DefSubclassProc(h, msg, w, l) },
        }
    }
    let _ = unsafe { SetWindowSubclass(hwnd, Some(proc), 1, 0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn after_a_snip_the_screen_is_read_only_once_the_strip_is_off_it() {
        let t = Instant::now();
        let shown = Snip::Shown(t);
        assert_eq!(next(t + START / 2, shown, || false), shown);
        assert_eq!(next(t + START * 2, shown, || true), shown);
        let end = t + START;
        assert_eq!(next(end, shown, || false), Snip::Hidden(end));
        assert_eq!(next(end + SETTLE / 2, Snip::Hidden(end), || true), Snip::Hidden(end));
        assert_eq!(next(end + SETTLE, Snip::Hidden(end), || true), Snip::None);
        // the tool's editor left in front does not freeze the glass for good
        assert!(matches!(next(t + LONGEST, shown, || true), Snip::Hidden(_)));
    }

    #[test]
    fn only_keys_that_mean_snipping_are_taken() {
        use Action::*;
        let prt = VK_SNAPSHOT;
        let s = u32::from(b'S');
        // key, shift, win, alt, snips, shown
        for (case, want) in [
            ((prt, false, false, false, true, true), Take),
            ((prt, false, false, false, false, true), ShowAndPass),
            ((prt, false, false, true, true, true), ShowAndPass),
            ((prt, false, true, false, true, true), ShowAndPass),
            ((prt, false, false, false, true, false), Pass),
            ((prt, false, false, true, true, false), Pass),
            ((s, true, true, false, false, true), Take),
            ((s, true, true, false, true, false), Pass),
            ((s, false, true, false, true, true), Pass),
            ((s, true, false, false, true, true), Pass),
        ] {
            let (key, shift, win, alt, snips, shown) = case;
            assert_eq!(decide(key, shift, win, alt, || snips, shown), want, "{case:?}");
        }
    }

    #[test]
    fn print_screen_opens_snipping_unless_switched_off() {
        assert!(setting_on(None, 22631));
        assert!(!setting_on(None, 19045), "Windows 10 copies the screen");
        assert!(setting_on(Some(1), 19045));
        assert!(!setting_on(Some(0), 22631));
    }

    #[test]
    fn the_hook_does_not_wait_for_the_work() {
        let (done, finished) = channel();
        let jobs = worker(move |job| {
            std::thread::sleep(Duration::from_millis(300));
            let _ = done.send((job, std::thread::current().id()));
        });
        let post = |job| jobs.send(job).unwrap();
        let start = Instant::now();
        assert_eq!(handle(Action::Take, post, || LRESULT(0)), LRESULT(1));
        assert!(start.elapsed() < Duration::from_millis(200));
        for want in [Job::Show, Job::Launch] {
            let (job, thread) = finished.recv().unwrap();
            assert_eq!(job, want);
            assert_ne!(thread, std::thread::current().id());
        }
    }

    #[test]
    fn a_passed_or_already_taken_key_starts_no_snip() {
        for (action, other, answer, want) in [
            (Action::Pass, 0, 0, vec![]),
            (Action::ShowAndPass, 0, 0, vec![Job::Show]),
            (Action::Take, 1, 1, vec![Job::Show]),
        ] {
            let sent = Mutex::new(vec![]);
            let got = handle(action, |j| sent.lock().unwrap().push(j), || LRESULT(other));
            assert_eq!((got, sent.into_inner().unwrap()), (LRESULT(answer), want));
        }
    }

    #[test]
    fn a_held_key_starts_one_snip() {
        let t = Instant::now();
        assert!(!repeat(None, t));
        assert!(repeat(Some(t), t + Duration::from_millis(30)));
        assert!(!repeat(Some(t), t + Duration::from_secs(1)));
    }
}
