//! `--install` and `--uninstall`: the program copies itself to Program Files,
//! where ordinary programs cannot replace it, and a logon task starts it there
//! with full rights, so Windows asks for approval only once.
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, w};

const NAME: &str = "GlassStat";
/// What it was called up to 0.5: an install of it is replaced.
const OLD: &str = "win-stats";
const RUN: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const APPS: &str = r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\GlassStat";
const NO_WINDOW: u32 = 0x0800_0000;

fn var(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).unwrap_or_default())
}

fn folder() -> PathBuf {
    var("ProgramFiles").join(NAME)
}

fn shortcut() -> PathBuf {
    var("ProgramData").join(r"Microsoft\Windows\Start Menu\Programs\GlassStat.lnk")
}

/// Settings live beside the program, except in Program Files, which a copy
/// without admin rights cannot write to: then in `%APPDATA%\GlassStat`.
pub fn settings_for(exe: &Path, program_files: &Path, app_data: &Path) -> PathBuf {
    let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    if !program_files.as_os_str().is_empty() && lower(exe).starts_with(lower(program_files)) {
        app_data.join(NAME).join("glassstat.ini")
    } else {
        exe.with_extension("ini")
    }
}

pub fn settings_path() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    settings_for(&exe, &var("ProgramFiles"), &var("APPDATA"))
}

fn installed() -> bool {
    std::env::current_exe().is_ok_and(|e| e.parent().is_some_and(|p| p == folder()))
}

fn run(program: &str, args: &[&str]) -> Option<Output> {
    let system = var("SystemRoot").join("System32");
    Command::new(system.join(program)).args(args).creation_flags(NO_WINDOW).output().ok()
}

fn ok(program: &str, args: &[&str]) -> bool {
    run(program, args).is_some_and(|o| o.status.success())
}

fn task_exists() -> bool {
    ok("schtasks.exe", &["/query", "/tn", NAME])
}

/// The logon task. `schtasks`' own defaults would not start it on battery and
/// would end it after three days, so it is described in full.
fn task_xml(exe: &str, user: &str) -> String {
    let text = |t: &str| t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let (exe, user) = (text(exe), text(user));
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers><LogonTrigger><UserId>{user}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command></Exec></Actions>
</Task>
"#
    )
}

fn create_task(exe: &Path) -> bool {
    let user = format!("{}\\{}", var("USERDOMAIN").display(), var("USERNAME").display());
    // beside the program: nothing without admin rights can change it there
    let Some(dir) = exe.parent() else { return false };
    let file = dir.join("task.xml");
    let mut bytes = vec![0xff, 0xfe];
    bytes.extend(task_xml(&exe.to_string_lossy(), &user).encode_utf16().flat_map(u16::to_le_bytes));
    if std::fs::write(&file, bytes).is_err() {
        return false;
    }
    let made = ok("schtasks.exe", &["/create", "/tn", NAME, "/xml", &file.to_string_lossy(), "/f"]);
    let _ = std::fs::remove_file(&file);
    made
}

/// Whether Windows starts the strip at sign-in.
pub fn starts_with_windows() -> bool {
    task_exists() || ok("reg.exe", &["query", RUN, "/v", NAME])
}

/// Turns that on or off. The installed copy, with admin rights, uses the task;
/// anything else the user's own startup list.
pub fn set_start_with_windows(on: bool) {
    let Ok(exe) = std::env::current_exe() else { return };
    let task = crate::elevated() && installed();
    if on && task {
        create_task(&exe);
    } else if on {
        let line = format!("\"{}\"", exe.display());
        ok("reg.exe", &["add", RUN, "/v", NAME, "/d", &line, "/f"]);
    }
    if !on {
        ok("reg.exe", &["delete", RUN, "/v", NAME, "/f"]);
        ok("schtasks.exe", &["/delete", "/tn", NAME, "/f"]);
    }
}

/// An installed copy started without admin rights hands over to the logon
/// task, which has them and asks nothing. True if it did.
pub fn hand_over_to_task() -> bool {
    installed() && !crate::elevated() && ok("schtasks.exe", &["/run", "/tn", NAME])
}

fn say(text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("GlassStat"), style) }
}

/// Runs this again with admin rights, which Windows asks about.
fn elevate(flag: &str) {
    let Ok(exe) = std::env::current_exe() else { return };
    unsafe {
        ShellExecuteW(None, w!("runas"), &HSTRING::from(exe.as_os_str()), &HSTRING::from(flag), None, SW_SHOWNORMAL);
    }
}

fn stop_other_copies() {
    let own = format!("PID ne {}", std::process::id());
    ok("taskkill.exe", &["/f", "/im", "glassstat.exe", "/fi", &own]);
    ok("taskkill.exe", &["/f", "/im", "win-stats.exe", "/fi", &own]);
    std::thread::sleep(std::time::Duration::from_millis(500));
}

/// Where an install takes its settings from, the first that exists: the
/// install under the old name, else the file beside the program being run.
fn settings_source(from: &Path, app_data: &Path, exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let old = app_data.join(OLD).join("win-stats.ini");
    [old, from.with_extension("ini")].into_iter().find(|p| exists(p))
}

