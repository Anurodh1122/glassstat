//! What the setup program (`installer/glassstat.iss`) leaves to the app: it
//! puts the exe in Program Files, where ordinary programs cannot replace it,
//! and `--setup-done` makes the logon task that starts it there with full
//! rights, so Windows asks for approval only once.
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows::Win32::System::SystemInformation::{GetSystemDirectoryW, GetWindowsDirectoryW};
use windows::Win32::UI::Shell::{CSIDL_APPDATA, CSIDL_COMMON_APPDATA, CSIDL_PROGRAM_FILES, SHGetFolderPathW};

const NAME: &str = "GlassStat";
/// What it was called up to 0.5: an install of it is replaced.
const OLD: &str = "win-stats";
const RUN: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const APPS: &str = r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\GlassStat";
const NO_WINDOW: u32 = 0x0800_0000;

fn var(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).unwrap_or_default())
}

// The folders below are asked of Windows, never read from `ProgramFiles`,
// `SystemRoot` and the like: the elevated copy would believe whatever any
// program of the user had put there.

fn wide_path(buffer: &[u16]) -> PathBuf {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(0);
    PathBuf::from(String::from_utf16_lossy(&buffer[..end]))
}

/// Empty if Windows will not say.
fn known(csidl: u32) -> PathBuf {
    let mut buffer = [0u16; 260];
    match unsafe { SHGetFolderPathW(None, csidl as i32, None, 0, &mut buffer) } {
        Ok(()) => wide_path(&buffer),
        Err(_) => PathBuf::new(),
    }
}

pub fn program_files() -> PathBuf {
    known(CSIDL_PROGRAM_FILES)
}

pub fn windows_folder() -> PathBuf {
    let mut buffer = [0u16; 260];
    unsafe { GetWindowsDirectoryW(Some(&mut buffer)) };
    wide_path(&buffer)
}

fn system_folder() -> PathBuf {
    let mut buffer = [0u16; 260];
    unsafe { GetSystemDirectoryW(Some(&mut buffer)) };
    wide_path(&buffer)
}

fn folder() -> PathBuf {
    program_files().join(NAME)
}

fn shortcut() -> PathBuf {
    known(CSIDL_COMMON_APPDATA).join(r"Microsoft\Windows\Start Menu\Programs\GlassStat.lnk")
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
    settings_for(&exe, &program_files(), &known(CSIDL_APPDATA))
}

pub fn installed() -> bool {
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
    let child = command
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    wait_limited(child, limit)
}

fn wait_limited(mut child: std::process::Child, limit: Duration) -> Option<std::process::ExitStatus> {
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
    let mut command = Command::new(system_folder().join(program));
    command.args(args);
    run_limited(command, LIMIT)
}

fn ok(program: &str, args: &[&str]) -> bool {
    run(program, args).is_some_and(|o| o.success())
}

/// The logon task as XML; None if there is none, Err if that cannot be told.
fn task_query() -> Result<Option<Vec<u8>>, ()> {
    let mut child = Command::new(system_folder().join("schtasks.exe"))
        .args(["/query", "/tn", NAME, "/xml"])
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ())?;
    // read while waiting: a full pipe would stall it
    let mut out = child.stdout.take().ok_or(())?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut out, &mut bytes).map(|_| bytes)
    });
    // no answer in time is not "no task"
    if !wait_limited(child, LIMIT).ok_or(())?.success() {
        return Ok(None);
    }
    reader.join().map_err(|_| ())?.map(Some).map_err(|_| ())
}

/// Whether that XML starts the task at sign-in, in one byte a letter or two.
fn has_logon_trigger(xml: &[u8]) -> bool {
    let text: Vec<u8> = xml.iter().copied().filter(|&b| b != 0).collect();
    String::from_utf8_lossy(&text).contains("<LogonTrigger")
}

