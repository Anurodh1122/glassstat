//! Readings, all from a normal (non-admin) process.
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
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
use crate::reopen::{Backoff, Reopening};
use crate::extra;
use crate::fps::Fps;
use crate::strip::{self, Settings};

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

// ---- What is read ----

/// Set while the strip is on, whatever is ticked.
const ON: u32 = 1 << 31;

/// What the settings ask for: a bit for each reading on show, none when off.
pub fn wanted(s: &Settings) -> u32 {
    if !s.on {
        return 0;
    }
    let shown = strip::shown(s);
    let bit = |(i, m): (usize, &strip::Metric)| {
        if shown.iter().any(|x| x.key == m.key) { 1 << i } else { 0 }
    };
    strip::METRICS.iter().enumerate().map(bit).fold(ON, |a, b| a | b)
}

/// Everything until the strip says otherwise (`--report`).
static WANTED: AtomicU32 = AtomicU32::new(u32::MAX);

/// Called whenever the settings change.
pub fn want(s: &Settings) {
    WANTED.store(wanted(s), Ordering::SeqCst);
}

/// Nothing is wanted while nobody can see the strip.
fn effective(mask: u32, away: bool) -> u32 {
    if away { 0 } else { mask }
}

/// The sources behind a `wanted` mask.
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub struct Needs {
    load: bool,
    temp: bool,
    clock: bool,
    power: bool,
    cpu_fan: bool,
    gpu_load: bool,
    nvml: bool,
    vram: bool,
    gpu_fan: bool,
    disk_io: bool,
    disk_active: bool,
    disk_temp: bool,
    net: bool,
    battery: bool,
    fps: bool,
}

impl Needs {
    pub fn of(mask: u32) -> Self {
        let has = |key: &str| {
            strip::METRICS.iter().position(|m| m.key == key).is_some_and(|i| mask & (1 << i) != 0)
        };
        Self {
            load: has("cpu"),
            temp: has("cpuTemperature"),
            clock: has("cpuClock"),
            power: has("cpuPower"),
            cpu_fan: has("cpuFan"),
            gpu_load: has("gpu"),
            nvml: has("gpuTemperature") || has("gpuClock") || has("gpuPower"),
            vram: has("gpuMemory"),
            gpu_fan: has("gpuFan"),
            disk_io: has("disk"),
            disk_active: has("diskActive"),
            disk_temp: has("diskTemperature"),
            net: has("network"),
            battery: has("battery") || has("batteryPower"),
            fps: has("fps"),
        }
    }
    /// The card is looked at: its load also says when NVML may be asked.
    fn gpu(&self) -> bool {
        self.gpu_load || self.nvml || self.vram
    }
}

/// A source exists only while it is wanted; dropping it closes what it opened.
fn keep<T>(slot: &mut Option<T>, wanted: bool, make: impl FnOnce() -> T) -> Option<&mut T> {
    if !wanted {
        *slot = None;
    } else if slot.is_none() {
        *slot = Some(make());
    }
    slot.as_mut()
}

/// How often the card is looked for again.
const RELOOK: Duration = Duration::from_secs(30);

/// Whether to look for the NVIDIA card: there is none, or its memory counter
/// is gone (a driver change gives it a new LUID).
fn needs_probe(luid: Option<&str>, memory: &[(String, f64)], since: Duration) -> bool {
    since >= RELOOK
        && luid.is_none_or(|luid| {
            !memory.is_empty()
                && !memory.iter().any(|(n, _)| n.to_ascii_lowercase().contains(luid))
        })
}

/// How long one reading may wait for its sources, all together.
const SETTLE: Duration = Duration::from_millis(100);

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
    shutdown: unsafe extern "C" fn() -> i32,
}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe { (self.shutdown)() };
    }
}