/// Takes away the install under the old name. Its settings folder is left.
fn remove_old() {
    ok("schtasks.exe", &["/delete", "/tn", OLD, "/f"]);
    ok("reg.exe", &["delete", RUN, "/v", OLD, "/f"]);
    ok("reg.exe", &["delete", &APPS.replace(NAME, OLD), "/f"]);
    let _ = std::fs::remove_file(shortcut().with_file_name("win-stats.lnk"));
    let _ = std::fs::remove_dir_all(var("ProgramFiles").join(OLD));
}

pub fn install() {
    if !crate::elevated() {
        return elevate("--install");
    }
    let Ok(from) = std::env::current_exe() else { return };
    let to = folder().join("glassstat.exe");
    stop_other_copies();
    let copied = std::fs::create_dir_all(folder()).is_ok() && (from == to || std::fs::copy(&from, &to).is_ok());
    if !copied {
        say("Could not copy the program to Program Files.", MB_ICONERROR);
        return;
    }
    // the settings come along, once: a later install keeps the newer ones
    let settings = settings_for(&to, &var("ProgramFiles"), &var("APPDATA"));
    if let Some(dir) = settings.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if !settings.exists()
        && let Some(source) = settings_source(&from, &var("APPDATA"), |p| p.exists())
    {
        let _ = std::fs::copy(source, &settings);
    }
    remove_old();
    let quoted = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let link = format!(
        "$s = (New-Object -ComObject WScript.Shell).CreateShortcut('{}'); $s.TargetPath = '{}'; $s.Save()",
        quoted(&shortcut()),
        quoted(&to)
    );
    ok(r"WindowsPowerShell\v1.0\powershell.exe", &["-NoProfile", "-Command", &link]);
    let exe = to.to_string_lossy().into_owned();
    let remove = format!("\"{exe}\" --uninstall");
    for (name, value) in [
        ("DisplayName", NAME),
        ("DisplayVersion", env!("CARGO_PKG_VERSION")),
        ("DisplayIcon", exe.as_str()),
        ("InstallLocation", &folder().to_string_lossy()),
        ("UninstallString", remove.as_str()),
    ] {
        ok("reg.exe", &["add", APPS, "/v", name, "/d", value, "/f"]);
    }
    let task = create_task(&to);
    let started = task && ok("schtasks.exe", &["/run", "/tn", NAME]);
    say(
        if started {
            "Installed. It now starts with Windows; Alt+S shows and hides it."
        } else {
            "Installed, but the startup task could not be created. Start GlassStat from the Start menu."
        },
        MB_ICONINFORMATION,
    );
}

pub fn uninstall() {
    if !crate::elevated() {
        return elevate("--uninstall");
    }
    let answer = say("Remove GlassStat. Also delete its settings?", MB_YESNOCANCEL | MB_ICONQUESTION);
    if answer != IDYES && answer != IDNO {
        return;
    }
    stop_other_copies();
    set_start_with_windows(false);
    ok("reg.exe", &["delete", APPS, "/f"]);
    let _ = std::fs::remove_file(shortcut());
    if answer == IDYES {
        let _ = std::fs::remove_dir_all(var("APPDATA").join(NAME));
    }
    say("GlassStat is removed.", MB_ICONINFORMATION);
    // a running program cannot delete itself: a command does, a moment later
    if installed() {
        let line = format!("/c ping -n 3 127.0.0.1 >nul & rmdir /s /q \"{}\"", folder().display());
        let system = var("SystemRoot").join("System32");
        let _ = Command::new(system.join("cmd.exe"))
            .raw_arg(line)
            .current_dir(&system)
            .creation_flags(NO_WINDOW)
            .spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_program_files_copy_keeps_settings_in_app_data() {
        let at = |exe: &str| {
            settings_for(Path::new(exe), Path::new(r"C:\Program Files"), Path::new(r"C:\Users\a\AppData\Roaming"))
        };
        assert_eq!(at(r"c:\program files\GlassStat\glassstat.exe"), Path::new(r"C:\Users\a\AppData\Roaming\GlassStat\glassstat.ini"));
        assert_eq!(at(r"E:\x\glassstat.exe"), Path::new(r"E:\x\glassstat.ini"));
    }

    #[test]
    fn the_exe_needs_no_visual_c_runtime() {
        assert!(cfg!(target_feature = "crt-static"), "see .cargo/config.toml");
    }

    #[test]
    fn settings_of_the_old_name_are_carried_over_first() {
        let (from, data) = (Path::new(r"E:\x\glassstat.exe"), Path::new(r"C:\d"));
        let old = Path::new(r"C:\d\win-stats\win-stats.ini");
        let beside = Path::new(r"E:\x\glassstat.ini");
        assert_eq!(settings_source(from, data, |_| true).as_deref(), Some(old));
        assert_eq!(settings_source(from, data, |p| p == beside).as_deref(), Some(beside));
        assert_eq!(settings_source(from, data, |_| false), None);
        assert_eq!(APPS.replace(NAME, OLD), APPS.strip_suffix(NAME).unwrap().to_string() + OLD);
    }

    #[test]
    fn the_logon_task_has_full_rights_and_no_limits() {
        let xml = task_xml(r"C:\Program Files\GlassStat\glassstat.exe", r"PC\a&b");
        for part in [
            "<RunLevel>HighestAvailable</RunLevel>",
            "<DisallowStartIfOnBatteries>false<",
            "<ExecutionTimeLimit>PT0S<",
            r"<Command>C:\Program Files\GlassStat\glassstat.exe</Command>",
            r"PC\a&amp;b",
        ] {
            assert!(xml.contains(part), "{part}");
        }
    }
}
