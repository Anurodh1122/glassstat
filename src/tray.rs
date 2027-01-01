//! A notification-area icon with the strip's menu, so that the settings stay
//! reachable while the strip lets clicks through. It runs on its own thread
//! and only reports what was picked.
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Power::{POWERBROADCAST_SETTING, RegisterPowerSettingNotification};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, w};

use crate::glass::live;
use crate::icon::pixels;
use crate::menu::{self, Action};
use crate::strip::Settings;

const CALLBACK: u32 = WM_APP + 1;
/// Posted by the setup program: quit as from the menu.
pub const QUIT: u32 = WM_APP + 2;

static PICKED: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
/// What the menu here was closed with, for the strip to take.
static CHOICE: Mutex<Option<(Action, Settings)>> = Mutex::new(None);
static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// Explorer announces a new taskbar with this; the icon has to be added again.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

/// A click of either button on the icon opens the menu.
fn opens_menu(mouse: u32) -> bool {
    mouse == WM_LBUTTONUP || mouse == WM_RBUTTONUP
}

/// Whether the strip is shown, for the icon's colour.
static SHOWN: AtomicBool = AtomicBool::new(true);
static TAKEN: AtomicBool = AtomicBool::new(false);

pub fn hotkey_taken() -> bool {
    TAKEN.load(Ordering::SeqCst)
}

pub fn shown() -> bool {
    SHOWN.load(Ordering::SeqCst)
}

/// Greys the icon while the strip is off.
pub fn set_shown(on: bool) {
    let hwnd = WINDOW.load(Ordering::SeqCst);
    if SHOWN.swap(on, Ordering::SeqCst) != on && hwnd != 0 {
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data(HWND(hwnd as *mut _))) };
    }
}

/// "Alt+S" as modifiers and a virtual key: a letter, digit or F1-F12
/// with at least one modifier.
fn parse_hotkey(text: &str) -> Option<(u32, u32)> {
    let (mut mods, mut key) = (0, None);
    for part in text.split('+').map(|p| p.trim().to_ascii_uppercase()) {
        match part.as_str() {
            "ALT" => mods |= MOD_ALT.0,
            "CTRL" => mods |= MOD_CONTROL.0,
            "SHIFT" => mods |= MOD_SHIFT.0,
            "WIN" => mods |= MOD_WIN.0,
            p if key.is_none() && p.len() == 1 && p.as_bytes()[0].is_ascii_alphanumeric() => {
                key = Some(u32::from(p.as_bytes()[0]));
            }
            p if key.is_none() => {
                let n: u32 = p.strip_prefix('F')?.parse().ok()?;
                key = Some((1..=12).contains(&n).then(|| 0x6F + n)?);
            }
            _ => return None,
        }
    }
    (mods != 0).then_some((mods, key?))
}

const SIDE: usize = 32;

/// The icon greyed and dimmed, for the strip switched off.
fn greyed(mut p: Vec<u8>) -> Vec<u8> {
    for c in p.chunks_exact_mut(4) {
        let grey = ((u32::from(c[0]) * 11 + u32::from(c[1]) * 59 + u32::from(c[2]) * 30) / 180) as u8;
        c[..3].fill(grey);
    }
    p
}

/// Made once and kept for as long as the program runs.
fn icon(on: bool) -> HICON {
    static ICONS: [OnceLock<isize>; 2] = [OnceLock::new(), OnceLock::new()];
    let made = ICONS[usize::from(on)].get_or_init(|| {
        // the mask is unused where the colour has its own alpha
        let mask = [0u8; SIDE * SIDE / 8];
        let side = SIDE as i32;
        unsafe { CreateIcon(None, side, side, 1, 32, mask.as_ptr(), (if on { pixels(SIDE) } else { greyed(pixels(SIDE)) }).as_ptr()) }
            .or_else(|_| unsafe { LoadIconW(None, IDI_APPLICATION) })
            .map_or(0, |i| i.0 as isize)
    });
    HICON(*made as *mut _)
}

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut d = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: CALLBACK,
        hIcon: icon(SHOWN.load(Ordering::SeqCst)),
        ..Default::default()
    };
    for (to, from) in d.szTip.iter_mut().zip("GlassStat".encode_utf16()) {
        *to = from;
    }
    d
}