impl Nvml {
    fn load() -> Result<Self, String> {
        unsafe {
            let m = LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                .map_err(|e| format!("nvml.dll did not load: {e}"))?;
            let get = |n: PCSTR| GetProcAddress(m, n).ok_or("nvml.dll is missing a function");
            let init: unsafe extern "C" fn() -> i32 = std::mem::transmute(get(s!("nvmlInit_v2"))?);
            let by_index: unsafe extern "C" fn(u32, *mut Dev) -> i32 =
                std::mem::transmute(get(s!("nvmlDeviceGetHandleByIndex_v2"))?);
            let power: Query = std::mem::transmute(get(s!("nvmlDeviceGetPowerUsage"))?);
            let temp: Typed = std::mem::transmute(get(s!("nvmlDeviceGetTemperature"))?);
            let clock: Typed = std::mem::transmute(get(s!("nvmlDeviceGetClockInfo"))?);
            let shutdown: unsafe extern "C" fn() -> i32 = std::mem::transmute(get(s!("nvmlShutdown"))?);
            let status = init();
            if status != 0 {
                return Err(format!("NVML did not start: {status}"));
            }
            // from here `drop` shuts it down
            let mut nvml = Self { dev: std::ptr::null_mut(), power, temp, clock, shutdown };
            let status = by_index(0, &mut nvml.dev);
            if status != 0 {
                return Err(format!("NVML found no card: {status}"));
            }
            Ok(nvml)
        }
    }
    fn read(&self, f: impl FnOnce(*mut u32) -> i32) -> Option<f64> {
        let mut v = 0;
        (f(&mut v) == 0).then_some(v as f64)
    }
    /// Temperature, clock, power.
    fn sample(&self) -> Result<Triple, String> {
        let watts = self.read(|v| unsafe { (self.power)(self.dev, v) }).map(|mw| mw / 1000.0);
        let temp = self.read(|v| unsafe { (self.temp)(self.dev, 0, v) });
        let ghz = self.read(|v| unsafe { (self.clock)(self.dev, 0, v) }).map(|m| m / 1000.0);
        temp.or(ghz).or(watts).map(|_| (temp, ghz, watts)).ok_or_else(|| "the card gave no readings".into())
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
    // opening a device can block on a broken driver: never wait long for it
    bounded(Duration::from_secs(2), || Asus::open().is_some()).unwrap_or(false)
}

struct Asus(HANDLE);

impl Drop for Asus {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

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

type Triple = (Option<f64>, Option<f64>, Option<f64>);

struct Gpu {
    luid: String,
    /// Dedicated memory, bytes.
    total: u64,
    node: Option<Vec<u16>>,
    /// NVML is loaded and asked on its own thread: a stuck driver only hides
    /// the GPU readings.
    nvml: Probe<Triple>,
    worked_at: Option<Instant>,
    read_at: Option<Instant>,
    /// Temperature, clock and power as last read.
    last: Triple,
}

/// How long a device may take to answer before its readings are hidden.
const STEADY: Duration = Duration::from_secs(3);
/// The first answer includes loading a library or a driver.
const FIRST: Duration = Duration::from_secs(20);

struct Inner {
    pdh: Pdh,
    acpi_temp: bool,
    again: Backoff,
    util: Option<PDH_HCOUNTER>,
    freq: Option<PDH_HCOUNTER>,
    perf: Option<PDH_HCOUNTER>,
    power: Option<PDH_HCOUNTER>,
    temp: Option<PDH_HCOUNTER>,
    engines: Option<PDH_HCOUNTER>,
    memory: Option<PDH_HCOUNTER>,
    gpu: Option<Gpu>,
    /// When the card was last looked for.
    gpu_checked: Instant,
    need: Needs,
    asus: Option<Probe<(Option<f64>, Option<f64>)>>,
    disk_read: Option<PDH_HCOUNTER>,
    disk_write: Option<PDH_HCOUNTER>,
    disk_idle: Option<PDH_HCOUNTER>,
    net: extra::Net,
    disk_temp: Option<Probe<Option<f64>>>,
    battery: Option<Probe<(Option<f64>, Option<f64>)>>,
    buf: Vec<u64>,
    die: Option<Probe<Option<f64>>>,
    fps: Option<Probe<Option<f64>>>,
}

/// The NVIDIA card, if there is one and it is switched on.
fn find_gpu() -> Option<Gpu> {
    find_nvidia().map(|(luid, dev, memory)| Gpu {
            total: memory,
            luid,
            node: find_devnode(dev),
            nvml: Probe::spawn(STEADY, FIRST, Duration::ZERO, || {
                let mut nvml = Reopening::new("GPU readings", Nvml::load, |n: &mut Nvml| n.sample());
                move || logged(nvml.read(Instant::now())).unwrap_or_default()
            }),
            worked_at: None,
            read_at: None,
            last: (None, None, None),
        })
}

impl Inner {
    fn new(acpi_temp: bool) -> Option<Self> {
        let pdh = Pdh::new()?;
        let mut s = Self {
            acpi_temp,
            again: Backoff::new(Instant::now()),
            util: None,
            freq: None,
            perf: None,
            power: None,
            temp: None,
            engines: None,
            memory: None,
            gpu: None,
            gpu_checked: Instant::now(),
            need: Needs::default(),
            asus: None,
            disk_read: None,
            disk_write: None,
            disk_idle: None,
            net: extra::Net::default(),
            disk_temp: None,
            battery: None,
            buf: Vec::new(),
            die: None,
            fps: None,
            pdh,
        };
        s.update(Needs::of(WANTED.load(Ordering::SeqCst)));
        s.pdh.collect(); // rate counters need two samples
        Some(s)
    }

