//! What the setup program (`installer/glassstat.iss`) leaves to the app: it
//! puts the exe in Program Files, where ordinary programs cannot replace it,
//! and `--setup-done` makes the logon task that starts it there with full
//! rights, so Windows asks for approval only once.
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};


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
    std::env::current_exe().is_ok_and(|e| e.parent().is_some_and(|p| same_path(p, &folder())))
}

/// Windows gives the path as it was typed at the start: case means nothing.
fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// Longest a helper program (schtasks, reg, powershell) may take before it is killed:
/// a blocked one must not freeze the setup.
const LIMIT: Duration = Duration::from_secs(15);

/// Runs `command` and waits at most `limit`; None if it could not start or had to be killed.
fn run_limited(mut command: Command, limit: Duration) -> Option<std::process::ExitStatus> {
    let mut child = command
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn run(program: &str, args: &[&str]) -> Option<std::process::ExitStatus> {
    let system = var("SystemRoot").join("System32");
    let mut command = Command::new(system.join(program));
    command.args(args);
    run_limited(command, LIMIT)
}

fn ok(program: &str, args: &[&str]) -> bool {
    run(program, args).is_some_and(|o| o.success())
}

fn task_exists() -> bool {
    ok("schtasks.exe", &["/query", "/tn", NAME])
}

/// The logon task. `schtasks`' own defaults would not start it on battery and
/// would end it after three days, so it is described in full. A second start
/// must run (`Parallel`): it tells the first to show itself, then ends.
fn task_xml(exe: &str, user: &str) -> String {
    let text = |t: &str| t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let (exe, user) = (text(exe), text(user));
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers><LogonTrigger><UserId>{user}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>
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
        let line = format!("\"{}\" --portable", exe.display());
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

/// `--setup-done <folder the setup was run from>`: run by the setup, as
/// administrator, once the files are in place. False if the task was not made.
pub fn setup_done(run_from: Option<&str>) -> bool {
    if !crate::elevated() || !installed() {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else { return false };
    // a copy that was force-closed cannot end its trace session
    crate::fps::stop();
    // the settings come along, once: a later install keeps the newer ones
    let settings = settings_for(&exe, &var("ProgramFiles"), &var("APPDATA"));
    if let Some(dir) = settings.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let portable = run_from.map(|d| Path::new(d).join("glassstat.exe")).unwrap_or_else(|| exe.clone());
    if !settings.exists()
        && let Some(source) = settings_source(&portable, &var("APPDATA"), |p| p.exists())
    {
        let _ = std::fs::copy(source, &settings);
    }
    remove_old();
    // the "Installed apps" entry of 0.6.1 and earlier: the setup has its own
    ok("reg.exe", &["delete", APPS, "/f"]);
    // a portable copy may have put itself in the startup list: it would start that copy
    ok("reg.exe", &["delete", RUN, "/v", NAME, "/f"]);
    let task = create_task(&exe);
    std::thread::sleep(Duration::from_millis(500));
    task && ok("schtasks.exe", &["/run", "/tn", NAME])
}

/// `--setup-remove`: run by the uninstaller before the files go.
pub fn setup_remove() {
    set_start_with_windows(false);
    crate::fps::stop();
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
    fn starting_it_again_reaches_the_running_strip() {
        assert!(task_xml("x", "y").contains("<MultipleInstancesPolicy>Parallel<"));
    }

    #[test]
    fn the_installed_copy_is_known_in_any_case() {
        assert!(same_path(Path::new(r"c:\program files\glassstat"), Path::new(r"C:\Program Files\GlassStat")));
        assert!(!same_path(Path::new(r"C:\x"), Path::new(r"C:\Program Files\GlassStat")));
    }

    #[test]
    fn a_hung_helper_is_killed_after_the_limit() {
        let mut c = Command::new(var("SystemRoot").join(r"System32\ping.exe"));
        c.args(["-n", "30", "127.0.0.1"]);
        let t = Instant::now();
        assert!(run_limited(c, Duration::from_millis(500)).is_none());
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_quick_helper_returns_its_status() {
        let mut c = Command::new(var("SystemRoot").join(r"System32\cmd.exe"));
        c.args(["/c", "exit 0"]);
        assert!(run_limited(c, Duration::from_secs(10)).is_some_and(|s| s.success()));
    }

    #[test]
    fn the_exe_needs_no_visual_c_runtime() {
        assert!(cfg!(target_feature = "crt-static"), "see .cargo/config.toml");
    }

    #[test]
    fn the_setup_knows_the_app() {
        let iss = include_str!("../installer/glassstat.iss");
        for line in [
            format!("#define AppName \"{NAME}\""),
            "#define MutexName \"Local\\glassstat-single\"".to_string(),
            "#define WindowClass \"GlassStatTray\"".to_string(),
            format!("#define WmQuit \"{}\"", crate::tray::QUIT),
        ] {
            assert!(iss.contains(&line), "{line}");
        }
        for part in ["--setup-done", "--setup-remove", "MB_DEFBUTTON2"] {
            assert!(iss.contains(part), "{part}");
        }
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
