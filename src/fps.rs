//! Frames a second of the window in front, from the Present events DXGI and
//! D3D9 report to Windows event tracing. Starting a trace needs administrator
//! rights (or the Performance Log Users group). Nothing is injected.
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use windows::Win32::System::Diagnostics::Etw::*;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
use windows::core::{GUID, PCWSTR, PWSTR, w};

const SESSION: PCWSTR = w!("glassstat-fps");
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
        *frames.get_or_insert_default().entry(header.ProcessId).or_default() += 1;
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
    x.p.LoggerNameOffset = std::mem::offset_of!(Properties, name) as u32;
    x
}

/// Ends the trace, ours or one a crash left behind: it outlives the process.
pub fn stop() {
    let mut x = properties();
    unsafe {
        let _ = ControlTraceW(
            CONTROLTRACE_HANDLE::default(),
            SESSION,
            &mut x.p,
            EVENT_TRACE_CONTROL_STOP,
        );
    }
}

pub struct Fps {
    since: Instant,
}

impl Fps {
    /// None without the rights to trace.
    pub fn start() -> Option<Self> {
        stop();
        let mut x = properties();
        let mut session = CONTROLTRACE_HANDLE::default();
        unsafe {
            if StartTraceW(&mut session, SESSION, &mut x.p).0 != 0 {
                return None;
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
        std::thread::spawn(|| unsafe {
            let mut name: Vec<u16> = "glassstat-fps\0".encode_utf16().collect();
            let mut log = EVENT_TRACE_LOGFILEW {
                LoggerName: PWSTR(name.as_mut_ptr()),
                ..Default::default()
            };
            log.Anonymous1.ProcessTraceMode =
                PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
            log.Anonymous2.EventRecordCallback = Some(event);
            let trace = OpenTraceW(&mut log);
            // returns when the session is stopped
            let _ = ProcessTrace(&[trace], None, None);
            let _ = CloseTrace(trace);
        });
        Some(Self { since: Instant::now() })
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

fn rate(frames: u32, seconds: f64) -> Option<f64> {
    (frames > 0 && seconds > 0.0).then(|| f64::from(frames) / seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_present_start_counts() {
        assert!(is_present(DXGI, 42) && is_present(D3D9, 1));
        assert!(!is_present(DXGI, 43) && !is_present(D3D9, 42));
        assert_eq!(rate(120, 2.0), Some(60.0));
        assert_eq!(rate(0, 1.0), None);
    }
}