    /// Opens what is now wanted and closes what no longer is.
    fn update(&mut self, need: Needs) {
        self.need = need;
        keep(&mut self.asus, need.cpu_fan || need.gpu_fan, asus_probe);
        // drives are asked rarely: temperatures move slowly
        keep(&mut self.disk_temp, need.disk_temp, || {
            Probe::spawn(STEADY, FIRST, Duration::from_secs(30), || extra::hottest_disk)
        });
        keep(&mut self.battery, need.battery, || {
            Probe::spawn(STEADY, STEADY, Duration::ZERO, || extra::battery)
        });
        keep(&mut self.die, need.temp, die_probe);
        // dropping it stops the ETW session
        keep(&mut self.fps, need.fps, fps_probe);
        if !need.gpu() {
            self.gpu = None;
        } else if self.gpu.is_none() {
            (self.gpu, self.gpu_checked) = (find_gpu(), Instant::now());
        }
        if !need.net {
            self.net = extra::Net::default();
        }
        self.look();
    }

    /// Adds the wanted counters that are not there yet, removes the others.
    fn look(&mut self) {
        let cpu = r"\Processor Information(_Total)";
        let (pdh, need) = (&self.pdh, self.need);
        let gpu = self.gpu.is_some();
        let set = |slot: &mut Option<PDH_HCOUNTER>, wanted: bool, path: &str| {
            if !wanted {
                if let Some(c) = slot.take() {
                    unsafe { PdhRemoveCounter(c) };
                }
            } else if slot.is_none() {
                *slot = pdh.add(path);
            }
        };
        set(&mut self.util, need.load, &format!(r"{cpu}\% Processor Utility"));
        set(&mut self.freq, need.clock, &format!(r"{cpu}\Processor Frequency"));
        set(&mut self.perf, need.clock, &format!(r"{cpu}\% Processor Performance"));
        set(&mut self.power, need.power, r"\Energy Meter(rapl_package0_pkg)\Power");
        let acpi = self.acpi_temp && need.temp;
        set(&mut self.temp, acpi, r"\Thermal Zone Information(\_TZ.THRM)\Temperature");
        let engines = gpu && (need.gpu_load || need.nvml);
        set(&mut self.engines, engines, r"\GPU Engine(*)\Utilization Percentage");
        // also says whether the card is still there
        set(&mut self.memory, gpu && need.gpu(), r"\GPU Adapter Memory(*)\Dedicated Usage");
        set(&mut self.disk_read, need.disk_io, r"\PhysicalDisk(_Total)\Disk Read Bytes/sec");
        set(&mut self.disk_write, need.disk_io, r"\PhysicalDisk(_Total)\Disk Write Bytes/sec");
        set(&mut self.disk_idle, need.disk_active, r"\PhysicalDisk(*)\% Idle Time");
    }

