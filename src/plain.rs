//! The light strip: GDI on a translucent window, no GPU.
use std::cell::RefCell;
use std::path::PathBuf;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::menu::{self, Action};
use crate::placement::{self, Hooks, Saved};
use crate::sensors::{Readings, Sampler};
use crate::strip::{self, Ink, Level, Settings};

struct App {
    sampler: Sampler,
    readings: Readings,
    settings: Settings,
    path: PathBuf,
    font: HFONT,
    /// Screen scale, before the chosen size.
    dpi: f64,
    scale: f64,
    unlock: Option<HANDLE>,
    dragging: bool,
}

thread_local!(static APP: RefCell<Option<App>> = const { RefCell::new(None) });

/// Screens changed.
const DISPLAYS: u32 = WM_APP + 3;

/// Posted by the tray icon's thread after a choice in its menu.
const PICKED: u32 = WM_APP + 2;

fn font(scale: f64) -> HFONT {
    unsafe {
        CreateFontW(
            -(13.0 * scale).round() as i32,
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        )
    }
}

/// Use this scale, with a font to match.
fn rescale(app: &mut App, scale: f64) {
    if (scale - app.scale).abs() > 0.001 {
        let _ = unsafe { DeleteObject(app.font.into()) };
        (app.scale, app.font) = (scale, font(scale));
    }
}

/// Draws the readings and returns their size; with `paint` false it only measures.
fn draw(app: &App, dc: HDC, paint: bool) -> (i32, i32) {
    unsafe {
        SelectObject(dc, app.font.into());
        SetBkMode(dc, TRANSPARENT);
        let extent = |t: &str| {
            let t: Vec<u16> = t.encode_utf16().collect();
            let mut size = SIZE::default();
            let _ = GetTextExtentPoint32W(dc, &t, &mut size);
            size
        };
        let measure = |t: &str| extent(t).cx as f32;
        let (w, h, pieces) =
            strip::layout(&app.readings, &app.settings, &measure, app.scale as f32);
        for p in pieces.iter().filter(|_| paint) {
            SetTextColor(
                dc,
                COLORREF(match p.ink {
                    // BGR
                    Ink::Label => 0x00F0C060,
                    Ink::Value(Level::Normal) => 0x00FFFFFF,
                    Ink::Value(Level::High) => 0x0030B0FF,
                    Ink::Value(Level::Critical) => 0x005050FF,
                }),
            );
            let t: Vec<u16> = p.text.encode_utf16().collect();
            let y = p.y.round() as i32 - extent(&p.text).cy / 2;
            let _ = TextOutW(dc, p.x.round() as i32, y, &t);
        }
        (w.ceil() as i32, h.round() as i32)
    }
}

unsafe fn paint(hwnd: HWND, app: &App) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let mem = CreateCompatibleDC(Some(dc));
        let bmp = CreateCompatibleBitmap(dc, rc.right, rc.bottom);
        let old = SelectObject(mem, bmp.into());
        let back = CreateSolidBrush(COLORREF(0x00201C1A));
        FillRect(mem, &rc, back);
        draw(app, mem, true);
        let _ = BitBlt(dc, 0, 0, rc.right, rc.bottom, Some(mem), 0, 0, SRCCOPY);
        SelectObject(mem, old);
        let _ = DeleteObject(back.into());
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        let _ = EndPaint(hwnd, &ps);
    }
}

/// Where the strip goes in the window order; None leaves it where it is, so
/// that it does not push itself over a menu or a popup.
fn stacking(topmost: bool, dragging: bool, in_the_way: bool) -> Option<HWND> {
    if !topmost {
        return Some(HWND_NOTOPMOST);
    }
    crate::pane::raises(topmost, dragging, in_the_way).then_some(HWND_TOPMOST)
}

