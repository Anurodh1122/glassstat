//! Readings, all from a normal (non-admin) process.
use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Devices::Properties::DEVPKEY_Device_PowerData;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Performance::*;
use windows::Win32::System::Power::{CM_POWER_DATA, PowerDeviceD0};
use windows::Win32::System::SystemInformation::{
    GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::core::{PCSTR, PCWSTR, s, w};

use crate::cputemp::CpuTemp;
use crate::extra;
use crate::fps::Fps;

#[derive(Default, Clone, Debug)]
pub struct Readings {
    pub cpu_pct: Option<f64>,
    pub cpu_temp: Option<f64>,
    pub cpu_ghz: Option<f64>,
    pub cpu_watts: Option<f64>,
    pub mem_pct: Option<f64>,
    pub gpu_pct: Option<f64>,
    pub gpu_temp: Option<f64>,
    /// Dedicated GPU memory in use, percent.
    pub gpu_mem_pct: Option<f64>,
    pub gpu_ghz: Option<f64>,
    pub gpu_watts: Option<f64>,
    pub cpu_fan: Option<f64>,
    pub gpu_fan: Option<f64>,
    pub disk_read: Option<f64>,
    pub disk_write: Option<f64>,
    pub disk_active: Option<f64>,
    pub disk_temp: Option<f64>,
    pub net_down: Option<f64>,
    pub net_up: Option<f64>,
    pub battery_pct: Option<f64>,
    pub battery_watts: Option<f64>,
    pub uptime_secs: Option<f64>,
    pub fps: Option<f64>,
    /// No CPU temperature for want of administrator rights.
    pub temp_needs_admin: bool,
}

// ---- dGPU wake gating ----

/// After the last engine activity, how long NVML is still asked every time.
pub const LINGER: Duration = Duration::from_secs(3);
/// How often an adapter that is on but idle is still asked. Left alone that
/// long it can power down (the rule Argus uses).
pub const IDLE_READ_EVERY: Duration = Duration::from_secs(20);

#[derive(Debug, PartialEq, Eq)]
pub enum Access {
    /// Ask the driver.
    Read,
    /// On but idle: asking would keep it on, so the last readings stand.
    Keep,
    /// Powered down: asking would wake it.
    Asleep,
}

/// NVML calls wake a sleeping laptop dGPU and keep an idle one awake.
pub fn gpu_access(on: bool, since_work: Option<Duration>, since_read: Option<Duration>) -> Access {
    if !on {
        Access::Asleep
    } else if since_work.is_some_and(|d| d <= LINGER)
        || since_read.is_none_or(|d| d >= IDLE_READ_EVERY)
    {
        Access::Read
    } else {
        Access::Keep
    }
}

/// Busiest engine type of one adapter. Instances look like
/// `pid_1_luid_0x0_0xAB_phys_0_eng_0_engtype_3D`; processes add up per engine.
pub fn busiest_engine(items: &[(String, f64)], luid: &str) -> f64 {
    let mut sums: Vec<(&str, f64)> = Vec::new();
    for (name, v) in items {
        let low = name.to_ascii_lowercase();
        if !low.contains(luid) {
            continue;
        }
        let Some(at) = low.find("_phys_") else { continue };
        let key = &name[at..];
        match sums.iter_mut().find(|(k, _)| *k == key) {
            Some(s) => s.1 += v,
            None => sums.push((key, *v)),
        }
    }
    sums.iter().map(|s| s.1).fold(0.0, f64::max).min(100.0)
}

pub fn luid_tag(high: i32, low: u32) -> String {
    format!("luid_0x{:08x}_0x{:08x}", high as u32, low)
}

// ---- PDH ----

struct Pdh(PDH_HQUERY);

impl Pdh {
    fn new() -> Option<Self> {
        let mut q = PDH_HQUERY::default();
        (unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut q) } == 0).then_some(Self(q))
    }
    fn add(&self, path: &str) -> Option<PDH_HCOUNTER> {
        let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let mut c = PDH_HCOUNTER::default();
        (unsafe { PdhAddEnglishCounterW(self.0, PCWSTR(path.as_ptr()), 0, &mut c) } == 0)
            .then_some(c)
    }
    fn collect(&self) {
        unsafe { PdhCollectQueryData(self.0) };
    }
    fn value(c: Option<PDH_HCOUNTER>) -> Option<f64> {
        let mut v = PDH_FMT_COUNTERVALUE::default();
        let fmt = PDH_FMT(PDH_FMT_DOUBLE.0 | 0x8000); // NOCAP100
        let status = unsafe { PdhGetFormattedCounterValue(c?, fmt, None, &mut v) };
        (status == 0 && v.CStatus <= 1).then(|| unsafe { v.Anonymous.doubleValue })
    }
    fn array(c: Option<PDH_HCOUNTER>, buf: &mut Vec<u64>) -> Vec<(String, f64)> {
        let Some(c) = c else { return Vec::new() };
        let (mut size, mut count) = (0u32, 0u32);
        unsafe { PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut size, &mut count, None) };
        if size == 0 {
            return Vec::new();
        }
        buf.resize((size as usize).div_ceil(8), 0);
        let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        let status = unsafe {
            PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut size, &mut count, Some(items))
        };
        if status != 0 {
            return Vec::new();
        }
        unsafe { std::slice::from_raw_parts(items, count as usize) }
            .iter()
            .filter(|i| i.FmtValue.CStatus <= 1)
            .map(|i| unsafe {
                (i.szName.to_string().unwrap_or_default(), i.FmtValue.Anonymous.doubleValue)
            })
            .collect()
    }
}

