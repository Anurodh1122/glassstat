//! A small log beside the settings file: stalls always, stage timings on request
//! (`GLASSSTAT_TIMING`).
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Graphics::Dwm::DwmFlush;

/// Anything slower than this is worth a line.
const SLOW: Duration = Duration::from_millis(80);
const LIMIT: u64 = 256 * 1024;

/// Per stage: times, total and longest.
static STAGES: Mutex<Vec<(&str, u32, Duration, Duration)>> = Mutex::new(Vec::new());

fn path() -> PathBuf {
    crate::settings_path().with_extension("log")
}

pub fn write(line: &str) {
    let path = path();
    // start again rather than grow without end
    let full = std::fs::metadata(&path).is_ok_and(|m| m.len() > LIMIT);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(!full)
        .write(true)
        .truncate(full)
        .open(path);
    if let Ok(mut file) = file {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let (s, ms) = (now.as_secs() % 86_400, now.subsec_millis());
        let pid = std::process::id();
        let _ = writeln!(
            file,
            "{:02}:{:02}:{:02}.{ms:03}Z {pid} {line}",
            s / 3600,
            s / 60 % 60,
            s % 60
        );
    }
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

/// Notices stalls of the whole system and of the desktop compositor, which the
/// strip's own stages cannot see.
pub fn watch() {
    std::thread::spawn(|| {
        let mut reported = Instant::now();
        loop {
            let slept = Instant::now();
            std::thread::sleep(Duration::from_millis(250));
            let late = slept.elapsed().saturating_sub(Duration::from_millis(250));
            if late >= SLOW {
                write(&format!("system stalled {} ms", late.as_millis()));
            }
            let asked = Instant::now();
            let _ = unsafe { DwmFlush() };
            if asked.elapsed() >= SLOW {
                write(&format!("compositor took {} ms", asked.elapsed().as_millis()));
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
}
