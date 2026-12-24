//! The right-click menu, shared by the glass and the plain strip. It stays
//! open while readings and options are ticked; they apply when it closes.
use std::cell::RefCell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{PCSTR, PCWSTR, w};

use crate::extra;
use crate::graphics;
use crate::strip::{ANCHORS, METRICS, SHAPES, Settings, device_names};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    None,
    Changed,
    Exit,
    /// Save, then exit: an elevated copy is taking over.
    Restart,
}

const EXIT: usize = 1;
const TOPMOST: usize = 2;
const CLICK_THROUGH: usize = 4;
const ADMIN: usize = 5;
const LOCK_ORDER: usize = 6;
const SHOW: usize = 8;
const STARTUP: usize = 9;
const OPACITY: usize = 200;
const SIZE: usize = 300;
const METRIC: usize = 1000;
const SHAPE: usize = 400;
const STYLE: usize = 600;
const PLACE: usize = 700;
const DEVICE: usize = 800;
const GRAPHICS: usize = 900;
const RENDERER: usize = 950;
/// What draws the glass: Direct3D 11, then wgpu's Vulkan.
const RENDERERS: [&str; 2] = ["Direct3D 11", "Vulkan"];

/// Menus of this process are drawn dark, whatever the theme: the light one
/// glares over the dark strip. `uxtheme` exports this by number only
/// (135 `SetPreferredAppMode`, 136 `FlushMenuThemes`, Windows 10 1903 on).
pub fn dark_menus() -> bool {
    const FORCE_DARK: i32 = 2;
    unsafe {
        let Ok(library) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else {
            return false;
        };
        let at = |n: usize| GetProcAddress(library, PCSTR(n as *const u8));
        let (Some(set), Some(flush)) = (at(135), at(136)) else { return false };
        let set: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set);
        let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
        set(FORCE_DARK);
        flush();
        true
    }
}

/// Translucent is picked by its opacity, in a submenu of its own.
const STYLES: [&str; 2] = ["Glass", "Regular"];

fn style(s: &Settings) -> usize {
    match (s.glass, s.frosted) {
        (false, _) => 2,
        (true, true) => 1,
        (true, false) => 0,
    }
}

const SIZES: [f32; 5] = [1.0, 1.25, 1.5, 2.0, 2.5];
/// The opacities Argus offers.
const OPACITIES: [u8; 5] = [100, 90, 80, 70, 60];

/// What this PC has that some entries need.
#[derive(Clone, Copy)]
struct Present {
    battery: bool,
    nvidia: bool,
    amd_gpu: bool,
    amd_cpu: bool,
    asus_fans: bool,
}

/// Entries for hardware that is not there cannot be picked; their ticks are kept.
/// `acpi_temp`: the CPU temperature is then read on any make.
fn greyed(id: usize, has: Present, acpi_temp: bool) -> bool {
    if (GRAPHICS..GRAPHICS + graphics::CHOICES.len()).contains(&id) {
        return match graphics::CHOICES[id - GRAPHICS].0 {
            "amd" => !has.amd_gpu,
            "nvidia" => !has.nvidia,
            _ => false,
        };
    }
    if (DEVICE..DEVICE + device_names().len()).contains(&id) {
        return device_names()[id - DEVICE] == "BAT" && !has.battery;
    }
    if !(METRIC..METRIC + METRICS.len()).contains(&id) {
        return false;
    }
    let metric = &METRICS[id - METRIC];
    match metric.key {
        // read through NVIDIA's library; load and memory work on any GPU
        "gpuTemperature" | "gpuClock" | "gpuPower" => !has.nvidia,
        "cpuTemperature" => !has.amd_cpu && !acpi_temp,
        "cpuFan" | "gpuFan" => !has.asus_fans,
        _ => metric.group == "BAT" && !has.battery,
    }
}

unsafe fn item(menu: HMENU, id: usize, label: &str, checked: bool) {
    let label: Vec<u16> = label.encode_utf16().chain([0]).collect();
    let flags = if checked { MF_STRING | MF_CHECKED } else { MF_STRING };
    let _ = unsafe { AppendMenuW(menu, flags, id, PCWSTR(label.as_ptr())) };
}

