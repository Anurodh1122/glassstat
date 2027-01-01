//! Disk, network, battery and uptime, all without admin rights.
use std::collections::HashMap;
use std::time::Instant;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Power::{
    CallNtPowerInformation, GetSystemPowerStatus, SYSTEM_BATTERY_STATE, SYSTEM_POWER_STATUS,
    SystemBatteryState,
};
use windows::core::PCWSTR;

/// Busiest disk's active share from `% Idle Time` instances.
pub fn disk_active(idle: &[(String, f64)]) -> Option<f64> {
    idle.iter()
        .filter(|(name, _)| name != "_Total")
        .map(|(_, v)| (100.0 - v).clamp(0.0, 100.0))
        .reduce(f64::max)
}

/// Degrees from a `STORAGE_TEMPERATURE_DATA_DESCRIPTOR`: the first sensor.
pub fn disk_temperature(reply: &[u8]) -> Option<f64> {
    let count = u16::from_le_bytes(reply.get(12..14)?.try_into().ok()?);
    let celsius = i16::from_le_bytes(reply.get(26..28)?.try_into().ok()?);
    (count > 0 && (1..120).contains(&celsius)).then(|| f64::from(celsius))
}

/// Hottest of the first four physical drives. Opened with no access rights:
/// only the property query is possible.
pub fn hottest_disk() -> Option<f64> {
    (0..4)
        .filter_map(|n| {
            let path: Vec<u16> =
                format!(r"\\.\PhysicalDrive{n}").encode_utf16().chain([0]).collect();
            unsafe {
                let h: HANDLE = CreateFileW(
                    PCWSTR(path.as_ptr()),
                    0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    None,
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    None,
                )
                .ok()?;
                // STORAGE_PROPERTY_QUERY { StorageDeviceTemperatureProperty, standard }
                let query: [u32; 3] = [52, 0, 0];
                let mut reply = [0u8; 256];
                let mut got = 0;
                let ok = DeviceIoControl(
                    h,
                    0x002D_1400, // IOCTL_STORAGE_QUERY_PROPERTY
                    Some(query.as_ptr().cast()),
                    12,
                    Some(reply.as_mut_ptr().cast()),
                    reply.len() as u32,
                    Some(&mut got),
                    None,
                );
                let _ = CloseHandle(h);
                ok.ok()?;
                disk_temperature(&reply[..got as usize])
            }
        })
        .reduce(f64::max)
}

/// Bytes (received, sent) so far, by adapter LUID.
type Counters = HashMap<u64, (u64, u64)>;

/// Bytes since `before`, over the adapters present both times: one that has
/// just come back would otherwise add everything it ever carried.
fn moved(before: &Counters, now: &Counters) -> (u64, u64) {
    now.iter()
        .filter_map(|(id, &(i, o))| before.get(id).map(|&(a, b)| (i.saturating_sub(a), o.saturating_sub(b))))
        .fold((0, 0), |(x, y), (i, o)| (x + i, y + o))
}

/// Bytes received and sent so far by physical network adapters that are up
/// (virtual ones such as VPNs would count the same traffic twice).
fn net_totals() -> Option<Counters> {
    unsafe {
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if GetIfTable2(&mut table).0 != 0 {
            return None;
        }
        let rows = std::slice::from_raw_parts(
            (*table).Table.as_ptr(),
            (*table).NumEntries as usize,
        );
        let total: Counters = rows
            .iter()
            // bit 0: HardwareInterface; OperStatus 1: up
            .filter(|r| r.InterfaceAndOperStatusFlags._bitfield & 1 != 0 && r.OperStatus.0 == 1)
            .map(|r| (r.InterfaceLuid.Value, (r.InOctets, r.OutOctets)))
            .collect();
        FreeMibTable(table.cast());
        Some(total)
    }
}

#[derive(Default)]
pub struct Net {
    last: Option<(Instant, Counters)>,
}

impl Net {
    /// (received, sent) bytes a second since the last call.
    pub fn rates(&mut self) -> Option<(f64, f64)> {
        let counters = net_totals()?;
        let now = Instant::now();
        let (then, before) = self.last.replace((now, counters))?;
        let secs = now.duration_since(then).as_secs_f64();
        let (i, o) = moved(&before, &self.last.as_ref()?.1);
        (secs > 0.0).then(|| (i as f64 / secs, o as f64 / secs))
    }
}

/// `GLASSSTAT_FAKE_BATTERY="<percent>,<watts>"`, to see the battery readings on
/// a machine that has none.
fn fake_battery(text: &str) -> Option<(f64, f64)> {
    let (percent, watts) = text.split_once(',')?;
    let percent: f64 = percent.trim().parse().ok()?;
    let watts: f64 = watts.trim().parse().ok()?;
    ((0.0..=100.0).contains(&percent) && watts.is_finite()).then_some((percent, watts))
}

/// (charge %, watts: positive charging, negative discharging); neither
/// without a battery.
pub fn battery() -> (Option<f64>, Option<f64>) {
    let fake = std::env::var("GLASSSTAT_FAKE_BATTERY").ok();
    if let Some((percent, watts)) = fake.as_deref().and_then(fake_battery) {
        return (Some(percent), Some(watts));
    }
    unsafe {
        let mut status = SYSTEM_POWER_STATUS::default();
        let percent = (GetSystemPowerStatus(&mut status).is_ok()
            // flag 128: no system battery
            && status.BatteryFlag & 128 == 0
            && status.BatteryLifePercent <= 100)
            .then(|| f64::from(status.BatteryLifePercent));
        let mut state = SYSTEM_BATTERY_STATE::default();
        let code = CallNtPowerInformation(
            SystemBatteryState,
            None,
            0,
            Some((&raw mut state).cast()),
            size_of::<SYSTEM_BATTERY_STATE>() as u32,
        );
        // 0x80000000: the rate is not known
        let watts = (code.0 == 0 && state.BatteryPresent != 0 && state.Rate != 0x8000_0000)
            .then(|| f64::from(state.Rate as i32) / 1000.0);
        (percent, watts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fake_battery_is_read_from_text() {
        assert_eq!(fake_battery("73,-18"), Some((73.0, -18.0)));
        assert_eq!(fake_battery(" 100 , 45.5 "), Some((100.0, 45.5)));
        for bad in ["", "73", "a,1", "101,0", "50,inf"] {
            assert_eq!(fake_battery(bad), None, "{bad}");
        }
    }

    #[test]
    fn an_adapter_that_comes_back_is_no_spike() {
        let before = Counters::from([(1, (100, 10))]);
        let now = Counters::from([(1, (150, 30)), (2, (9_000_000_000, 5_000_000))]);
        assert_eq!(moved(&before, &now), (50, 20));
    }

    #[test]
    fn busiest_disk_ignores_the_total() {
        let idle = [("_Total".into(), 0.0), ("0 C:".into(), 90.0), ("1 D:".into(), 40.0)];
        assert_eq!(disk_active(&idle), Some(60.0));
        assert_eq!(disk_active(&[]), None);
    }

    #[test]
    fn disk_temperature_reply_decodes() {
        let mut reply = [0u8; 40];
        reply[12] = 1;
        reply[26] = 41;
        assert_eq!(disk_temperature(&reply), Some(41.0));
        reply[12] = 0;
        assert_eq!(disk_temperature(&reply), None);
        assert_eq!(disk_temperature(&reply[..10]), None);
    }
}