// declared here: the windows crate's feature for it is not switched on
windows::core::link!("wtsapi32.dll" "system" fn WTSRegisterSessionNotification(hwnd: HWND, flags: u32) -> i32);

/// GUID_SESSION_DISPLAY_STATUS (this session, not the PC's own screen): 0 off, 1 on, 2 dimmed.
const DISPLAY_STATE: GUID = GUID::from_u128(0x2b84c20e_ad23_4ddf_93db_05ffbd7efca5);

/// What a message says about whether anyone can see the strip.
fn away_change(msg: u32, wp: usize, display: Option<u8>) -> Option<(u8, bool)> {
    match (msg, wp as u32) {
        (WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK) => Some((live::LOCKED, true)),
        (WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK) => Some((live::LOCKED, false)),
        (WM_POWERBROADCAST, PBT_POWERSETTINGCHANGE) => display.map(|d| (live::DISPLAY_OFF, d == 0)),
        _ => None,
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        // the lock and the display: capture and sampling stop meanwhile
        let display = (msg == WM_POWERBROADCAST && wp.0 as u32 == PBT_POWERSETTINGCHANGE)
            .then(|| &*(lp.0 as *const POWERBROADCAST_SETTING))
            .filter(|s| s.PowerSetting == DISPLAY_STATE)
            .map(|s| s.Data[0]);
        if let Some((why, on)) = away_change(msg, wp.0, display) {
            live::set_away(why, on);
        }
        if msg == CALLBACK && opens_menu(lp.0 as u32) {
            // the settings file is written on every change: it has the ticks
            let mut settings = crate::load();
            let action = menu::show(hwnd, &mut settings);
            if action != Action::None
                && let Some(report) = PICKED.get()
            {
                *CHOICE.lock().unwrap_or_else(|e| e.into_inner()) = Some((action, settings));
                report();
            }
        } else if msg == QUIT {
            *CHOICE.lock().unwrap_or_else(|e| e.into_inner()) = Some((Action::Exit, crate::load()));
            if let Some(report) = PICKED.get() {
                report();
            }
        } else if msg == WM_HOTKEY {
            let mut settings = crate::load();
            settings.on = !settings.on;
            if let Some(report) = PICKED.get() {
                *CHOICE.lock().unwrap_or_else(|e| e.into_inner()) = Some((Action::Changed, settings));
                report();
            }
        } else if msg == TASKBAR_CREATED.load(Ordering::Relaxed) && msg != 0 {
            let _ = Shell_NotifyIconW(NIM_ADD, &data(hwnd));
        } else {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        LRESULT(0)
    }
}

/// The last choice made in the icon's menu, once.
pub fn take() -> Option<(Action, Settings)> {
    CHOICE.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// Adds the icon; `picked` is called when something was chosen in its menu.
pub fn spawn(picked: impl Fn() + Send + Sync + 'static) {
    if PICKED.set(Box::new(picked)).is_err() {
        return;
    }
    std::thread::spawn(|| unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return };
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: module.into(),
            lpszClassName: w!("GlassStatTray"),
            ..Default::default()
        };
        RegisterClassW(&class);
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
        let Ok(hwnd) = CreateWindowExW(
            Default::default(),
            w!("GlassStatTray"),
            None,
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        ) else {
            return;
        };
        WINDOW.store(hwnd.0 as isize, Ordering::SeqCst);
        // with administrator rights Explorer's message would be kept from us, and
        // the icon gone after Explorer restarts (or starts later than we do)
        let _ = ChangeWindowMessageFilterEx(hwnd, TASKBAR_CREATED.load(Ordering::Relaxed), MSGFLT_ALLOW, None);
        // 0: this session only; the display's state is also sent at once
        let _ = WTSRegisterSessionNotification(hwnd, 0);
        let _ = RegisterPowerSettingNotification(HANDLE(hwnd.0), &DISPLAY_STATE, DEVICE_NOTIFY_WINDOW_HANDLE);
        let settings = crate::load();
        SHOWN.store(settings.on, Ordering::SeqCst);
        let _ = Shell_NotifyIconW(NIM_ADD, &data(hwnd));
        // a test copy must not take the shortcut from the real one
        if crate::test_path("GLASSSTAT_SETTINGS").is_none()
            && let Some((mods, key)) = parse_hotkey(&settings.hotkey)
        {
            let mods = windows::Win32::UI::Input::KeyboardAndMouse::HOT_KEY_MODIFIERS(mods) | MOD_NOREPEAT;
            TAKEN.store(RegisterHotKey(Some(hwnd), 1, mods, key).is_err(), Ordering::SeqCst);
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            DispatchMessageW(&msg);
        }
    });
}

