//! Frames a second of the window in front, from the Present events DXGI and
//! D3D9 report to Windows event tracing. Starting a trace needs administrator
//! rights (or the Performance Log Users group). Nothing is injected.
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;

use windows::Win32::System::Diagnostics::Etw::*;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
use windows::core::{GUID, PCWSTR, PWSTR};

/// A session is shared by name, and starting one ends the other: a test copy
/// (redirected settings) and `--report` have their own.
fn session_name(test: bool, report: bool) -> String {
    let test = if test { "-test" } else { "" };
    let report = if report { "-report" } else { "" };
    format!("glassstat-fps{test}{report}")
}

/// This process's session name, ending in a nul.
static SESSION: LazyLock<Vec<u16>> = LazyLock::new(|| {
    let test = std::env::var_os("GLASSSTAT_SETTINGS").is_some();
    let report = std::env::args_os().nth(1).is_some_and(|a| a == "--report");
    session_name(test, report).encode_utf16().chain([0]).collect()
});
const DXGI: GUID = GUID::from_u128(0xca11c036_0102_4a2d_a6ad_f03cfed5d3c9);
const D3D9: GUID = GUID::from_u128(0x783aca0a_790e_4d7f_8451_aa850511c6b9);

/// Presents seen since the last reading, by process.
static FRAMES: Mutex<Option<HashMap<u32, u32>>> = Mutex::new(None);

/// `Present_Start` of the two providers.
fn is_present(provider: GUID, id: u16) -> bool {
    (provider == DXGI && id == 42) || (provider == D3D9 && id == 1)
}

unsafe extern "system" fn event(record: *mut EVENT_RECORD) {
    let header = unsafe { &(*record).EventHeader };
    if is_present(header.ProviderId, header.EventDescriptor.Id)
        && let Ok(mut frames) = FRAMES.lock()
    {
        let n = frames.get_or_insert_default().entry(header.ProcessId).or_default();
        *n = n.saturating_add(1);
    }
}

/// The session's properties, with room for its name behind them.
#[repr(C)]
struct Properties {
    p: EVENT_TRACE_PROPERTIES,
    name: [u16; 64],
}

fn properties() -> Box<Properties> {
    let mut x: Box<Properties> = Box::new(unsafe { std::mem::zeroed() });
    x.p.Wnode.BufferSize = size_of::<Properties>() as u32;
    x.p.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
    x.p.Wnode.ClientContext = 1;
    x.p.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
    // small and bounded: a slow reader loses events instead of using memory
    x.p.BufferSize = 16;
    x.p.MinimumBuffers = 2;
    x.p.MaximumBuffers = 8;
    x.p.FlushTimer = 1;
    x.p.LoggerNameOffset = std::mem::offset_of!(Properties, name) as u32;
    x
}

/// Ends the trace, ours or one a crash left behind: it outlives the process.
pub fn stop() {
    let mut x = properties();
    unsafe {
        let _ = ControlTraceW(
            CONTROLTRACE_HANDLE::default(),
            PCWSTR(SESSION.as_ptr()),
            &mut x.p,
            EVENT_TRACE_CONTROL_STOP,
        );
    }
}

pub struct Fps {
    since: Instant,
    /// False once the trace thread has returned: stopped from outside.
    running: Arc<AtomicBool>,
}

impl Fps {
    /// Fails without the rights to trace.
    pub fn start() -> Result<Self, String> {
        stop();
        let mut x = properties();
        let mut session = CONTROLTRACE_HANDLE::default();
        unsafe {
            let status = StartTraceW(&mut session, PCWSTR(SESSION.as_ptr()), &mut x.p).0;
            if status != 0 {
                return Err(format!("the trace did not start: {status}"));
            }
            for provider in [DXGI, D3D9] {
                let _ = EnableTraceEx2(
                    session,
                    &provider,
                    EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
                    TRACE_LEVEL_INFORMATION as u8,
                    0,
                    0,
                    0,
                    None,
                );
            }
        }
        // the trace is opened on its own thread; if that fails the session is
        // ended now instead of running until the process dies
        let (told, opened) = std::sync::mpsc::channel();
        let running = Arc::new(AtomicBool::new(true));
        let ended = running.clone();
        std::thread::spawn(move || unsafe {
            let mut name: Vec<u16> = SESSION.clone();
            let mut log = EVENT_TRACE_LOGFILEW {
                LoggerName: PWSTR(name.as_mut_ptr()),
                ..Default::default()
            };
            log.Anonymous1.ProcessTraceMode =
                PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
            log.Anonymous2.EventRecordCallback = Some(event);
            let trace = OpenTraceW(&mut log);
            let ok = trace_opened(trace.Value);
            let _ = told.send(ok);
            if ok {
                // returns when the session is stopped
                let _ = ProcessTrace(&[trace], None, None);
                let _ = CloseTrace(trace);
            }
            ended.store(false, Ordering::SeqCst);
        });
        if !opened.recv_timeout(std::time::Duration::from_secs(5)).unwrap_or(false) {
            stop();
            return Err("the trace did not open".into());
        }
        Ok(Self { since: Instant::now(), running })
    }

    /// `rate`, or why there can be none any more.
    pub fn check(&mut self) -> Result<Option<f64>, String> {
        if !self.running.load(Ordering::SeqCst) {
            return Err("the trace was stopped".into());
        }
        Ok(self.read())
    }

    /// Rate of the foreground window's process since the last call; None when
    /// it presents nothing.
    pub fn read(&mut self) -> Option<f64> {
        let seconds = self.since.elapsed().as_secs_f64();
        self.since = Instant::now();
        let frames = FRAMES.lock().ok()?.take()?;
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
        rate(*frames.get(&pid)?, seconds)
    }
}

/// `OpenTrace` answers INVALID_PROCESSTRACE_HANDLE (all ones) on failure.
fn trace_opened(handle: u64) -> bool {
    handle != u64::MAX && handle != u64::from(u32::MAX)
}

impl Drop for Fps {
    fn drop(&mut self) {
        stop();
    }
}

fn rate(frames: u32, seconds: f64) -> Option<f64> {
    (frames > 0 && seconds > 0.0).then(|| f64::from(frames) / seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_and_report_copies_have_their_own_session() {
        assert_eq!(session_name(false, false), "glassstat-fps");
        assert_eq!(session_name(true, false), "glassstat-fps-test");
        assert_eq!(session_name(false, true), "glassstat-fps-report");
        // it fits behind the properties
        assert!(session_name(true, true).len() < 64);
    }

    #[test]
    fn only_present_start_counts() {
        assert!(is_present(DXGI, 42) && is_present(D3D9, 1));
        assert!(!is_present(DXGI, 43) && !is_present(D3D9, 42));
        assert_eq!(rate(120, 2.0), Some(60.0));
        assert_eq!(rate(0, 1.0), None);
    }

    #[test]
    fn a_trace_that_did_not_open_is_not_left_running() {
        assert!(!trace_opened(u64::MAX) && !trace_opened(u64::from(u32::MAX)));
        assert!(trace_opened(0x1234));
        // the session is bounded: a few small buffers, flushed every second
        let p = properties();
        assert!(p.p.MaximumBuffers <= 8 && p.p.FlushTimer == 1 && p.p.BufferSize == 16);
    }
}