// ---- NVML ----

type Dev = *mut c_void;
type Query = unsafe extern "C" fn(Dev, *mut u32) -> i32;
type Typed = unsafe extern "C" fn(Dev, u32, *mut u32) -> i32;

struct Nvml {
    dev: Dev,
    power: Query,
    temp: Typed,
    clock: Typed,
}

impl Nvml {
    fn load() -> Option<Self> {
        unsafe {
            let m = LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let get = |n: PCSTR| GetProcAddress(m, n);
            let init: unsafe extern "C" fn() -> i32 = std::mem::transmute(get(s!("nvmlInit_v2"))?);
            let by_index: unsafe extern "C" fn(u32, *mut Dev) -> i32 =
                std::mem::transmute(get(s!("nvmlDeviceGetHandleByIndex_v2"))?);
            let power: Query = std::mem::transmute(get(s!("nvmlDeviceGetPowerUsage"))?);
            let temp: Typed = std::mem::transmute(get(s!("nvmlDeviceGetTemperature"))?);
            let clock: Typed = std::mem::transmute(get(s!("nvmlDeviceGetClockInfo"))?);
            let mut dev = std::ptr::null_mut();
            (init() == 0 && by_index(0, &mut dev) == 0).then_some(Self { dev, power, temp, clock })
        }
    }
    fn read(&self, f: impl FnOnce(*mut u32) -> i32) -> Option<f64> {
        let mut v = 0;
        (f(&mut v) == 0).then_some(v as f64)
    }
    fn sample(&self, r: &mut Readings) {
        r.gpu_watts = self.read(|v| unsafe { (self.power)(self.dev, v) }).map(|mw| mw / 1000.0);
        r.gpu_temp = self.read(|v| unsafe { (self.temp)(self.dev, 0, v) });
        r.gpu_ghz = self.read(|v| unsafe { (self.clock)(self.dev, 0, v) }).map(|m| m / 1000.0);
    }
}

// ---- NVIDIA adapter identity and power state ----

/// (LUID tag, PCI device id, dedicated memory bytes) of the NVIDIA adapter.
fn find_nvidia() -> Option<(String, u32, u64)> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        (0..).map_while(|i| factory.EnumAdapters1(i).ok()).find_map(|a| {
            let d = a.GetDesc1().ok()?;
            (d.VendorId == 0x10DE).then(|| {
                let l = d.AdapterLuid;
                (luid_tag(l.HighPart, l.LowPart), d.DeviceId, d.DedicatedVideoMemory as u64)
            })
        })
    }
}