unsafe fn submenu(menu: HMENU, child: HMENU, label: &str) {
    let label: Vec<u16> = label.encode_utf16().chain([0]).collect();
    let _ = unsafe { AppendMenuW(menu, MF_POPUP, child.0 as usize, PCWSTR(label.as_ptr())) };
}

/// Applies the picked entry to the settings.
pub fn apply(s: &mut Settings, id: usize) -> Action {
    match id {
        EXIT => return Action::Exit,
        ADMIN => {
            if crate::elevated() || !crate::restart_as_admin() {
                return Action::None;
            }
            // the new copy reads the file: ask it for what needs the rights
            for key in ["cpuTemperature", "fps"] {
                if !s.metrics.iter().any(|k| k == key) {
                    s.toggle(key);
                }
            }
            return Action::Restart;
        }
        TOPMOST => s.topmost = !s.topmost,
        LOCK_ORDER => s.toggle_order_lock(),
        SHOW => s.on = !s.on,
        STARTUP => {
            let on = !startup_cached();
            *STARTUP_STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(on);
            // schtasks and reg can take seconds: never on the UI thread
            std::thread::spawn(apply_startup);
            return Action::None;
        }
        CLICK_THROUGH => s.click_through = !s.click_through,
        _ if id >= METRIC && id - METRIC < METRICS.len() => s.toggle(METRICS[id - METRIC].key),
        _ if id >= STYLE && id - STYLE < STYLES.len() => {
            (s.glass, s.frosted) = (true, id > STYLE);
        }
        _ if id >= RENDERER && id - RENDERER < RENDERERS.len() => s.d3d11 = id == RENDERER,
        _ if id >= GRAPHICS && id - GRAPHICS < graphics::CHOICES.len() => {
            s.graphics = id - GRAPHICS;
        }
        _ if id >= DEVICE && id - DEVICE < device_names().len() => {
            switch_device(s, device_names()[id - DEVICE]);
        }
        _ if id >= PLACE && id - PLACE < ANCHORS.len() => s.anchor = id - PLACE,
        _ if id >= SHAPE && id - SHAPE < SHAPES.len() => s.shape = SHAPES[id - SHAPE].0,
        _ if id >= SIZE && id - SIZE < SIZES.len() => s.size = SIZES[id - SIZE],
        _ if id >= OPACITY && id - OPACITY < OPACITIES.len() => {
            (s.glass, s.frosted, s.opacity) = (false, false, OPACITIES[id - OPACITY]);
        }
        _ => return Action::None,
    }
    Action::Changed
}

/// The reading of a device that has just the one: its entry is the device.
fn only_reading(device: &str) -> Option<&'static str> {
    let mut of_device = METRICS.iter().filter(|m| m.group == device);
    let first = of_device.next()?;
    of_device.next().is_none().then_some(first.key)
}

/// Whether a device is on and, having one reading, shows it.
fn device_shown(s: &Settings, device: &str) -> bool {
    s.devices.iter().any(|d| d == device)
        && only_reading(device).is_none_or(|key| s.metrics.iter().any(|k| k == key))
}

/// Switches a device off, or on so that it shows.
fn switch_device(s: &mut Settings, device: &str) {
    if let Some(key) = only_reading(device)
        && !s.metrics.iter().any(|k| k == key)
    {
        // ticking the reading switches the device on too
        s.toggle(key);
        return;
    }
    s.toggle_device(device);
}

/// Entries that only change a setting: picking one leaves the menu open.
fn stays_open(id: usize) -> bool {
    id != 0 && id != EXIT && id != ADMIN && id != STARTUP && id != u32::MAX as usize
}

