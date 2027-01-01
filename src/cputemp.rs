//! CPU temperature from the AMD sensor register through the PawnIO driver.
//! Needs administrator rights; without them there is simply no reading.
use std::ffi::c_void;

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::core::{HSTRING, s, w};

/// The temperature register read here is AMD's, family 17h (Zen) or later,
/// on real hardware (not in a virtual machine): nothing is sent to a driver for any other CPU.
pub fn amd_cpu() -> bool {
    supported()
}

pub fn supported() -> bool {
    use std::arch::x86_64::__cpuid;
    let v = __cpuid(0);
    let vendor: Vec<u8> = [v.ebx, v.edx, v.ecx].map(u32::to_le_bytes).concat();
    let one = __cpuid(1);
    let guest = one.ecx & (1 << 31) != 0 && {
        let hv = __cpuid(0x4000_0000);
        let name: Vec<u8> = [hv.ebx, hv.ecx, hv.edx].map(u32::to_le_bytes).concat();
        virtual_machine(&name, hv.eax, || __cpuid(0x4000_0003).ebx)
    };
    cpu_ok(&vendor, one.eax, guest)
}

/// With a hypervisor present: Windows itself runs on Hyper-V when Sandbox or
/// virtualisation security is on, and still has the real CPU. Only that root
/// partition may manage CPUs (bit 12 of leaf 3's EBX).
fn virtual_machine(name: &[u8], last_leaf: u32, privileges: impl FnOnce() -> u32) -> bool {
    !(name == b"Microsoft Hv" && last_leaf >= 0x4000_0003 && privileges() & (1 << 12) != 0)
}