/// PnP instance id of the NVIDIA display device with this PCI device id.
fn find_devnode(device_id: u32) -> Option<Vec<u16>> {
    const DISPLAY: PCWSTR = w!("{4d36e968-e325-11ce-bfc1-08002be10318}");
    let flags = CM_GETIDLIST_FILTER_CLASS | CM_GETIDLIST_FILTER_PRESENT;
    unsafe {
        let mut len = 0;
        if CM_Get_Device_ID_List_SizeW(&mut len, DISPLAY, flags) != CR_SUCCESS {
            return None;
        }
        let mut list = vec![0u16; len as usize];
        if CM_Get_Device_ID_ListW(DISPLAY, &mut list, flags) != CR_SUCCESS {
            return None;
        }
        let want = format!("VEN_10DE&DEV_{device_id:04X}");
        list.split(|&c| c == 0)
            .find(|id| String::from_utf16_lossy(id).to_ascii_uppercase().contains(&want))
            .map(|id| id.iter().copied().chain([0]).collect())
    }
}

/// Reads the state PnP keeps; nothing is sent to the device.
fn is_on(id: &[u16]) -> bool {
    unsafe {
        let mut node = 0;
        if CM_Locate_DevNodeW(&mut node, PCWSTR(id.as_ptr()), CM_LOCATE_DEVNODE_NORMAL)
            != CR_SUCCESS
        {
            return false;
        }
        let mut data = CM_POWER_DATA::default();
        let mut size = size_of::<CM_POWER_DATA>() as u32;
        let mut kind = Default::default();
        CM_Get_DevNode_PropertyW(
            node,
            &DEVPKEY_Device_PowerData,
            &mut kind,
            Some((&raw mut data).cast()),
            &mut size,
            0,
        ) == CR_SUCCESS
            && data.PD_MostRecentPowerState == PowerDeviceD0
    }
}

// ---- ASUS fan speed ----

/// Whether the ASUS driver the fan speeds are read from answers here.
pub fn has_asus_fans() -> bool {
    Asus::open().is_some()
}

struct Asus(HANDLE);