    fn sample(&mut self) -> Readings {
        let _time = crate::log::stage("sensors");
        let mask = effective(WANTED.load(Ordering::SeqCst), crate::glass::live::away());
        let need = Needs::of(mask);
        if need != self.need {
            self.update(need);
        } else if self.again.due(Instant::now()) {
            self.look();
        }
        if mask == 0 {
            return Readings::default();
        }
        self.pdh.collect();
        // the probes answer about now, not about the reading before
        let until = Instant::now() + SETTLE;
        let (cpu_fan, gpu_fan) =
            self.asus.as_mut().and_then(|p| p.fresh(until)).unwrap_or_default();
        let mut r = Readings {
            cpu_pct: Pdh::value(self.util).map(|v| v.min(100.0)),
            cpu_ghz: Pdh::value(self.freq)
                .zip(Pdh::value(self.perf))
                .map(|(mhz, pct)| mhz * pct / 100_000.0),
            cpu_watts: Pdh::value(self.power).map(|mw| mw / 1000.0).filter(|w| *w > 0.0),
            cpu_temp: self
                .die
                .as_mut()
                .and_then(|p| p.fresh(until))
                .flatten()
                .or_else(|| Pdh::value(self.temp).map(|k| k - 273.15)),
            fps: self.fps.as_mut().and_then(|p| p.fresh(until)).flatten(),
            cpu_fan,
            gpu_fan,
            disk_read: Pdh::value(self.disk_read),
            disk_write: Pdh::value(self.disk_write),
            disk_active: extra::disk_active(&Pdh::array(self.disk_idle, &mut self.buf)),
            uptime_secs: Some(unsafe { GetTickCount64() } as f64 / 1000.0),
            disk_temp: self.disk_temp.as_mut().and_then(|p| p.fresh(until)).flatten(),
            ..Default::default()
        };
        if need.net {
            (r.net_down, r.net_up) = self.net.rates().unzip();
        }
        (r.battery_pct, r.battery_watts) =
            self.battery.as_mut().and_then(|p| p.fresh(until)).unwrap_or_default();
        let mut m = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if unsafe { GlobalMemoryStatusEx(&mut m) }.is_ok() {
            r.mem_pct = Some(f64::from(m.dwMemoryLoad));
        }
        let memory = Pdh::array(self.memory, &mut self.buf);
        let luid = self.gpu.as_ref().map(|g| g.luid.as_str());
        if need.gpu() && needs_probe(luid, &memory, self.gpu_checked.elapsed()) {
            self.gpu_checked = Instant::now();
            let found = find_nvidia().map(|f| f.0);
            if found.as_deref() != luid {
                self.gpu = find_gpu();
                self.look();
            }
        }
        if let Some(g) = &mut self.gpu {
            let load = busiest_engine(&Pdh::array(self.engines, &mut self.buf), &g.luid);
            r.gpu_pct = self.engines.map(|_| load);
            r.gpu_mem_pct = memory
                .iter()
                .find(|(n, _)| n.to_ascii_lowercase().contains(&g.luid))
                .filter(|_| g.total > 0)
                .map(|(_, bytes)| (bytes / g.total as f64 * 100.0).min(100.0));
            if load > 0.5 {
                g.worked_at = Some(Instant::now());
            }
            let on = g.node.as_deref().is_some_and(is_on);
            let since_work = g.worked_at.map(|t| t.elapsed());
            let access = gpu_access(on, since_work, g.read_at.map(|t| t.elapsed()));
            match access {
                _ if !need.nvml => {}
                Access::Read => {
                    let v = g.nvml.fresh(until);
                    if v.is_some() {
                        g.read_at = Some(Instant::now());
                    }
                    // hung: hidden, not the old values for good
                    g.last = v.unwrap_or_default();
                    (r.gpu_temp, r.gpu_ghz, r.gpu_watts) = g.last;
                }
                Access::Keep => {
                    // the answer to the last request, without a new one
                    g.last = g.nvml.poll(false).unwrap_or_default();
                    (r.gpu_temp, r.gpu_ghz, r.gpu_watts) = g.last;
                }
                Access::Asleep => {
                    (g.read_at, g.last) = (None, (None, None, None));
                }
            }
        }
        r.temp_needs_admin = r.cpu_temp.is_none() && !crate::elevated();
        r
    }
}

fn asus_probe() -> Probe<(Option<f64>, Option<f64>)> {
    Probe::spawn(STEADY, FIRST, Duration::ZERO, || {
        let mut asus = Reopening::new(
            "fan speed",
            || Asus::open().ok_or_else(|| "the ASUS driver did not open".to_string()),
            |a: &mut Asus| {
                let (cpu, gpu) = (a.cpu_fan_rpm(), a.gpu_fan_rpm());
                cpu.or(gpu).map(|_| (cpu, gpu)).ok_or_else(|| "no fan answered".to_string())
            },
        );
        move || logged(asus.read(Instant::now())).unwrap_or_default()
    })
}

/// Needs administrator rights, an AMD family 17h+ CPU outside a VM.
fn die_probe() -> Probe<Option<f64>> {
    Probe::spawn(STEADY, FIRST, Duration::ZERO, || {
        let mut die = crate::cputemp::supported().then(|| {
            Reopening::new("CPU temperature", CpuTemp::open, |d: &mut CpuTemp| d.read())
        });
        move || logged(die.as_mut()?.read(Instant::now()))
    })
}

fn fps_probe() -> Probe<Option<f64>> {
    Probe::spawn(STEADY, FIRST, Duration::ZERO, || {
        let mut fps = Reopening::new("frame rate", Fps::start, Fps::check);
        move || logged(fps.read(Instant::now())).flatten()
    })
}

/// The reading of a `Reopening`, after its line is logged.
fn logged<T>((value, line): (Option<T>, Option<String>)) -> Option<T> {
    if let Some(line) = line {
        crate::log::write(&line);
    }
    value
}

// ---- Bounded device calls ----

/// Runs `f` on its own thread and waits at most `timeout`; None when it did
/// not finish (the thread is left to its fate). For one-off calls.
pub fn bounded<R: Send + 'static>(
    timeout: Duration,
    f: impl FnOnce() -> R + Send + 'static,
) -> Option<R> {
    let (tx, rx) = channel();
    std::thread::Builder::new()
        .name("bounded".into())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .ok()?;
    rx.recv_timeout(timeout).ok()
}

/// A reading source that lives on its own thread, so the caller never waits
/// for a device or driver. `poll` returns the last answer at once; when the
/// request outstanding is older than the limit the source counts as hung and
/// its reading is None (no further request goes out until it answers).
pub struct Probe<R> {
    ask: Sender<()>,
    answers: Receiver<R>,
    last: Option<R>,
    /// When the unanswered request was sent.
    sent: Option<Instant>,
    asked_at: Option<Instant>,
    answered: bool,
    limit: Duration,
    first: Duration,
    every: Duration,
}

impl<R: Clone + Send + 'static> Probe<R> {
    /// `make` runs on the new thread and returns the function that reads
    /// (so a handle that is not `Send` can live there). `limit` bounds a
    /// request, `first` the first one, `every` the time between requests.
    pub fn spawn<W: FnMut() -> R>(
        limit: Duration,
        first: Duration,
        every: Duration,
        make: impl FnOnce() -> W + Send + 'static,
    ) -> Self {
        let (ask, requests) = channel::<()>();
        let (reply, answers) = channel();
        let _ = std::thread::Builder::new().name("probe".into()).spawn(move || {
            let mut work = make();
            while requests.recv().is_ok() {
                if reply.send(work()).is_err() {
                    break;
                }
            }
        });
        Self { ask, answers, last: None, sent: None, asked_at: None, answered: false, limit, first, every }
    }

