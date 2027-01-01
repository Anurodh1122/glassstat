//! A sensor that is opened again while it gives nothing: a failed start (a
//! driver not ready just after Windows starts) or a connection gone stale must
//! not hide the reading until the next restart.
use std::time::{Duration, Instant};

/// How long without a reading before the sensor is opened again.
const RETRY: Duration = Duration::from_secs(30);
/// The wait doubles while opening again does not help, up to this.
const SLOWEST: Duration = Duration::from_secs(600);

/// When to look again for something that was not there at the start (a card
/// switched off, a counter not ready): after 30 seconds, then less often.
pub struct Backoff {
    next: Instant,
    wait: Duration,
}

impl Backoff {
    pub fn new(now: Instant) -> Self {
        Self { next: now + RETRY, wait: RETRY }
    }
    pub fn due(&mut self, now: Instant) -> bool {
        let due = now >= self.next;
        if due {
            self.wait = (self.wait * 2).min(SLOWEST);
            self.next = now + self.wait;
        }
        due
    }
}

/// See the module.
pub struct Reopening<S, O, R> {
    /// What is being read, for the log.
    name: &'static str,
    open: O,
    read: R,
    sensor: Option<S>,
    /// When it was last opened, or last answered.
    good: Option<Instant>,
    wait: Duration,
    /// The failure last reported, so each is logged once.
    why: Option<String>,
}

impl<S, O, R, T> Reopening<S, O, R>
where
    O: FnMut() -> Result<S, String>,
    R: FnMut(&mut S) -> Result<T, String>,
{
    pub fn new(name: &'static str, open: O, read: R) -> Self {
        Self { name, open, read, sensor: None, good: None, wait: RETRY, why: None }
    }

    /// The reading, and a line for the log when something changed.
    pub fn read(&mut self, now: Instant) -> (Option<T>, Option<String>) {
        if let Some(Ok(v)) = self.sensor.as_mut().map(&mut self.read) {
            return self.answered(v, now);
        }
        // one missed read passes quietly
        if self.good.is_some_and(|t| now.duration_since(t) < self.wait) {
            return (None, None);
        }
        // close the old one before opening another
        self.sensor = None;
        self.good = Some(now);
        match (self.open)().and_then(|s| (self.read)(self.sensor.insert(s))) {
            Ok(v) => self.answered(v, now),
            Err(e) => {
                self.wait = if self.why.is_some() { (self.wait * 2).min(SLOWEST) } else { RETRY };
                let news = self.why.as_ref() != Some(&e);
                let line = news.then(|| format!("no {}: {e}", self.name));
                self.why = Some(e);
                (None, line)
            }
        }
    }

    fn answered(&mut self, v: T, now: Instant) -> (Option<T>, Option<String>) {
        (self.good, self.wait) = (Some(now), RETRY);
        (Some(v), self.why.take().map(|_| format!("{} is back", self.name)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_device_is_looked_for_less_and_less_often() {
        let t = Instant::now();
        let mut b = Backoff::new(t);
        let looks: Vec<u64> = (0..3000).filter(|&s| b.due(t + Duration::from_secs(s))).collect();
        assert_eq!(looks, [30, 90, 210, 450, 930, 1530, 2130, 2730]);
    }

    #[test]
    fn a_sensor_that_fails_is_opened_again() {
        use std::cell::Cell;
        let (opens, works) = (Cell::new(0), Cell::new(false));
        let mut s = Reopening::new(
            "CPU temperature",
            || {
                opens.set(opens.get() + 1);
                if works.get() { Ok(opens.get()) } else { Err("driver not ready".to_string()) }
            },
            |_| if works.get() { Ok(50.0) } else { Err("read failed".to_string()) },
        );
        let t = Instant::now();
        let at = |secs| t + Duration::from_secs(secs);
        // fails at the start: said once, not retried every second
        assert_eq!(s.read(at(0)), (None, Some("no CPU temperature: driver not ready".into())));
        assert_eq!(s.read(at(1)), (None, None));
        assert_eq!(opens.get(), 1);
        works.set(true);
        assert_eq!(s.read(at(30)), (Some(50.0), Some("CPU temperature is back".into())));
        // one miss is quiet; still silent after the wait, it is opened again
        works.set(false);
        assert_eq!(s.read(at(31)), (None, None));
        assert_eq!(opens.get(), 2);
        assert_eq!(s.read(at(60)), (None, Some("no CPU temperature: driver not ready".into())));
        assert_eq!(opens.get(), 3);
        // opening does not help: tried less and less often, and not said again
        for secs in 61..3600 {
            assert_eq!(s.read(at(secs)), (None, None));
        }
        assert!(opens.get() <= 13, "{} opens in an hour", opens.get());
        works.set(true);
        assert_eq!(s.read(at(4200)).0, Some(50.0));
    }
}