impl Asus {
    fn open() -> Option<Self> {
        unsafe {
            CreateFileW(
                w!(r"\\.\ATKACPI"),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        .ok()
        .map(Self)
    }
    /// The read-only `DSTS` method. Never call `DEVS` (it writes).
    fn cpu_fan_rpm(&self) -> Option<f64> {
        self.fan(0x0011_0013)
    }
    fn gpu_fan_rpm(&self) -> Option<f64> {
        self.fan(0x0011_0014)
    }
    fn fan(&self, id: u32) -> Option<f64> {
        let mut input = [0u8; 16];
        input[..4].copy_from_slice(&0x5354_5344u32.to_le_bytes());
        input[4..8].copy_from_slice(&8u32.to_le_bytes());
        input[8..12].copy_from_slice(&id.to_le_bytes());
        let mut out = [0u8; 16];
        let mut got = 0;
        unsafe {
            DeviceIoControl(
                self.0,
                0x0022_240C,
                Some(input.as_ptr().cast()),
                16,
                Some(out.as_mut_ptr().cast()),
                16,
                Some(&mut got),
                None,
            )
        }
        .ok()?;
        fan_rpm(u32::from_le_bytes(out[..4].try_into().unwrap()))
    }
}

/// The reply is `0x10000 + rpm / 100`; anything else means unsupported.
pub fn fan_rpm(raw: u32) -> Option<f64> {
    let v = raw.checked_sub(0x1_0000)?;
    (v <= 120).then(|| f64::from(v) * 100.0)
}

// ---- Sampler ----

struct Gpu {
    luid: String,
    /// Dedicated memory, bytes.
    total: u64,
    node: Option<Vec<u16>>,
    nvml: Option<Nvml>,
    nvml_tried: bool,
    worked_at: Option<Instant>,
    read_at: Option<Instant>,
    /// Temperature, clock and power as last read.
    last: (Option<f64>, Option<f64>, Option<f64>),
}

pub struct Sampler {
    pdh: Pdh,
    util: Option<PDH_HCOUNTER>,
    freq: Option<PDH_HCOUNTER>,
    perf: Option<PDH_HCOUNTER>,
    power: Option<PDH_HCOUNTER>,
    temp: Option<PDH_HCOUNTER>,
    engines: Option<PDH_HCOUNTER>,
    memory: Option<PDH_HCOUNTER>,
    gpu: Option<Gpu>,
    asus: Option<Asus>,
    disk_read: Option<PDH_HCOUNTER>,
    disk_write: Option<PDH_HCOUNTER>,
    disk_idle: Option<PDH_HCOUNTER>,
    net: extra::Net,
    disk_temp: (Option<Instant>, Option<f64>),
    buf: Vec<u64>,
    die: Option<CpuTemp>,
    fps: Option<Fps>,
}

impl Sampler {
    /// `acpi_temp` reads the ACPI thermal zone; off by default, see README.
    pub fn new(acpi_temp: bool) -> Option<Self> {
        let pdh = Pdh::new()?;
        let cpu = r"\Processor Information(_Total)";
        let gpu = find_nvidia().map(|(luid, dev, memory)| Gpu {
            total: memory,
            luid,
            node: find_devnode(dev),
            nvml: None,
            nvml_tried: false,
            worked_at: None,
            read_at: None,
            last: (None, None, None),
        });
        let s = Self {
            util: pdh.add(&format!(r"{cpu}\% Processor Utility")),
            freq: pdh.add(&format!(r"{cpu}\Processor Frequency")),
            perf: pdh.add(&format!(r"{cpu}\% Processor Performance")),
            power: pdh.add(r"\Energy Meter(rapl_package0_pkg)\Power"),
            temp: acpi_temp
                .then(|| pdh.add(r"\Thermal Zone Information(\_TZ.THRM)\Temperature"))
                .flatten(),
            engines: gpu.as_ref().and_then(|_| pdh.add(r"\GPU Engine(*)\Utilization Percentage")),
            memory: gpu.as_ref().and_then(|_| pdh.add(r"\GPU Adapter Memory(*)\Dedicated Usage")),
            gpu,
            asus: Asus::open(),
            disk_read: pdh.add(r"\PhysicalDisk(_Total)\Disk Read Bytes/sec"),
            disk_write: pdh.add(r"\PhysicalDisk(_Total)\Disk Write Bytes/sec"),
            disk_idle: pdh.add(r"\PhysicalDisk(*)\% Idle Time"),
            net: extra::Net::default(),
            disk_temp: (None, None),
            buf: Vec::new(),
            // both need administrator rights
            die: CpuTemp::open(),
            fps: Fps::start(),
            pdh,
        };
        s.pdh.collect(); // rate counters need two samples
        Some(s)
    }

    pub fn sample(&mut self) -> Readings {
        let _time = crate::log::stage("sensors");
        self.pdh.collect();
        let mut r = Readings {
            cpu_pct: Pdh::value(self.util).map(|v| v.min(100.0)),
            cpu_ghz: Pdh::value(self.freq)
                .zip(Pdh::value(self.perf))
                .map(|(mhz, pct)| mhz * pct / 100_000.0),
            cpu_watts: Pdh::value(self.power).map(|mw| mw / 1000.0).filter(|w| *w > 0.0),
            cpu_temp: self
                .die
                .as_ref()
                .and_then(CpuTemp::read)
                .or_else(|| Pdh::value(self.temp).map(|k| k - 273.15)),
            fps: self.fps.as_mut().and_then(Fps::read),
            cpu_fan: self.asus.as_ref().and_then(Asus::cpu_fan_rpm),
            gpu_fan: self.asus.as_ref().and_then(Asus::gpu_fan_rpm),
            disk_read: Pdh::value(self.disk_read),
            disk_write: Pdh::value(self.disk_write),
            disk_active: extra::disk_active(&Pdh::array(self.disk_idle, &mut self.buf)),
            uptime_secs: Some(unsafe { GetTickCount64() } as f64 / 1000.0),
            ..Default::default()
        };
        // drives are asked rarely: temperatures move slowly
        if self.disk_temp.0.is_none_or(|t| t.elapsed() >= Duration::from_secs(30)) {
            self.disk_temp = (Some(Instant::now()), extra::hottest_disk());
        }
        r.disk_temp = self.disk_temp.1;
        (r.net_down, r.net_up) = self.net.rates().unzip();
        (r.battery_pct, r.battery_watts) = extra::battery();
        let mut m = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if unsafe { GlobalMemoryStatusEx(&mut m) }.is_ok() {
            r.mem_pct = Some(f64::from(m.dwMemoryLoad));
        }
        if let Some(g) = &mut self.gpu {
            let load = busiest_engine(&Pdh::array(self.engines, &mut self.buf), &g.luid);
            r.gpu_pct = Some(load);
            r.gpu_mem_pct = Pdh::array(self.memory, &mut self.buf)
                .iter()
                .find(|(n, _)| n.to_ascii_lowercase().contains(&g.luid))
                .filter(|_| g.total > 0)
                .map(|(_, bytes)| (bytes / g.total as f64 * 100.0).min(100.0));
            if load > 0.5 {
                g.worked_at = Some(Instant::now());
            }
            let on = g.node.as_deref().is_some_and(is_on);
            let since_work = g.worked_at.map(|t| t.elapsed());
            match gpu_access(on, since_work, g.read_at.map(|t| t.elapsed())) {
                Access::Read => {
                    if !g.nvml_tried {
                        g.nvml_tried = true;
                        g.nvml = Nvml::load();
                    }
                    if let Some(n) = &g.nvml {
                        n.sample(&mut r);
                        g.last = (r.gpu_temp, r.gpu_ghz, r.gpu_watts);
                        g.read_at = Some(Instant::now());
                    }
                }
                Access::Keep => (r.gpu_temp, r.gpu_ghz, r.gpu_watts) = g.last,
                Access::Asleep => {
                    (g.read_at, g.last) = (None, (None, None, None));
                }
            }
        }
        r.temp_needs_admin = r.cpu_temp.is_none() && !crate::elevated();
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_is_asked_when_busy_and_rarely_when_idle() {
        let sec = Duration::from_secs(1);
        assert_eq!(gpu_access(true, Some(sec), Some(sec)), Access::Read);
        assert_eq!(gpu_access(true, None, None), Access::Read);
        assert_eq!(gpu_access(true, Some(sec * 10), Some(sec * 5)), Access::Keep);
        assert_eq!(gpu_access(true, None, Some(sec * 20)), Access::Read);
        assert_eq!(gpu_access(false, Some(sec), None), Access::Asleep);
    }

    #[test]
    fn engines_add_per_engine_and_skip_other_adapters() {
        let a = luid_tag(0, 0xAB);
        let item = |p: u32, l: &str, e: u32, v: f64| {
            (format!("pid_{p}_{l}_phys_0_eng_{e}_engtype_3D"), v)
        };
        let items = [
            item(1, "luid_0x00000000_0x000000AB", 0, 20.0),
            item(2, &a, 0, 15.0),
            item(2, &a, 1, 30.0),
            item(3, "luid_0x00000000_0x000000CD", 0, 90.0),
        ];
        assert_eq!(busiest_engine(&items, &a), 35.0);
    }

    #[test]
    fn fan_reply_decodes() {
        assert_eq!(fan_rpm(0x1_0000 + 36), Some(3600.0));
        assert_eq!(fan_rpm(0), None);
        assert_eq!(fan_rpm(u32::MAX), None);
    }

    #[test]
    #[ignore = "wakes the NVIDIA GPU; run by hand"]
    fn nvml_reads_the_real_gpu() {
        let mut r = Readings::default();
        Nvml::load().expect("NVML").sample(&mut r);
        println!("{r:?}");
        assert!(r.gpu_temp.is_some() && r.gpu_watts.is_some() && r.gpu_ghz.is_some());
    }
}