/// The task that starts the installed copy with full rights: at sign-in only
/// if `at_logon`, else only when a normal launch runs it. `schtasks`' own defaults would not start it on battery and
/// would end it after three days, so it is described in full. A second start
/// must run (`Parallel`): it tells the first to show itself, then ends.
fn task_xml(exe: &str, user: &str, at_logon: bool) -> String {
    let text = |t: &str| t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let (exe, user) = (text(exe), text(user));
    let trigger = if at_logon { format!("<LogonTrigger><UserId>{user}</UserId></LogonTrigger>") } else { String::new() };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers>{trigger}</Triggers>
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

fn create_task(exe: &Path, at_logon: bool) -> bool {
    let user = format!("{}\\{}", var("USERDOMAIN").display(), var("USERNAME").display());
    // beside the program: nothing without admin rights can change it there
    let Some(dir) = exe.parent() else { return false };
    let file = dir.join("task.xml");
    let mut bytes = vec![0xff, 0xfe];
    bytes.extend(task_xml(&exe.to_string_lossy(), &user, at_logon).encode_utf16().flat_map(u16::to_le_bytes));
    if std::fs::write(&file, bytes).is_err() {
        return false;
    }
    let made = ok("schtasks.exe", &["/create", "/tn", NAME, "/xml", &file.to_string_lossy(), "/f"]);
    let _ = std::fs::remove_file(&file);
    made
}

/// Whether Windows starts the strip at sign-in.
pub fn starts_with_windows() -> bool {
    task_query().ok().flatten().is_some_and(|x| has_logon_trigger(&x)) || ok("reg.exe", &["query", RUN, "/v", NAME])
}

/// What "Start with Windows" changes: the task's sign-in trigger, and the
/// entry in the user's own startup list. None leaves it alone. The task is
/// kept either way: a normal launch gets its rights through it.
fn startup_change(on: bool, installed: bool, elevated: bool, task: bool) -> (Option<bool>, Option<bool>) {
    match (installed, on) {
        // without rights the task cannot be changed: its own entry then
        (true, true) => if elevated { (Some(true), None) } else { (None, Some(true)) },
        (true, false) => (elevated.then_some(false), Some(false)),
        (false, true) => (None, Some(true)),
        (false, false) => ((elevated && task).then_some(false), Some(false)),
    }
}

/// Turns that on or off. The installed copy uses the task, which only admin
/// rights can change; a portable one the user's own startup list.
pub fn set_start_with_windows(on: bool) {
    let Ok(exe) = std::env::current_exe() else { return };
    let (installed, elevated) = (installed(), crate::elevated());
    let task = !installed && elevated && task_query().ok().flatten().is_some();
    let (at_logon, entry) = startup_change(on, installed, elevated, task);
    if let Some(at_logon) = at_logon {
        // a portable copy leaves the task pointing at the installed one
        let target = if installed { exe.clone() } else { folder().join("glassstat.exe") };
        create_task(&target, at_logon);
    }
    match entry {
        Some(true) => {
            let line = format!("\"{}\" --portable", exe.display());
            ok("reg.exe", &["add", RUN, "/v", NAME, "/d", &line, "/f"]);
        }
        Some(false) => {
            ok("reg.exe", &["delete", RUN, "/v", NAME, "/f"]);
        }
        None => {}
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
    let _ = std::fs::remove_dir_all(program_files().join(OLD));
}

/// Whether the task a setup makes starts at sign-in: as the one there does.
/// Without one, a new install does; an upgrade only if the startup list had it
/// (before 0.6.4 unticking deleted the task).
fn keeps_choice(task: Result<Option<bool>, ()>, upgrade: bool, entry: bool) -> bool {
    task.map_or(true, |t| t.unwrap_or(!upgrade || entry))
}

/// `--setup-done <folder the setup was run from> [--upgrade]`: run by the setup, as
/// administrator, once the files are in place. False if the task was not made.
pub fn setup_done(run_from: Option<&str>, upgrade: bool) -> bool {
    if !crate::elevated() || !installed() {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else { return false };
    // a copy that was force-closed cannot end its trace session
    crate::fps::stop();
    // the settings come along, once: a later install keeps the newer ones
    let settings = settings_for(&exe, &program_files(), &known(CSIDL_APPDATA));
    if let Some(dir) = settings.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let portable = run_from.map(|d| Path::new(d).join("glassstat.exe")).unwrap_or_else(|| exe.clone());
    if !settings.exists()
        && let Some(source) = settings_source(&portable, &known(CSIDL_APPDATA), |p| p.exists())
    {
        let _ = std::fs::copy(source, &settings);
    }
    // read before anything below takes the old choice away
    let at_logon = keeps_choice(
        task_query().map(|t| t.map(|x| has_logon_trigger(&x))),
        upgrade,
        ok("reg.exe", &["query", RUN, "/v", NAME]),
    );
    remove_old();
    // the "Installed apps" entry of 0.6.1 and earlier: the setup has its own
    ok("reg.exe", &["delete", APPS, "/f"]);
    // a portable copy may have put itself in the startup list: it would start that copy
    ok("reg.exe", &["delete", RUN, "/v", NAME, "/f"]);
    let task = create_task(&exe, at_logon);
    std::thread::sleep(Duration::from_millis(500));
    task && ok("schtasks.exe", &["/run", "/tn", NAME])
}

/// `--setup-remove`: run by the uninstaller before the files go.
pub fn setup_remove() {
    ok("reg.exe", &["delete", RUN, "/v", NAME, "/f"]);
    ok("schtasks.exe", &["/delete", "/tn", NAME, "/f"]);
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
        assert!(task_xml("x", "y", true).contains("<MultipleInstancesPolicy>Parallel<"));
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
    fn without_autostart_the_task_keeps_full_rights_and_has_no_trigger() {
        let xml = task_xml("x", "y", false);
        assert!(!xml.contains("LogonTrigger"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(!has_logon_trigger(xml.as_bytes()));
        let on = task_xml("x", "y", true);
        assert!(has_logon_trigger(on.as_bytes()));
        assert!(has_logon_trigger(&on.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>()));
    }

    #[test]
    fn unticking_keeps_the_task_and_an_installed_copy_gets_no_run_entry() {
        // (on, installed, elevated, task there) -> (task trigger, Run entry)
        assert_eq!(startup_change(false, true, true, true), (Some(false), Some(false)));
        assert_eq!(startup_change(true, true, true, true), (Some(true), None));
        assert_eq!(startup_change(true, true, false, true), (None, Some(true)));
        assert_eq!(startup_change(false, true, false, true), (None, Some(false)));
        assert_eq!(startup_change(true, false, false, false), (None, Some(true)));
        assert_eq!(startup_change(false, false, true, true), (Some(false), Some(false)));
        assert_eq!(startup_change(false, false, true, false), (None, Some(false)));
    }

    #[test]
    fn an_upgrade_keeps_the_autostart_choice() {
        assert!(keeps_choice(Ok(None), false, false));
        assert!(keeps_choice(Err(()), true, false), "a slow schtasks");
        assert!(keeps_choice(Ok(Some(true)), true, false));
        assert!(!keeps_choice(Ok(Some(false)), true, false));
        assert!(!keeps_choice(Ok(None), true, false));
        assert!(keeps_choice(Ok(None), true, true));
        let iss = include_str!("../installer/glassstat.iss");
        assert!(iss.contains("--upgrade"));
        // `"D:\"` would swallow what follows it
        assert!(iss.contains("AddBackslash(ExpandConstant('{src}')) + '.\"'"));
    }

    #[test]
    fn system_folders_do_not_come_from_the_environment() {
        const NAME: &str = "install::tests::system_folders_do_not_come_from_the_environment";
        const BAD: &str = r"X:\planted";
        if std::env::var_os("GS_PLANTED").is_some() {
            for found in [program_files(), windows_folder(), system_folder(), known(CSIDL_COMMON_APPDATA), shortcut(), folder(), settings_path()] {
                assert!(!found.as_os_str().is_empty() && !found.starts_with(BAD), "{found:?}");
            }
            return;
        }
        // a copy of this test with every such variable planted
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", NAME]).env("GS_PLANTED", "1");
        for name in ["ProgramFiles", "ProgramData", "SystemRoot", "windir"] {
            c.env(name, BAD);
        }
        let out = c.output().unwrap();
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"), "{out:?}");
        for file in [include_str!("cputemp.rs"), include_str!("pane.rs")] {
            assert!(!file.contains(r#"var_os("ProgramFiles")"#) && !file.contains(r#"var_os("windir")"#));
        }
    }

    #[test]
    fn the_logon_task_has_full_rights_and_no_limits() {
        let xml = task_xml(r"C:\Program Files\GlassStat\glassstat.exe", r"PC\a&b", true);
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