/// Takes the icon away before the process ends.
pub fn remove() {
    let hwnd = WINDOW.swap(0, Ordering::SeqCst);
    if hwnd != 0 {
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data(HWND(hwnd as *mut _))) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tray_icon_is_our_own() {
        let p = pixels(SIDE);
        let at = |x: usize, y: usize| &p[(y * SIDE + x) * 4..][..4];
        assert_eq!(at(0, 0)[3], 0);
        assert_eq!([at(7, 20), at(15, 10), at(23, 20)], [[14, 65, 183, 255], [70, 140, 247, 255], [40, 100, 222, 255]]); // rust bars
        assert_eq!(at(2, 16), [26, 28, 34, 255]);
        assert!(!icon(true).is_invalid() && !icon(false).is_invalid());
    }

    #[test]
    fn the_exe_carries_its_icon() {
        use windows::core::HSTRING;
        let exe = HSTRING::from(std::env::current_exe().unwrap().as_os_str());
        let count = unsafe { windows::Win32::UI::Shell::ExtractIconExW(&exe, -1, None, None, 0) };
        assert_eq!(count, 1);
    }

    #[test]
    fn the_icon_greys_when_the_strip_is_off() {
        let p = greyed(pixels(SIDE));
        assert!(p.chunks_exact(4).all(|c| c[0] == c[1] && c[1] == c[2]));
        assert!(p.chunks_exact(4).zip(pixels(SIDE).chunks_exact(4)).all(|(a, b)| a[3] == b[3]));
    }

    #[test]
    fn the_shortcut_is_read_from_text() {
        assert_eq!(parse_hotkey("Alt+Shift+R"), Some((5, u32::from(b'R'))));
        assert_eq!(parse_hotkey(&Settings::default().hotkey), Some((1, u32::from(b'S'))));
        assert_eq!(parse_hotkey("ctrl + F9"), Some((2, 0x78)));
        for bad in ["none", "", "R", "Alt+", "Alt+F13", "Alt+R+T"] {
            assert_eq!(parse_hotkey(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_setup_can_ask_it_to_quit() {
        unsafe { procedure(HWND::default(), QUIT, WPARAM(0), LPARAM(0)) };
        assert_eq!(take().map(|(action, _)| action), Some(Action::Exit));
    }

    #[test]
    fn a_lock_or_a_dark_display_pauses_and_their_end_resumes() {
        let session = |wp| away_change(WM_WTSSESSION_CHANGE, wp as usize, None);
        assert_eq!(session(WTS_SESSION_LOCK), Some((live::LOCKED, true)));
        assert_eq!(session(WTS_SESSION_UNLOCK), Some((live::LOCKED, false)));
        let display = |d| away_change(WM_POWERBROADCAST, PBT_POWERSETTINGCHANGE as usize, Some(d));
        assert_eq!(display(0), Some((live::DISPLAY_OFF, true)));
        assert_eq!(display(1), Some((live::DISPLAY_OFF, false)));
        assert_eq!(display(2), Some((live::DISPLAY_OFF, false))); // dimmed is seen
        assert_eq!(away_change(WM_POWERBROADCAST, PBT_POWERSETTINGCHANGE as usize, None), None);
    }

    #[test]
    fn either_button_on_the_icon_opens_the_menu() {
        assert!(opens_menu(WM_LBUTTONUP) && opens_menu(WM_RBUTTONUP));
        assert!(!opens_menu(WM_MOUSEMOVE) && !opens_menu(WM_LBUTTONDOWN));
    }
}
