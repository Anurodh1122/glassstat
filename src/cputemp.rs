//! CPU temperature from the AMD sensor register through the PawnIO driver.
//! Needs administrator rights; without them there is simply no reading.
use std::ffi::c_void;

use windows::Win32::Foundation::{HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::core::{HSTRING, s, w};

/// The temperature register read here is AMD's.
pub fn amd_cpu() -> bool {
    let v = std::arch::x86_64::__cpuid(0);
    [v.ebx, v.edx, v.ecx].map(u32::to_le_bytes).concat() == b"AuthenticAMD"
}

/// Signed module from PawnIO.Modules; it only allows listed registers.
const MODULE: &[u8] = include_bytes!("../vendor/pawnio/AMDFamily17.bin");
/// `THM_TCON_CUR_TMP` on family 17h and later.
const TEMPERATURE: u64 = 0x0005_9800;

type Open = unsafe extern "system" fn(*mut *mut c_void) -> i32;
type Load = unsafe extern "system" fn(*mut c_void, *const u8, usize) -> i32;
type Execute = unsafe extern "system" fn(
    *mut c_void,
    *const u8,
    *const u64,
    usize,
    *mut u64,
    usize,
    *mut usize,
) -> i32;

pub struct CpuTemp {
    handle: *mut c_void,
    execute: Execute,
    /// Shared with other sensor tools so PCI accesses do not interleave.
    pci: HANDLE,
}

/// Tctl in degrees: bits 31..21 in eighths; bit 19 moves the range down 49.
pub fn decode(raw: u32) -> Option<f64> {
    let mut celsius = f64::from(raw >> 21) * 0.125;
    if raw & (1 << 19) != 0 {
        celsius -= 49.0;
    }
    (celsius > 0.0 && celsius < 125.0).then_some(celsius)
}

impl CpuTemp {
    /// None without PawnIO, without rights, or on an unsupported CPU.
    pub fn open() -> Option<Self> {
        // the installed library only, by full path
        let dll = std::env::var_os("ProgramFiles")
            .map(|p| std::path::PathBuf::from(p).join(r"PawnIO\PawnIOLib.dll"))?;
        unsafe {
            let library = LoadLibraryExW(
                &HSTRING::from(dll.as_os_str()),
                None,
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
            .ok()?;
            let open: Open = std::mem::transmute(GetProcAddress(library, s!("pawnio_open"))?);
            let load: Load = std::mem::transmute(GetProcAddress(library, s!("pawnio_load"))?);
            let execute: Execute =
                std::mem::transmute(GetProcAddress(library, s!("pawnio_execute"))?);
            let mut handle = std::ptr::null_mut();
            if open(&mut handle) < 0 || load(handle, MODULE.as_ptr(), MODULE.len()) < 0 {
                return None;
            }
            let pci = CreateMutexW(None, false, w!(r"Global\Access_PCI")).ok()?;
            Some(Self { handle, execute, pci })
        }
    }

    pub fn read(&self) -> Option<f64> {
        unsafe {
            let wait = WaitForSingleObject(self.pci, 20);
            if wait != WAIT_OBJECT_0 && wait != WAIT_ABANDONED {
                return None;
            }
            let (mut out, mut got) = (0u64, 0usize);
            let status = (self.execute)(
                self.handle,
                c"ioctl_read_smn".as_ptr().cast(),
                &TEMPERATURE,
                1,
                &mut out,
                1,
                &mut got,
            );
            let _ = ReleaseMutex(self.pci);
            (status >= 0 && got == 1).then_some(out as u32).and_then(decode)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_decodes_in_both_ranges() {
        assert_eq!(decode(440 << 21), Some(55.0));
        assert_eq!(decode((832 << 21) | (1 << 19)), Some(55.0));
        assert_eq!(decode(0), None);
    }
}
