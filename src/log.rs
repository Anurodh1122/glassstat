//! A small log beside the settings file: stalls always, stage timings on request
//! (`GLASSSTAT_TIMING`).
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Graphics::Dwm::DwmFlush;

/// Anything slower than this is worth a line.
const SLOW: Duration = Duration::from_millis(80);
const LIMIT: u64 = 256 * 1024;
const TICK: Duration = Duration::from_millis(250);
/// A slow compositor is reported no more often than this.
const QUIET: Duration = Duration::from_secs(60);

/// Per stage: times, total and longest.
static STAGES: Mutex<Vec<(&str, u32, Duration, Duration)>> = Mutex::new(Vec::new());

fn path() -> PathBuf {
    crate::settings_path().with_extension("log")
}

pub fn write(line: &str) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    write_to(&path(), &format!("{} {} {line}", stamp(now), std::process::id()));
}

/// Adds a line. A full log is kept as `.log.old`, replacing the one before.
fn write_to(path: &Path, line: &str) {
    if std::fs::metadata(path).is_ok_and(|m| m.len() > LIMIT) {
        let _ = std::fs::rename(path, path.with_extension("log.old"));
    }
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{line}");
    }
}

/// Date and time in UTC, from the time since 1970.
fn stamp(now: Duration) -> String {
    let (days, s) = (now.as_secs() / 86_400, now.as_secs() % 86_400);
    // days to a calendar date, with years taken to start in March
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year}-{month:02}-{day:02} {:02}:{:02}:{:02}.{:03}Z",
        s / 3600,
        s / 60 % 60,
        s % 60,
        now.subsec_millis()
    )
}

pub fn timing() -> bool {
    std::env::var_os("GLASSSTAT_TIMING").is_some()
}