/// `leaf1_eax` is CPUID 1's signature.
pub fn cpu_ok(vendor: &[u8], leaf1_eax: u32, guest: bool) -> bool {
    let base = (leaf1_eax >> 8) & 0xF;
    let family = if base == 0xF { base + ((leaf1_eax >> 20) & 0xFF) } else { base };
    vendor == b"AuthenticAMD" && family >= 0x17 && !guest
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

type Close = unsafe extern "system" fn(*mut c_void) -> i32;

/// How far above the die some parts report Tctl (the table in Linux's k10temp).
fn tctl_offset(brand: &str) -> f64 {
    [
        ("AMD Ryzen 5 1600X", 20.0),
        ("AMD Ryzen 7 1700X", 20.0),
        ("AMD Ryzen 7 1800X", 20.0),
        ("AMD Ryzen 7 2700X", 10.0),
        ("AMD Ryzen Threadripper 19", 27.0),
        ("AMD Ryzen Threadripper 29", 27.0),
    ]
    .iter()
    .find(|(name, _)| brand.contains(name))
    .map_or(0.0, |p| p.1)
}

/// The CPU's name as CPUID gives it.
fn brand() -> String {
    use std::arch::x86_64::__cpuid;
    if __cpuid(0x8000_0000).eax < 0x8000_0004 {
        return String::new();
    }
    let bytes: Vec<u8> = (0x8000_0002..=0x8000_0004)
        .flat_map(|leaf| {
            let r = __cpuid(leaf);
            [r.eax, r.ebx, r.ecx, r.edx].map(u32::to_le_bytes).concat()
        })
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

pub struct CpuTemp {
    handle: *mut c_void,
    execute: Execute,
    close: Close,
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
    /// Fails without PawnIO or without rights; the reason goes to the log.
    pub fn open() -> Result<Self, String> {
        // the installed library only, by full path
        let dll = std::env::var_os("ProgramFiles")
            .map(|p| std::path::PathBuf::from(p).join(r"PawnIO\PawnIOLib.dll"))
            .ok_or("no Program Files folder")?;
        unsafe {
            let library = LoadLibraryExW(
                &HSTRING::from(dll.as_os_str()),
                None,
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
            .map_err(|e| format!("PawnIO library did not load: {e}"))?;
            let missing = "PawnIO library is missing a function";
            let open: Open = std::mem::transmute(GetProcAddress(library, s!("pawnio_open")).ok_or(missing)?);
            let load: Load = std::mem::transmute(GetProcAddress(library, s!("pawnio_load")).ok_or(missing)?);
            let execute: Execute =
                std::mem::transmute(GetProcAddress(library, s!("pawnio_execute")).ok_or(missing)?);
            let close: Close = std::mem::transmute(GetProcAddress(library, s!("pawnio_close")).ok_or(missing)?);
            let pci = CreateMutexW(None, false, w!(r"Global\Access_PCI"))
                .map_err(|e| format!("PCI lock not opened: {e}"))?;
            // from here `drop` closes whatever was opened
            let sensor = Self { handle: std::ptr::null_mut(), execute, close, pci };
            let mut sensor = sensor;
            let status = open(&mut sensor.handle);
            if status < 0 {
                return Err(format!("PawnIO did not open: 0x{status:08X}"));
            }
            let status = load(sensor.handle, MODULE.as_ptr(), MODULE.len());
            if status < 0 {
                return Err(format!("PawnIO module did not load: 0x{status:08X}"));
            }
            Ok(sensor)
        }
    }

    pub fn read(&self) -> Result<f64, String> {
        unsafe {
            let wait = WaitForSingleObject(self.pci, 20);
            if wait != WAIT_OBJECT_0 && wait != WAIT_ABANDONED {
                return Err("PCI lock held by another program".into());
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
            if status < 0 || got != 1 {
                return Err(format!("sensor read failed: 0x{status:08X}"));
            }
            decode(out as u32)
                .map(|tctl| tctl - tctl_offset(&brand()))
                .ok_or_else(|| "sensor value out of range".into())
        }
    }
}

impl Drop for CpuTemp {
    fn drop(&mut self) {
        unsafe {
            if !self.handle.is_null() {
                (self.close)(self.handle);
            }
            let _ = CloseHandle(self.pci);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_amd_zen_on_real_hardware_gets_the_driver() {
        let amd = b"AuthenticAMD";
        let zen2 = 0x0087_0F10; // family 0xF + ext 0x8 = 0x17
        assert!(cpu_ok(amd, zen2, false));
        assert!(!cpu_ok(amd, zen2, true), "virtual machine");
        assert!(!cpu_ok(b"GenuineIntel", zen2, false), "Intel");
        assert!(!cpu_ok(amd, 0x0060_0F20, false), "family 15h");
        assert!(!cpu_ok(amd, 0x0000_0670, false), "family 6");
    }

    #[test]
    fn windows_on_its_own_hypervisor_is_not_a_virtual_machine() {
        let hv = b"Microsoft Hv";
        // values read from a Ryzen 4800H with virtualisation security on
        assert!(!virtual_machine(hv, 0x4000_000C, || 0x002B_B9FF));
        assert!(virtual_machine(hv, 0x4000_000C, || 0), "a Hyper-V guest");
        assert!(virtual_machine(b"VMwareVMware", 0x4000_0010, || u32::MAX));
        assert!(virtual_machine(hv, 0x4000_0001, || u32::MAX), "no leaf 3");
    }

    #[test]
    fn x_parts_have_their_tctl_offset_taken_off() {
        for (brand, off) in [
            ("AMD Ryzen 5 1600X Six-Core Processor", 20.0),
            ("AMD Ryzen 7 1700X Eight-Core Processor", 20.0),
            ("AMD Ryzen 7 1800X Eight-Core Processor", 20.0),
            ("AMD Ryzen 7 2700X Eight-Core Processor", 10.0),
            ("AMD Ryzen Threadripper 1950X 16-Core Processor", 27.0),
            ("AMD Ryzen Threadripper 2990WX 32-Core Processor", 27.0),
            ("AMD Ryzen 7 1700 Eight-Core Processor", 0.0),
            ("AMD Ryzen 7 4800H with Radeon Graphics", 0.0),
            ("AMD Ryzen Threadripper 3970X 32-Core Processor", 0.0),
        ] {
            assert_eq!(tctl_offset(brand), off, "{brand}");
        }
    }

    #[test]
    fn register_decodes_in_both_ranges() {
        assert_eq!(decode(440 << 21), Some(55.0));
        assert_eq!(decode((832 << 21) | (1 << 19)), Some(55.0));
        assert_eq!(decode(0), None);
    }
}