/// Opacity, click-through and stacking from the settings; size from the text.
fn fit(hwnd: HWND, app: &mut App) {
    unsafe {
        let mut style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        style &= !(WS_EX_TRANSPARENT.0 as isize);
        if app.settings.click_through {
            style |= WS_EX_TRANSPARENT.0 as isize;
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style);
        let alpha = (u32::from(app.settings.opacity) * 255 / 100) as u8;
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);

        let screens = placement::monitors();
        let mut now = RECT::default();
        let _ = GetWindowRect(hwnd, &mut now);
        let now = [now.left, now.top, now.right, now.bottom];
        let screen = match &app.settings.saved {
            Some(saved) if !app.dragging => saved.target(&screens),
            _ => placement::holding(now, &screens),
        };
        let (dpi, work) = screen.map_or((app.dpi, None), |m| (m.scale, Some(m.work)));
        app.dpi = dpi;
        // the chosen size, but never more than fits
        let dc = GetDC(Some(hwnd));
        let (mut w, mut h) = draw(app, dc, false);
        let content = (w as f32 / app.scale as f32, h as f32 / app.scale as f32);
        let size = work.map_or(app.settings.size, |work| {
            placement::fit_scale(app.settings.size, content, work, dpi)
        });
        rescale(app, dpi * f64::from(size));
        (w, h) = draw(app, dc, false);
        ReleaseDC(Some(hwnd), dc);
        let above = stacking(app.settings.topmost, app.dragging, crate::pane::popup_open());
        let keep = if above.is_none() { SWP_NOZORDER } else { SET_WINDOW_POS_FLAGS(0) };
        let _ = SetWindowPos(hwnd, above, 0, 0, w, h, SWP_NOMOVE | SWP_NOACTIVATE | keep);
        if !app.dragging
            && let Some(work) = work
        {
            let target = if app.settings.held() {
                let gap = (f64::from(strip::MARGIN_TO_EDGE) * dpi).round() as i32;
                Some(strip::place(app.settings.anchor, work, (w, h), gap))
            } else if let Some(saved) = &app.settings.saved {
                saved.resolve(&screens, (w, h))
            } else {
                // first run: keep the old position, inside the screen
                let (x, y) = (app.settings.x, app.settings.y);
                Some(placement::clamp([x, y, x + w, y + h], &screens))
            };
            if let Some((x, y)) = target {
                let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = SetWindowPos(hwnd, None, x, y, 0, 0, flags);
                (app.settings.x, app.settings.y) = (x, y);
                if app.settings.saved.is_none() {
                    app.settings.saved = Saved::capture([x, y, x + w, y + h], &screens);
                }
            }
        }
        crate::tray::set_shown(app.settings.on);
        crate::sensors::want(&app.settings);
        let _ = ShowWindow(hwnd, if app.settings.on { SW_SHOWNOACTIVATE } else { SW_HIDE });
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn with_app(f: impl FnOnce(&mut App)) {
    APP.with_borrow_mut(|app| {
        if let Some(app) = app {
            f(app);
        }
    });
}

fn save(app: &App) {
    let _ = std::fs::write(&app.path, app.settings.write());
}

fn refresh(hwnd: HWND) {
    with_app(|app| {
        // asked once: the signal is gone when read
        if crate::unlock_asked(app.unlock) && (app.settings.click_through || !app.settings.on) {
            (app.settings.click_through, app.settings.on) = (false, true);
            save(app);
        }
        if !app.settings.on {
            // reads nothing; lets the sensor thread close its sources
            app.sampler.sample();
            return;
        }
        if crate::glass::live::away() {
            return;
            return;
        }
        app.readings = app.sampler.sample();
        fit(hwnd, app);
    });
}

fn picked(hwnd: HWND, settings: Settings, action: Action) {
    match action {
        Action::Exit => {
            // ticks made before Exit are kept
            with_app(|app| {
                app.settings = settings;
                save(app);
            });
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        Action::Changed => with_app(|app| {
            app.settings = settings;
            save(app);
            fit(hwnd, app);
        }),
        Action::Restart => {
            with_app(|app| {
                app.settings = settings;
                save(app);
            });
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        Action::None => {}
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_TIMER => refresh(hwnd),
            WM_PAINT => APP.with_borrow(|app| match app {
                Some(app) => paint(hwnd, app),
                None => {
                    let _ = ValidateRect(Some(hwnd), None);
                }
            }),
            // The whole strip drags like a title bar.
            WM_NCHITTEST => return LRESULT(HTCAPTION as isize),
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            // only a free strip starts a move
            WM_NCLBUTTONDOWN
                if APP.with_borrow(|a| a.as_ref().is_some_and(|a| !a.settings.draggable())) => {}
            WM_ENTERSIZEMOVE => with_app(|app| app.dragging = true),
            WM_EXITSIZEMOVE => with_app(|app| {
                app.dragging = false;
                let mut r = RECT::default();
                if GetWindowRect(hwnd, &mut r).is_ok()
                    && (app.settings.x, app.settings.y) != (r.left, r.top)
                {
                    (app.settings.x, app.settings.y) = (r.left, r.top);
                    let rect = [r.left, r.top, r.right, r.bottom];
                    app.settings.saved = Saved::capture(rect, &placement::monitors());
                    save(app);
                }
            }),
            DISPLAYS => with_app(|app| fit(hwnd, app)),
            WM_NCRBUTTONUP => {
                // the menu runs its own loop, so the app is not held meanwhile
                let Some(mut settings) =
                    APP.with_borrow(|a| a.as_ref().map(|a| a.settings.clone()))
                else {
                    return LRESULT(0);
                };
                let action = menu::show(hwnd, &mut settings);
                picked(hwnd, settings, action);
            }
            PICKED => {
                if let Some((action, mut settings)) = crate::tray::take() {
                    // the strip knows where it is better than the file does
                    if let Some(live) =
                        APP.with_borrow(|a| a.as_ref().map(|a| a.settings.clone()))
                    {
                        (settings.x, settings.y, settings.saved) = (live.x, live.y, live.saved);
                    }
                    picked(hwnd, settings, action);
                }
            }
            WM_NCLBUTTONDBLCLK => {}
            WM_DESTROY => PostQuitMessage(0),
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}

pub fn run(
    settings: Settings,
    path: PathBuf,
    unlock: Option<HANDLE>,
) -> windows::core::Result<()> {
    unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            lpszClassName: w!("GlassStat"),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE
                | if settings.topmost { WS_EX_TOPMOST } else { WINDOW_EX_STYLE(0) },
            w!("GlassStat"),
            PCWSTR::null(),
            WS_POPUP,
            settings.x,
            settings.y,
            10,
            10,
            None,
            None,
            Some(instance),
            None,
        )?;
        let dpi = f64::from(GetDpiForWindow(hwnd)) / 96.0;
        let scale = dpi * f64::from(settings.size);
        let font = font(scale);
        crate::sensors::want(&settings);
        let Some(sampler) = Sampler::new(settings.acpi_temp) else { return Ok(()) };
        let interval = settings.interval_ms;
        APP.set(Some(App {
            sampler,
            readings: Readings::default(),
            settings,
            path,
            font,
            dpi,
            scale,
            unlock,
            dragging: false,
        }));
        placement::subclass(
            hwnd,
            Hooks {
                inset: Box::new(|| 0),
                display_changed: Box::new({
                    let window = hwnd.0 as isize;
                    move || {
                        let hwnd = Some(HWND(window as *mut _));
                        let _ = PostMessageW(hwnd, DISPLAYS, WPARAM(0), LPARAM(0));
                    }
                }),
                // this window hears the end of a move itself
                move_ended: Box::new(|| {}),
            },
        );
        let window = hwnd.0 as isize;
        crate::tray::spawn(move || {
            let hwnd = Some(HWND(window as *mut _));
            let _ = PostMessageW(hwnd, PICKED, WPARAM(0), LPARAM(0));
        });
        refresh(hwnd);
        SetTimer(Some(hwnd), 1, interval, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plain_strip_is_not_raised_over_a_menu_or_popup() {
        assert_eq!(stacking(true, false, false), Some(HWND_TOPMOST));
        assert_eq!(stacking(true, false, true), None);
        assert_eq!(stacking(true, true, false), None);
        assert_eq!(stacking(false, false, true), Some(HWND_NOTOPMOST));
    }
}