/// Times a stage until dropped.
pub struct Stage(&'static str, Instant);

pub fn stage(name: &'static str) -> Stage {
    Stage(name, Instant::now())
}

impl Drop for Stage {
    fn drop(&mut self) {
        let took = self.1.elapsed();
        if took >= SLOW {
            write(&format!("slow {} {} ms", self.0, took.as_millis()));
        }
        if !timing() {
            return;
        }
        let Ok(mut all) = STAGES.lock() else { return };
        match all.iter_mut().find(|s| s.0 == self.0) {
            Some(s) => {
                s.1 += 1;
                s.2 += took;
                s.3 = s.3.max(took);
            }
            None => all.push((self.0, 1, took, took)),
        }
    }
}

/// One line for each stage since the last report, then forgotten.
fn report(seconds: f64) -> Vec<String> {
    let Ok(mut all) = STAGES.lock() else { return Vec::new() };
    all.drain(..)
        .map(|(name, n, total, longest)| {
            let ms = total.as_secs_f64() * 1e3;
            format!(
                "stage {name}: {:.0}/s, mean {:.2} ms, max {:.1} ms, {:.1} ms a second",
                f64::from(n) / seconds,
                ms / f64::from(n),
                longest.as_secs_f64() * 1e3,
                ms / seconds
            )
        })
        .collect()
}

/// Slow compositor waits not yet reported.
#[derive(Default)]
struct Slow {
    said: Option<Instant>,
    times: u32,
    worst: Duration,
}

impl Slow {
    /// Takes one tick's wait (zero if none was made). The first slow one is a
    /// line at once; later ones are counted into one line a minute.
    fn note(&mut self, took: Duration, now: Instant) -> Option<String> {
        if took >= SLOW {
            self.times += 1;
            self.worst = self.worst.max(took);
        }
        if self.times == 0 || self.said.is_some_and(|said| now.duration_since(said) < QUIET) {
            return None;
        }
        let ms = self.worst.as_millis();
        let line = match self.times {
            1 => format!("compositor took {ms} ms"),
            n => format!("compositor slow {n} times, worst {ms} ms"),
        };
        *self = Slow { said: Some(now), ..Slow::default() };
        Some(line)
    }
}

/// Each wait wakes this process and the compositor: every tick only while a
/// shown strip is being timed, else every five seconds.
fn flush_due(tick: u32, shown: bool, timing: bool) -> bool {
    (shown && timing) || tick.is_multiple_of(20)
}

/// Notices stalls of the whole system and of the desktop compositor, which the
/// strip's own stages cannot see.
pub fn watch() {
    std::thread::spawn(|| {
        let mut reported = Instant::now();
        let (mut slow, mut tick) = (Slow::default(), 0u32);
        loop {
            let slept = Instant::now();
            std::thread::sleep(TICK);
            let late = slept.elapsed().saturating_sub(TICK);
            if late >= SLOW {
                write(&format!("system stalled {} ms", late.as_millis()));
            }
            tick = tick.wrapping_add(1);
            let mut took = Duration::ZERO;
            if flush_due(tick, crate::tray::shown(), timing()) {
                let asked = Instant::now();
                let _ = unsafe { DwmFlush() };
                took = asked.elapsed();
            }
            if let Some(line) = slow.note(took, Instant::now()) {
                write(&line);
            }
            if timing() && reported.elapsed() >= Duration::from_secs(5) {
                for line in report(reported.elapsed().as_secs_f64()) {
                    write(&line);
                }
                reported = Instant::now();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_add_up_and_are_forgotten_once_reported() {
        if let Ok(mut all) = STAGES.lock() {
            all.push(("x", 4, Duration::from_millis(8), Duration::from_millis(5)));
        }
        let lines = report(2.0);
        assert_eq!(lines, ["stage x: 2/s, mean 2.00 ms, max 5.0 ms, 4.0 ms a second"]);
        assert!(report(2.0).is_empty());
    }

    #[test]
    fn a_full_log_is_kept_as_old_not_emptied() {
        let dir = std::env::temp_dir().join(format!("glassstat-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.log");
        std::fs::write(dir.join("settings.log.old"), "older").unwrap();
        std::fs::write(&path, format!("rare stall\n{}", "x".repeat(LIMIT as usize))).unwrap();
        write_to(&path, "next");
        let old = std::fs::read_to_string(dir.join("settings.log.old")).unwrap();
        let new = std::fs::read_to_string(&path).unwrap();
        write_to(&path, "after");
        let both = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(old.starts_with("rare stall"));
        assert_eq!(new, "next\n");
        assert_eq!(both, "next\nafter\n");
    }

    #[test]
    fn lines_carry_the_date() {
        assert_eq!(stamp(Duration::ZERO), "1970-01-01 00:00:00.000Z");
        // a leap day, and the last moment of a year
        assert_eq!(stamp(Duration::from_millis(951_827_696_007)), "2000-02-29 12:34:56.007Z");
        assert_eq!(stamp(Duration::from_secs(1_798_761_599)), "2026-12-31 23:59:59.000Z");
    }

    #[test]
    fn a_slow_compositor_is_counted_not_repeated() {
        let (mut slow, start) = (Slow::default(), Instant::now());
        let ms = Duration::from_millis;
        assert_eq!(slow.note(ms(10), start), None);
        assert_eq!(slow.note(ms(90), start).as_deref(), Some("compositor took 90 ms"));
        assert_eq!(slow.note(ms(300), start + ms(500)), None);
        assert_eq!(slow.note(ms(100), start + ms(1000)), None);
        // reported once the minute is over, even with nothing slow then
        let line = slow.note(Duration::ZERO, start + QUIET);
        assert_eq!(line.as_deref(), Some("compositor slow 2 times, worst 300 ms"));
        assert_eq!(slow.note(Duration::ZERO, start + QUIET * 3), None);
    }

    #[test]
    fn the_compositor_is_asked_seldom_unless_a_shown_strip_is_timed() {
        let asked = |shown, timing| (1..=40).filter(|&t| flush_due(t, shown, timing)).count();
        assert_eq!(asked(true, true), 40);
        assert_eq!(asked(true, false), 2);
        assert_eq!(asked(false, true), 2);
        assert_eq!(asked(false, false), 2);
    }
}