/// Whether an entry that stays open shows a tick.
fn ticked(s: &Settings, id: usize) -> bool {
    let at = |base: usize, len: usize| (id >= base && id - base < len).then(|| id - base);
    if let Some(i) = at(METRIC, METRICS.len()) {
        s.metrics.iter().any(|k| k == METRICS[i].key)
    } else if let Some(i) = at(STYLE, STYLES.len()) {
        style(s) == i
    } else if let Some(i) = at(RENDERER, RENDERERS.len()) {
        s.d3d11 == (i == 0)
    } else if let Some(i) = at(GRAPHICS, graphics::CHOICES.len()) {
        s.graphics == i
    } else if let Some(i) = at(DEVICE, device_names().len()) {
        device_shown(s, device_names()[i])
    } else if let Some(i) = at(PLACE, ANCHORS.len()) {
        s.anchor == i
    } else if let Some(i) = at(SHAPE, SHAPES.len()) {
        s.shape == SHAPES[i].0
    } else if let Some(i) = at(SIZE, SIZES.len()) {
        (s.size - SIZES[i]).abs() < 0.01
    } else if let Some(i) = at(OPACITY, OPACITIES.len()) {
        !s.glass && s.opacity == OPACITIES[i]
    } else {
        match id {
            TOPMOST => s.topmost,
            LOCK_ORDER => s.lock_order,
            SHOW => s.on,
            CLICK_THROUGH => s.click_through,
            _ => false,
        }
    }
}

/// Whether a click is ours: an entry that can be ticked now.
fn takes(ids: &[usize], id: usize) -> bool {
    stays_open(id) && ids.contains(&id)
}

struct Open {
    settings: Settings,
    /// The menu and its submenus, the submenus last.
    menus: Vec<HMENU>,
    /// Every entry that can be ticked.
    ids: Vec<usize>,
}

thread_local!(static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) });

/// The entry under a screen point. Submenus lie over their parent, so they are
/// asked first.
unsafe fn entry_at(menus: &[HMENU], at: POINT) -> Option<usize> {
    menus.iter().rev().find_map(|&m| unsafe {
        let i = MenuItemFromPoint(None, m, at);
        (i >= 0).then(|| GetMenuItemID(m, i) as usize)
    })
}

/// Takes a click on a ticking entry before the menu sees it (which would close it).
unsafe extern "system" fn filter(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let msg = &*(lp.0 as *const MSG);
        if code == MSGF_MENU as i32 && msg.message == WM_LBUTTONUP {
            let taken = OPEN.with_borrow_mut(|open| {
                let Some(open) = open else { return false };
                let id = entry_at(&open.menus, msg.pt);
                let Some(id) = id.filter(|&id| takes(&open.ids, id)) else { return false };
                apply(&mut open.settings, id);
                for &id in &open.ids {
                    let tick = if ticked(&open.settings, id) { MF_CHECKED } else { MF_UNCHECKED };
                    for &m in &open.menus {
                        CheckMenuItem(m, id as u32, (MF_BYCOMMAND | tick).0);
                    }
                }
                let _ = InvalidateRect(Some(WindowFromPoint(msg.pt)), None, false);
                true
            });
            if taken {
                return LRESULT(1);
            }
        }
        CallNextHookEx(None, code, wp, lp)
    }
}