    fn take(&mut self) {
        while let Ok(v) = self.answers.try_recv() {
            self.last = Some(v);
            self.sent = None;
            self.answered = true;
        }
    }

    /// Waits up to `timeout` for the answer to the request in flight.
    pub fn wait(&mut self, timeout: Duration) {
        if self.sent.is_some()
            && let Ok(v) = self.answers.recv_timeout(timeout)
        {
            self.last = Some(v);
            self.sent = None;
            self.answered = true;
        }
    }

    /// Asks and waits until `until` at the latest, so a quick source gives
    /// this moment's value instead of the one before.
    pub fn fresh(&mut self, until: Instant) -> Option<R> {
        self.poll(true);
        self.wait(until.saturating_duration_since(Instant::now()));
        self.poll(false)
    }

    /// The last answer; with `want`, a new request goes out when none is
    /// in flight and `every` has passed.
    pub fn poll(&mut self, want: bool) -> Option<R> {
        self.take();
        if let Some(t) = self.sent {
            let allowed = if self.answered { self.limit } else { self.first };
            return if t.elapsed() > allowed { None } else { self.last.clone() };
        }
        if want
            && self.asked_at.is_none_or(|t| t.elapsed() >= self.every)
            && self.ask.send(()).is_ok()
        {
            let now = Instant::now();
            (self.sent, self.asked_at) = (Some(now), Some(now));
        }
        self.last.clone()
    }
}

