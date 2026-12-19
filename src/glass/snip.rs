//! Lets the strip appear in screenshots, after the dock app `snip.rs`, and stops
//! Windows painting a title bar over it (the dock app `live::no_title_bar`).
//! Live glass is hidden from screen capture (or it would bend its own image),
//! so it shows itself while a snip is taken; the backdrop holds still meanwhile.
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Mutex, Once};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, KEYEVENTF_KEYUP, keybd_event,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PWSTR;

const VK_SNAPSHOT: u32 = 0x2C;

static STRIP: AtomicIsize = AtomicIsize::new(0);
static SINCE: Mutex<Option<Instant>> = Mutex::new(None);

fn since() -> Option<Instant> {
    *SINCE.lock().unwrap_or_else(|e| e.into_inner())
}

/// PrtScn, or Win+Shift+S.
fn is_snip_key(key: u32, shift: bool, win: bool) -> bool {
    key == VK_SNAPSHOT || (key == u32::from(b'S') && shift && win)
}

fn down(key: i32) -> bool {
    unsafe { GetAsyncKeyState(key) < 0 }
}

fn show() {
    *SINCE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    let strip = HWND(STRIP.load(Ordering::SeqCst) as *mut _);
    unsafe {
        let _ = SetWindowDisplayAffinity(strip, WDA_NONE);
        // Windows freezes the screen as soon as the snip starts: the change
        // must have reached the screen by then, and one frame is not enough
        for _ in 0..3 {
            let _ = DwmFlush();
        }
        std::thread::sleep(Duration::from_millis(60));
    }
}

unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 || !matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    let key = unsafe { (*(lparam.0 as *const KBDLLHOOKSTRUCT)).vkCode };
    if !is_snip_key(key, down(0x10), down(0x5B) || down(0x5C)) {
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    let again = since().is_some_and(|t| t.elapsed() < Duration::from_millis(600));
    show();
    // another hook (a dock app) may take the key and start the snip
    let taken = unsafe { CallNextHookEx(None, code, wparam, lparam) };
    if taken.0 != 0 {
        return taken;
    }
    // Windows would freeze the screen before the strip is on it, so the key is
    // kept and the snip started a moment later
    if !again {
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(150));
            let _ = std::process::Command::new("explorer.exe").arg("ms-screenclip:").spawn();
        });
    }
    // another key in between, or letting go of Win opens Start
    unsafe { keybd_event(0xFF, 0, KEYEVENTF_KEYUP, 0) };
    LRESULT(1)
}

/// Watch for the snip keys on this strip's behalf. The hook has a thread of its
/// own: Windows silently drops a hook that is slow to answer.
pub fn install(strip: HWND) {
    static ONCE: Once = Once::new();
    STRIP.store(strip.0 as isize, Ordering::SeqCst);
    ONCE.call_once(|| {
        std::thread::spawn(|| unsafe {
            if SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), None, 0).is_ok() {
                let mut message = MSG::default();
                while GetMessageW(&mut message, None, 0, 0).as_bool() {}
            }
        });
    });
}

fn snipping_in_front() -> bool {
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

/// True while a snip is being taken. Hides the strip from capture again after.
pub fn active() -> bool {
    let Some(since) = since() else { return false };
    // the overlay takes a moment to appear, and stays while selecting
    if since.elapsed() < Duration::from_secs(2) || snipping_in_front() {
        return true;
    }
    *SINCE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let strip = HWND(STRIP.load(Ordering::SeqCst) as *mut _);
    let _ = unsafe { SetWindowDisplayAffinity(strip, WDA_EXCLUDEFROMCAPTURE) };
    false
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
    fn the_snip_keys_are_recognised() {
        assert!(is_snip_key(VK_SNAPSHOT, false, false));
        assert!(is_snip_key(u32::from(b'S'), true, true));
        assert!(!is_snip_key(u32::from(b'S'), false, true));
        assert!(!is_snip_key(u32::from(b'S'), true, false));
    }
}