/// Shows the menu at the pointer and applies to `s` what was picked in it.
pub fn show(hwnd: HWND, s: &mut Settings) -> Action {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return Action::None };
        let mut menus = vec![menu];
        let mut ids = vec![SHOW, TOPMOST, CLICK_THROUGH, LOCK_ORDER];
        let (percent, watts) = crate::sensors::bounded(std::time::Duration::from_millis(500), extra::battery).unwrap_or((None, None));
        let gpus = graphics::present();
        let has = Present {
            battery: percent.is_some() || watts.is_some(),
            nvidia: gpus.contains(&graphics::NVIDIA),
            amd_gpu: gpus.contains(&graphics::AMD),
            amd_cpu: crate::cputemp::amd_cpu(),
            asus_fans: crate::sensors::has_asus_fans(),
        };
        let mut group = "";
        let mut child = HMENU::default();
        for (i, m) in METRICS.iter().enumerate() {
            if only_reading(m.group).is_some() {
                group = m.group;
                let at = device_names().iter().position(|d| *d == group).unwrap_or(0);
                ids.push(DEVICE + at);
                item(menu, DEVICE + at, group, ticked(s, DEVICE + at));
                continue;
            }
            if m.group != group {
                group = m.group;
                let Ok(c) = CreatePopupMenu() else { continue };
                child = c;
                menus.push(c);
                submenu(menu, child, group);
                // the master switch, above the device's readings
                let at = device_names().iter().position(|d| *d == group).unwrap_or(0);
                ids.push(DEVICE + at);
                let all = format!("Show {group}");
                item(child, DEVICE + at, &all, ticked(s, DEVICE + at));
                let _ = AppendMenuW(child, MF_SEPARATOR, 0, None);
            }
            ids.push(METRIC + i);
            item(child, METRIC + i, m.title, ticked(s, METRIC + i));
        }
        for &id in ids.iter().filter(|&&id| greyed(id, has, s.acpi_temp)) {
            for &m in &menus {
                let _ = EnableMenuItem(m, id as u32, MF_BYCOMMAND | MF_GRAYED);
            }
        }
        // the menu itself ignores a click on a greyed entry: neither must we
        ids.retain(|&id| !greyed(id, has, s.acpi_temp));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        item(menu, STARTUP, "Start with Windows", startup_cached());
        item(menu, TOPMOST, "Always on top", s.topmost);
        item(menu, LOCK_ORDER, "Lock device order", s.lock_order);
        item(menu, CLICK_THROUGH, "Click-through (undo from the tray icon)", s.click_through);
        if let Ok(styles) = CreatePopupMenu() {
            menus.push(styles);
            submenu(menu, styles, "Style");
            for (i, label) in STYLES.iter().enumerate() {
                ids.push(STYLE + i);
                item(styles, STYLE + i, label, ticked(s, STYLE + i));
            }
            if let Ok(clear) = CreatePopupMenu() {
                for (i, v) in OPACITIES.iter().enumerate() {
                    ids.push(OPACITY + i);
                    item(clear, OPACITY + i, &format!("{v}%"), ticked(s, OPACITY + i));
                }
                menus.push(clear);
                submenu(styles, clear, "Translucent");
            }
        }
        // the plain strip uses no GPU
        if s.glass
            && let Ok(gpus) = CreatePopupMenu()
        {
            let (x, y) = graphics::spot(s.x, s.y, s.saved.as_ref(), &crate::placement::monitors());
            let auto = graphics::auto_label(graphics::driver_at(graphics::AUTO, x, y));
            for (i, (_, label)) in graphics::CHOICES.iter().enumerate() {
                ids.push(GRAPHICS + i);
                let label = if i == graphics::AUTO { auto.as_str() } else { label };
                item(gpus, GRAPHICS + i, label, ticked(s, GRAPHICS + i));
            }
            let _ = AppendMenuW(gpus, MF_SEPARATOR, 0, None);
            for (i, label) in RENDERERS.iter().enumerate() {
                ids.push(RENDERER + i);
                item(gpus, RENDERER + i, label, ticked(s, RENDERER + i));
            }
            menus.push(gpus);
            submenu(menu, gpus, "Performance");
        }
        if let Ok(places) = CreatePopupMenu() {
            menus.push(places);
            submenu(menu, places, "Position");
            let entry = |m: HMENU, i: usize| item(m, PLACE + i, ANCHORS[i].1, ticked(s, PLACE + i));
            ids.extend((0..ANCHORS.len()).map(|i| PLACE + i));
            entry(places, 0);
            entry(places, 1);
            for (name, first) in [("Top", 2), ("Bottom", 5)] {
                if let Ok(side) = CreatePopupMenu() {
                    (first..first + 3).for_each(|i| entry(side, i));
                    menus.push(side);
                    submenu(places, side, name);
                }
            }
        }
        if let Ok(shapes) = CreatePopupMenu() {
            for (i, (_, _, label)) in SHAPES.iter().enumerate() {
                ids.push(SHAPE + i);
                item(shapes, SHAPE + i, label, ticked(s, SHAPE + i));
            }
            menus.push(shapes);
            submenu(menu, shapes, "Shape");
        }
        if let Ok(sizes) = CreatePopupMenu() {
            for (i, v) in SIZES.iter().enumerate() {
                let label = format!("{:.0}%", v * 100.0);
                ids.push(SIZE + i);
                item(sizes, SIZE + i, &label, ticked(s, SIZE + i));
            }
            menus.push(sizes);
            submenu(menu, sizes, "Size");
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let admin = crate::elevated();
        let label = if admin {
            "Running as administrator"
        } else {
            "Run as administrator (CPU temperature, FPS)"
        };
        item(menu, ADMIN, label, admin);
        let key = if crate::tray::hotkey_taken() { "in use by another program" } else { &s.hotkey };
        item(menu, SHOW, &format!("Show stat\t{key}"), s.on);
        item(menu, EXIT, "Exit GlassStat", false);
        OPEN.set(Some(Open { settings: s.clone(), menus, ids }));
        let hook = SetWindowsHookExW(WH_MSGFILTER, Some(filter), None, GetCurrentThreadId());
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(hwnd);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY;
        let id = TrackPopupMenu(menu, flags, p.x, p.y, None, hwnd, None).0 as usize;
        if let Ok(hook) = hook {
            let _ = UnhookWindowsHookEx(hook);
        }
        let _ = DestroyMenu(menu);
        let before = s.clone();
        if let Some(open) = OPEN.take() {
            *s = open.settings;
        }
        // an entry chosen by keyboard still arrives here
        let action = apply(s, id);
        // the other renderer is another window: a new copy takes over
        let renderer = (s.glass, s.graphics, s.d3d11) != (before.glass, before.graphics, before.d3d11);
        if renderer && action != Action::Restart && crate::restart() {
            return Action::Restart;
        }
        match action {
            Action::None if *s != before => Action::Changed,
            action => action,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_styles_are_glass_regular_and_translucent() {
        assert_eq!(STYLES, ["Glass", "Regular"]);
    }

    #[test]
    fn entries_for_missing_hardware_are_greyed() {
        let none = Present { battery: false, nvidia: false, amd_gpu: false, amd_cpu: false, asus_fans: false };
        let all = Present { battery: true, nvidia: true, amd_gpu: true, amd_cpu: true, asus_fans: true };
        let at = |key: &str| METRIC + METRICS.iter().position(|m| m.key == key).unwrap();
        for key in ["cpuTemperature", "cpuFan", "gpuTemperature", "gpuClock", "gpuPower", "gpuFan"] {
            assert!(greyed(at(key), none, false) && !greyed(at(key), all, false), "{key}");
        }
        for key in ["cpu", "gpu", "gpuMemory"] {
            assert!(!greyed(at(key), none, false), "{key}");
        }
        assert!(!greyed(at("cpuTemperature"), none, true));
        // Performance: Auto always, a make only when it is there
        assert_eq!([0, 1, 2].map(|i| greyed(GRAPHICS + i, none, false)), [false, true, true]);
        assert!(!greyed(RENDERER, none, false));
    }

    #[test]
    fn the_menu_can_be_drawn_dark() {
        assert!(dark_menus());
    }

    #[test]
    fn the_renderer_is_picked_under_performance() {
        let mut s = Settings::default();
        assert!(ticked(&s, RENDERER) && !ticked(&s, RENDERER + 1));
        assert_eq!(apply(&mut s, RENDERER + 1), Action::Changed);
        assert!(!s.d3d11 && ticked(&s, RENDERER + 1) && stays_open(RENDERER + 1));
        apply(&mut s, RENDERER);
        assert!(s.d3d11);
    }

    #[test]
    fn click_through_is_undone_by_the_same_entry() {
        let mut s = Settings { click_through: true, ..Default::default() };
        assert_eq!(apply(&mut s, CLICK_THROUGH), Action::Changed);
        assert!(!s.click_through);
    }

    #[test]
    fn ticking_entries_keep_the_menu_open() {
        for id in [TOPMOST, CLICK_THROUGH, METRIC, SIZE + 1, OPACITY] {
            assert!(stays_open(id), "{id}");
        }
        // leaving, restarting and submenu headers close or open as usual
        for id in [0, EXIT, ADMIN, u32::MAX as usize] {
            assert!(!stays_open(id), "{id}");
        }
        let mut s = Settings::default();
        assert!(ticked(&s, METRIC) && ticked(&s, SIZE) && !ticked(&s, SIZE + 3));
        apply(&mut s, METRIC);
        apply(&mut s, SIZE + 3);
        assert!(!ticked(&s, METRIC) && ticked(&s, SIZE + 3) && !ticked(&s, SIZE));
    }

    #[test]
    fn a_master_entry_switches_its_device() {
        let mut s = Settings::default();
        assert!(ticked(&s, DEVICE) && stays_open(DEVICE));
        apply(&mut s, DEVICE);
        assert!(!ticked(&s, DEVICE) && s.devices == ["RAM", "GPU"]);
        apply(&mut s, DEVICE);
        assert_eq!(s.devices, ["RAM", "GPU", "CPU"]);
    }

    #[test]
    fn style_and_position_entries() {
        let mut s = Settings::default();
        // translucent is picked by its opacity, then glass and frosted take it back
        apply(&mut s, OPACITY + 2);
        assert_eq!((s.glass, s.frosted, s.opacity), (false, false, 80));
        assert!(ticked(&s, OPACITY + 2) && !ticked(&s, STYLE) && !ticked(&s, STYLE + 1));
        for (i, want) in [(1, (true, true)), (0, (true, false))] {
            apply(&mut s, STYLE + i);
            assert_eq!((s.glass, s.frosted), want);
            assert!(ticked(&s, STYLE + i) && stays_open(STYLE + i));
            assert!(!ticked(&s, OPACITY + 2));
        }
        apply(&mut s, PLACE + 5);
        assert!(s.anchor == 5 && ticked(&s, PLACE + 5) && !ticked(&s, PLACE));
        apply(&mut s, PLACE + 1);
        assert!(!s.draggable() && !s.held() && ticked(&s, PLACE + 1));
    }

    #[test]
    fn battery_entries_are_greyed_without_a_battery() {
        let all = Present { battery: true, nvidia: true, amd_gpu: true, amd_cpu: true, asus_fans: true };
        let without = Present { battery: false, ..all };
        let bat = device_names().iter().position(|d| *d == "BAT").unwrap();
        let charge = METRICS.iter().position(|m| m.key == "battery").unwrap();
        for id in [DEVICE + bat, METRIC + charge] {
            assert!(greyed(id, without, false) && !greyed(id, all, false), "{id}");
        }
        assert!(!greyed(METRIC, without, false) && !greyed(DEVICE, without, false) && !greyed(TOPMOST, without, false));
        // a greyed entry is not ticked by a click
        assert!(takes(&[METRIC], METRIC) && !takes(&[METRIC], METRIC + charge));
    }

    #[test]
    fn a_device_with_one_reading_is_one_entry() {
        assert_eq!(only_reading("RAM"), Some("memory"));
        assert_eq!(only_reading("CPU"), None);
        let ram = DEVICE + device_names().iter().position(|d| *d == "RAM").unwrap();
        let mut s = Settings::default();
        apply(&mut s, ram);
        assert!(!ticked(&s, ram));
        apply(&mut s, ram);
        assert!(ticked(&s, ram));
        // on in an old file with its reading unticked: one click shows it
        let mut s = Settings::parse("metrics=cpu\ndevices=CPU,RAM");
        assert!(!ticked(&s, ram));
        apply(&mut s, ram);
        assert!(ticked(&s, ram) && s.metrics.iter().any(|k| k == "memory"));
    }

    #[test]
    fn picks_change_the_settings() {
        let mut s = Settings::default();
        assert_eq!(apply(&mut s, 0), Action::None);
        assert_eq!(apply(&mut s, EXIT), Action::Exit);
        apply(&mut s, PLACE + 1);
        apply(&mut s, METRIC); // the first reading, shown by default
        apply(&mut s, OPACITY + 4);
        apply(&mut s, SIZE + 3);
        assert_eq!(s.size, 2.0);
        assert!(s.anchor == 1 && !s.metrics.contains(&"cpu".to_string()));
        assert_eq!(s.opacity, 60);
    }
}

/// Whether it starts with Windows, as last read on a worker thread. The first
/// call answers "no" and starts the read, so a menu never waits on schtasks or reg.
static STARTUP_STATE: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);

/// Carries out the last choice, then keeps what Windows really has: without
/// admin rights the logon task stays.
fn apply_startup() {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let state = || STARTUP_STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(on) = *state() else { return };
    crate::install::set_start_with_windows(on);
    let now = crate::install::starts_with_windows();
    let mut kept = state();
    // clicked again meanwhile: that click's own thread follows
    if *kept == Some(on) {
        *kept = Some(now);
    }
}

pub fn startup_cached() -> bool {
    let known = *STARTUP_STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(on) = known {
        return on;
    }
    std::thread::spawn(|| {
        let on = crate::install::starts_with_windows();
        let mut state = STARTUP_STATE.lock().unwrap_or_else(|e| e.into_inner());
        state.get_or_insert(on);
    });
    false
}