// ---- Sampler ----

/// All readings come from a worker thread: whatever hangs there (a counter,
/// a driver) can only hide the readings, never stall the caller.
pub struct Sampler {
    probe: Probe<Readings>,
    started: bool,
}

impl Sampler {
    /// `acpi_temp` reads the ACPI thermal zone; off by default, see README.
    pub fn new(acpi_temp: bool) -> Option<Self> {
        let probe = Probe::spawn(Duration::from_secs(10), Duration::from_secs(30), Duration::ZERO, move || {
            let mut inner = Inner::new(acpi_temp);
            move || inner.as_mut().map(Inner::sample).unwrap_or_default()
        });
        Some(Self { probe, started: false })
    }

    /// The newest reading at once; empty (everything hidden) while the first
    /// one is not ready or after the worker hung.
    pub fn sample(&mut self) -> Readings {
        if !self.started {
            // the one wait there is, bounded: start-up opens every counter
            self.started = true;
            self.probe.poll(true);
            self.probe.wait(Duration::from_secs(4));
        }
        let last = self.probe.poll(true);
        // off: the tick above lets the worker close its sources
        if WANTED.load(Ordering::SeqCst) == 0 { Readings::default() } else { last.unwrap_or_default() }
    }

    /// `sample` that waits briefly for this tick's answer; not for a UI thread.
    pub fn fresh(&mut self) -> Readings {
        let first = self.sample();
        self.probe.wait(Duration::from_millis(250));
        if WANTED.load(Ordering::SeqCst) == 0 {
            return first;
        }
        self.probe.poll(false).unwrap_or_default()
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
    fn a_hung_device_hides_its_reading_and_never_blocks() {
        let ms = Duration::from_millis;
        // a driver call that never returns
        let mut hung = Probe::spawn(ms(100), ms(100), Duration::ZERO, || || -> u32 {
            std::thread::sleep(Duration::from_secs(30));
            1
        });
        let t = Instant::now();
        assert_eq!(hung.poll(true), None);
        std::thread::sleep(ms(250));
        assert_eq!(hung.poll(true), None, "hung: hidden");
        assert!(t.elapsed() < ms(2000), "poll must not wait for the device");
        // a healthy one answers, and keeps answering
        // (generous: a new thread can start late while other tests load drivers)
        let mut ok = Probe::spawn(ms(10_000), ms(10_000), Duration::ZERO, || || 7u32);
        ok.poll(true);
        ok.wait(ms(10_000));
        assert_eq!(ok.poll(true), Some(7));
        // a call that takes too long gives up
        assert_eq!(bounded(ms(50), || std::thread::sleep(Duration::from_secs(5))), None);
        assert_eq!(bounded(ms(10_000), || 3), Some(3));
    }

    #[test]
    fn a_probe_asks_no_more_often_than_every() {
        let ms = Duration::from_millis;
        let n = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let c = n.clone();
        let mut p = Probe::spawn(ms(500), ms(500), Duration::from_secs(60), move || {
            move || c.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        });
        for _ in 0..5 {
            p.poll(true);
            std::thread::sleep(ms(30));
        }
        assert_eq!(n.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn only_the_shown_readings_are_read() {
        let mut s = Settings::default();
        let n = Needs::of(wanted(&s));
        assert!(n.temp && n.nvml && n.vram);
        assert!(!n.fps && !n.disk_io && !n.disk_active && !n.disk_temp && !n.net && !n.battery);
        // a device switched off takes its sources with it
        s.devices.retain(|d| d != "GPU");
        let n = Needs::of(wanted(&s));
        assert!(!n.gpu() && !n.gpu_fan && n.temp);
        s.metrics.push("fps".into());
        s.devices.push("FPS".into());
        assert!(Needs::of(wanted(&s)).fps);
        s.on = false;
        assert_eq!(wanted(&s), 0);
        assert_eq!(Needs::of(wanted(&s)), Needs::default());
    }

    #[test]
    fn nothing_is_kept_open_while_away() {
        assert_eq!(effective(0b101, true), 0);
        assert_eq!(effective(0b101, false), 0b101);
    }

    #[test]
    fn an_unwanted_source_is_never_made_and_is_dropped() {
        let mut slot = None;
        assert!(keep(&mut slot, false, || -> u32 { panic!("asked") }).is_none());
        assert_eq!(keep(&mut slot, true, || 1), Some(&mut 1));
        assert_eq!(keep(&mut slot, true, || 2), Some(&mut 1), "kept, not remade");
        assert!(keep(&mut slot, false, || 3).is_none() && slot.is_none());
    }

    #[test]
    fn a_card_whose_counters_vanished_is_looked_for_again() {
        let old = luid_tag(0, 0xAB);
        let memory = [(format!("{}_phys_0", luid_tag(0, 0xCD)), 1.0)];
        let there = [("luid_0x00000000_0x000000AB_phys_0".to_string(), 1.0)];
        assert!(needs_probe(Some(&old), &memory, RELOOK));
        assert!(needs_probe(None, &[], RELOOK), "not there at the start");
        assert!(!needs_probe(Some(&old), &there, RELOOK));
        assert!(!needs_probe(Some(&old), &[], RELOOK), "no counters to judge by");
        assert!(!needs_probe(Some(&old), &memory, Duration::from_secs(1)));
    }

    #[test]
    fn a_quick_source_answers_for_this_tick() {
        let mut n = 0;
        let mut p = Probe::spawn(RELOOK, RELOOK, Duration::ZERO, move || {
            move || {
                n += 1;
                n
            }
        });
        let until = || Instant::now() + Duration::from_secs(10);
        assert_eq!(p.fresh(until()), Some(1));
        assert_eq!(p.fresh(until()), Some(2));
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
        // twice: dropping one shuts NVML down, and it must start again
        for _ in 0..2 {
            let (temp, ghz, watts) = Nvml::load().expect("NVML").sample().expect("readings");
            println!("{temp:?} {ghz:?} {watts:?}");
            assert!(temp.is_some() && watts.is_some() && ghz.is_some());
        }
    }
}
