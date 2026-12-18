//! What the strip can show, its text, and the settings file.
use crate::graphics;
use crate::placement::Saved;
use crate::sensors::Readings;

/// How a value stands against its limits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Normal,
    High,
    Critical,
}

pub struct Cell {
    /// The reading's name in the column shape.
    pub title: &'static str,
    pub text: String,
    /// The widest value of its kind, so that nothing shifts.
    pub widest: &'static str,
    /// The word that may stand in for the value ("admin", "asleep").
    pub other: &'static str,
    pub level: Level,
    /// The column it sits in when the shape is a panel.
    pub column: usize,
    /// Written before the value where the row's name does not say which.
    pub tag: &'static str,
}

pub struct Metric {
    /// Name in the settings file (the same as Argus uses).
    pub key: &'static str,
    pub group: &'static str,
    pub title: &'static str,
    value: fn(&Readings) -> Option<f64>,
    decimals: usize,
    unit: &'static str,
    widest: &'static str,
    /// Built-in "high" limit.
    high: Option<f64>,
}

macro_rules! metrics {
    ($(($key:literal, $group:literal, $title:literal, $value:expr, $dec:literal, $unit:literal, $widest:literal, $high:expr)),+ $(,)?) => {
        pub const METRICS: &[Metric] = &[$(Metric {
            key: $key, group: $group, title: $title, value: $value,
            decimals: $dec, unit: $unit, widest: $widest, high: $high,
        }),+];
    };
}

metrics![
    ("cpu", "CPU", "Load", |r| r.cpu_pct, 0, "%", "100%", Some(80.0)),
    ("cpuTemperature", "CPU", "Temperature", |r| r.cpu_temp, 0, "°C", "000°C", Some(80.0)),
    ("cpuClock", "CPU", "Clock", |r| r.cpu_ghz, 2, " GHz", "0.00 GHz", None),
    ("cpuPower", "CPU", "Power", |r| r.cpu_watts, 0, " W", "000 W", None),
    ("cpuFan", "CPU", "Fan", |r| r.cpu_fan, 0, " rpm", "0000 rpm", None),
    ("memory", "RAM", "Use", |r| r.mem_pct, 0, "%", "100%", Some(80.0)),
    ("gpu", "GPU", "Load", |r| r.gpu_pct, 0, "%", "100%", Some(80.0)),
    ("gpuTemperature", "GPU", "Temperature", |r| r.gpu_temp, 0, "°C", "000°C", Some(80.0)),
    ("gpuClock", "GPU", "Clock", |r| r.gpu_ghz, 2, " GHz", "0.00 GHz", None),
    ("gpuPower", "GPU", "Power", |r| r.gpu_watts, 0, " W", "000 W", None),
    ("gpuFan", "GPU", "Fan", |r| r.gpu_fan, 0, " rpm", "0000 rpm", None),
    ("gpuMemory", "GPU", "Memory", |r| r.gpu_mem_pct, 0, "%", "100%", Some(90.0)),
    ("disk", "DISK", "Read / write", |r| r.disk_read, 1, "", "", None),
    ("diskActive", "DISK", "Active time", |r| r.disk_active, 0, "%", "100%", Some(80.0)),
    ("diskTemperature", "DISK", "Temperature", |r| r.disk_temp, 0, "°C", "000°C", Some(70.0)),
    ("network", "NET", "Down / up", |r| r.net_down, 1, "", "", None),
    ("battery", "BAT", "Charge", |r| r.battery_pct, 0, "%", "100%", Some(20.0)),
    ("batteryPower", "BAT", "Power", |r| r.battery_watts, 0, " W", "000 W out", None),
    ("fps", "FPS", "Frames a second", |r| r.fps, 0, "", "0000", None),
    ("uptime", "Up time", "Since start", |r| r.uptime_secs, 0, "", "000d 00h", None),
];

const DEFAULT_METRICS: &str = "cpu,cpuTemperature,cpuClock,cpuPower,cpuFan,memory,\
gpu,gpuTemperature,gpuClock,gpuPower,gpuFan,gpuMemory";

fn rate(bytes: f64) -> String {
    if bytes >= 1e6 {
        format!("{:.*} MB/s", usize::from(bytes < 1e7), bytes / 1e6)
    } else {
        format!("{:.0} KB/s", bytes / 1e3)
    }
}

/// The word shown instead of a value where the reason is known.
fn reason(m: &Metric) -> &'static str {
    match m.key {
        "cpuTemperature" => "admin",
        _ => "",
    }
}

fn text(m: &Metric, r: &Readings) -> String {
    let Some(v) = (m.value)(r) else {
        let why = if r.temp_needs_admin { reason(m) } else { "" };
        return if why.is_empty() { "–" } else { why }.into();
    };
    match m.key {
        "uptime" => {
            let minutes = v as u64 / 60;
            let (d, h, min) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
            if d > 0 { format!("{d}d {h}h") } else { format!("{h}h {min}m") }
        }
        // which way the power goes, in words
        "batteryPower" if v.round() > 0.0 => format!("{v:.0} W in"),
        "batteryPower" if v.round() < 0.0 => format!("{:.0} W out", -v),
        "batteryPower" => "0 W".into(),
        _ => format!("{v:.*}{}", m.decimals, m.unit),
    }
}

/// Where a reading sits in a panel: the same kind of reading in the same
/// column for every device.
fn column(key: &str) -> usize {
    match key {
        "cpuTemperature" | "gpuTemperature" | "diskTemperature" => 1,
        "cpuClock" | "gpuClock" => 2,
        "cpuPower" | "gpuPower" | "batteryPower" => 3,
        "cpuFan" | "gpuFan" => 4,
        "gpuMemory" => 5,
        _ => 0,
    }
}

/// One direction of a disk or network rate, in a cell of its own.
fn flow(
    title: &'static str,
    mark: &str,
    widest: &'static str,
    column: usize,
    v: Option<f64>,
) -> Cell {
    let text = v.map_or_else(|| "–".into(), |v| format!("{mark}{}", rate(v)));
    Cell { title, text, widest, other: "", level: Level::Normal, column, tag: "" }
}

/// The device names, in the order the menu offers them.
pub fn device_names() -> Vec<&'static str> {
    let mut names: Vec<&str> = METRICS.iter().map(|m| m.group).collect();
    names.dedup();
    names
}

/// The readings on show: device by device in the order the devices were
/// switched on, each device's ticked readings in the order of `METRICS`.
pub fn shown(s: &Settings) -> Vec<&'static Metric> {
    let ticked = |device: &str| {
        METRICS
            .iter()
            .filter(|m| m.group == device && s.metrics.iter().any(|k| k == m.key))
            .collect::<Vec<_>>()
    };
    s.devices.iter().flat_map(|d| ticked(d)).collect()
}

/// The readings on show with their text, a list for each device.
pub fn groups(r: &Readings, s: &Settings) -> Vec<(&'static str, Vec<Cell>)> {
    let mut out: Vec<(&'static str, Vec<Cell>)> = Vec::new();
    let battery = r.battery_pct.is_some() || r.battery_watts.is_some();
    for m in shown(s).into_iter().filter(|m| battery || m.group != "BAT") {
        let new = match m.key {
            "disk" => vec![
                flow("Read", "R ", "R 0000 MB/s", 2, r.disk_read),
                flow("Write", "W ", "W 0000 MB/s", 3, r.disk_write),
            ],
            "network" => vec![
                flow("Download", "↓", "↓0000 MB/s", 2, r.net_down),
                flow("Upload", "↑", "↑0000 MB/s", 3, r.net_up),
            ],
            _ => vec![Cell {
                title: m.title,
                text: text(m, r),
                widest: m.widest,
                other: reason(m),
                level: s.level(m, (m.value)(r)),
                column: column(m.key),
                tag: "",
            }],
        };
        match out.last_mut() {
            Some((g, cells)) if *g == m.group => cells.extend(new),
            _ => out.push((m.group, new)),
        }
    }
    memory_row(out)
}

/// System and graphics memory are both percentages: they share one row, each
/// named, where the first of them would have been.
fn memory_row(
    mut rows: Vec<(&'static str, Vec<Cell>)>,
) -> Vec<(&'static str, Vec<Cell>)> {
    let is_memory = |c: &Cell| c.title == "Use" || c.title == "Memory";
    let has = |device: &str| {
        rows.iter().position(|(d, c)| *d == device && c.iter().any(is_memory))
    };
    let Some(at) = has("RAM").or_else(|| has("GPU").map(|i| i + 1)) else { return rows };
    let mut memory = Vec::new();
    for (device, cells) in &mut rows {
        let (mine, rest): (Vec<Cell>, Vec<Cell>) =
            std::mem::take(cells).into_iter().partition(is_memory);
        *cells = rest;
        for mut c in mine {
            (c.title, c.tag) = if *device == "RAM" { ("RAM", "RAM ") } else { ("VRAM", "VRAM ") };
            memory.push(c);
        }
    }
    memory.sort_by_key(|c| c.title != "RAM");
    let before = rows[..at].iter().filter(|r| !r.1.is_empty()).count();
    rows.retain(|r| !r.1.is_empty());
    rows.insert(before, ("MEM", memory));
    rows
}

/// How the readings are arranged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// One line.
    Strip,
    /// A device to a line.
    Panel,
    /// A reading to a line.
    Column,
}

pub const SHAPES: [(Shape, &str, &str); 3] = [
    (Shape::Strip, "strip", "Strip"),
    (Shape::Panel, "panel", "Panel"),
    (Shape::Column, "column", "Column"),
];

/// Where the strip is kept: dragged anywhere, locked, or held to a side of the
/// screen.
/// (name, menu label)
pub const ANCHORS: [(&str, &str); 8] = [
    ("free", "Free"),
    ("locked", "Lock"),
    ("top-left", "Left"),
    ("top", "Middle"),
    ("top-right", "Right"),
    ("bottom-left", "Left"),
    ("bottom", "Middle"),
    ("bottom-right", "Right"),
];

/// Gap between a held strip and the screen's edge, at 100 %.
pub const MARGIN_TO_EDGE: f32 = 8.0;

/// Top-left corner for a `size` shape held at `anchor` (2 or more) inside the work
/// area `[left, top, right, bottom]`.
pub fn place(anchor: usize, area: [i32; 4], size: (i32, i32), gap: i32) -> (i32, i32) {
    let [left, top, right, bottom] = area;
    let i = anchor.saturating_sub(2);
    let x = match i % 3 {
        0 => left + gap,
        1 => left + (right - left - size.0) / 2,
        _ => right - size.0 - gap,
    };
    let y = if i < 3 { top + gap } else { bottom - size.1 - gap };
    (x, y)
}

/// What a piece of text is, for its colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    Label,
    Value(Level),
}

/// A piece of text: its left edge and the middle of its line, in pixels.
pub struct Piece {
    pub x: f32,
    pub y: f32,
    pub text: String,
    pub ink: Ink,
}

/// Places the readings in the chosen shape. `width` measures a text at the
/// size it is drawn. Returns the content's width and height, and the pieces.
pub fn layout(
    r: &Readings,
    s: &Settings,
    width: &dyn Fn(&str) -> f32,
    scale: f32,
) -> (f32, f32, Vec<Piece>) {
    let groups = groups(r, s);
    let mut out = Vec::new();
    let mut put = |x: f32, y: f32, text: &str, ink: Ink| {
        out.push(Piece { x, y, text: text.to_string(), ink });
    };
    let slot = |c: &Cell| width(c.widest).max(width(c.other)).max(width(&c.text));
    let (pad, gap, line) = (12.0 * scale, 9.0 * scale, 21.0 * scale);
    let (w, h) = match s.shape {
        Shape::Strip => {
            let y = 13.0 * scale;
            // tighter than the other shapes: a strip is all width
            let (pad, gap) = (10.0 * scale, 6.0 * scale);
            let mut x = pad;
            for (label, cells) in &groups {
                put(x, y, label, Ink::Label);
                x += width(label) + 5.0 * scale;
                for c in cells {
                    let slot = slot(c);
                    if !c.tag.is_empty() {
                        put(x, y, c.tag.trim(), Ink::Value(Level::Normal));
                        x += width(c.tag);
                    }
                    put(x + slot - width(&c.text), y, &c.text, Ink::Value(c.level));
                    x += slot + gap;
                }
                x += 5.0 * scale;
            }
            (x - 11.0 * scale + pad, 2.0 * y)
        }
        Shape::Panel => {
            let labels = groups.iter().map(|g| width(g.0)).fold(0.0, f32::max);
            let (mut y, mut widest) = (6.0 * scale + line / 2.0, 0.0f32);
            // one grid for every device; values start where their column does
            let mut columns = [0.0f32; 6];
            for c in groups.iter().flat_map(|g| &g.1).filter(|c| c.title != "Since start" && c.tag.is_empty()) {
                columns[c.column] = columns[c.column].max(slot(c));
            }
            let start = pad + labels + gap;
            for (label, cells) in &groups {
                put(pad, y, label, Ink::Label);
                let mut next = start;
                for c in cells {
                    // named values follow one another, apart from the grid
                    if !c.tag.is_empty() {
                        put(next, y, c.tag.trim(), Ink::Value(Level::Normal));
                        next += width(c.tag);
                        put(next, y, &c.text, Ink::Value(c.level));
                        next += slot(c) + gap;
                        widest = widest.max(next - gap);
                        continue;
                    }
                    let before = columns[..c.column].iter().filter(|w| **w > 0.0);
                    let x = start + before.map(|w| w + gap).sum::<f32>();
                    put(x, y, &c.text, Ink::Value(c.level));
                    widest = widest.max(x + slot(c).max(columns[c.column]));
                }
                y += line;
            }
            (widest + pad, y - line / 2.0 + 6.0 * scale)
        }
        Shape::Column => {
            // a reading's name is its title in the menu
            let cells = || groups.iter().flat_map(|g| &g.1);
            let names = cells().map(|c| width(c.title)).fold(0.0, f32::max);
            let values = cells().map(slot).fold(0.0, f32::max);
            let right = pad + names + 16.0 * scale + values;
            let mut y = 6.0 * scale + line / 2.0;
            for (label, cells) in &groups {
                put(pad, y, label, Ink::Label);
                y += line;
                for c in cells {
                    put(pad, y, c.title, Ink::Value(Level::Normal));
                    put(right - width(&c.text), y, &c.text, Ink::Value(c.level));
                    y += line;
                }
            }
            (right + pad, y - line / 2.0 + 6.0 * scale)
        }
    };
    (w.max(60.0 * scale), h.max(26.0 * scale), out)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub x: i32,
    pub y: i32,
    /// Where it was put, as a monitor and a fraction of its free space.
    pub saved: Option<Saved>,
    /// Plain strip only.
    pub opacity: u8,
    pub interval_ms: u32,
    pub acpi_temp: bool,
    pub glass: bool,
    /// Size of the strip, 1.0 being the usual one.
    pub size: f32,
    /// Frosted blur without any bending.
    pub frosted: bool,
    /// Shown; off, it waits in the tray and reads nothing.
    pub on: bool,
    /// Shows and hides it from anywhere; "none" for no shortcut.
    pub hotkey: String,
    /// Index into `graphics::CHOICES`.
    pub graphics: usize,
    /// Draw with Direct3D 11 (`renderer=d3d11`) rather than wgpu (`renderer=wgpu`).
    pub d3d11: bool,
    /// Index into `ANCHORS`.
    pub anchor: usize,
    pub shape: Shape,
    pub topmost: bool,
    pub click_through: bool,
    pub metrics: Vec<String>,
    /// Devices switched on, in the order they show.
    pub devices: Vec<String>,
    /// While locked, a device switched on again returns to its place in `order`.
    pub lock_order: bool,
    pub order: Vec<String>,
    /// `high.<metric>` and `critical.<metric>` lines.
    pub limits: Vec<(String, f64)>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            saved: None,
            x: 693,
            y: 28,
            opacity: 70,
            interval_ms: 1000,
            acpi_temp: false,
            glass: true,
            size: 1.0,
            frosted: false,
            on: true,
            hotkey: "Alt+S".into(),
            graphics: 0,
            d3d11: true,
            anchor: 0,
            shape: Shape::Strip,
            topmost: true,
            click_through: false,
            metrics: DEFAULT_METRICS.split(',').map(str::to_string).collect(),
            devices: ["CPU", "RAM", "GPU"].map(str::to_string).to_vec(),
            lock_order: false,
            order: Vec::new(),
            limits: Vec::new(),
        }
    }
}

/// A device name from the settings file; "Up time" was once "UP".
fn device(name: &str) -> &str {
    let name = name.trim();
    if name == "UP" { "Up time" } else { name }
}

impl Settings {
    /// Only a free strip can be dragged.
    pub fn draggable(&self) -> bool {
        self.anchor == 0
    }

    /// Held to a side of the screen: `place` says where.
    pub fn held(&self) -> bool {
        self.anchor >= 2
    }

    fn limit(&self, key: &str) -> Option<f64> {
        self.limits.iter().rev().find(|(k, _)| k == key).map(|l| l.1)
    }

    fn level(&self, m: &Metric, value: Option<f64>) -> Level {
        let Some(v) = value else { return Level::Normal };
        // a battery is in trouble when low, everything else when high
        let past = |limit: f64| if m.key == "battery" { v <= limit } else { v >= limit };
        if self.limit(&format!("critical.{}", m.key)).is_some_and(past) {
            Level::Critical
        } else if self.limit(&format!("high.{}", m.key)).or(m.high).is_some_and(past) {
            Level::High
        } else {
            Level::Normal
        }
    }

    /// Tick or untick a reading; a ticked one goes to its usual place and
    /// switches its device on.
    pub fn toggle(&mut self, key: &str) {
        if let Some(i) = self.metrics.iter().position(|k| k == key) {
            self.metrics.remove(i);
            return;
        }
        let rank = |k: &str| METRICS.iter().position(|m| m.key == k);
        let at = self.metrics.iter().position(|k| rank(k) > rank(key));
        self.metrics.insert(at.unwrap_or(self.metrics.len()), key.to_string());
        if let Some(m) = METRICS.iter().find(|m| m.key == key)
            && !self.devices.iter().any(|d| d == m.group)
        {
            self.switch_on(m.group);
        }
    }

    fn switch_on(&mut self, device: &str) {
        if !self.lock_order {
            self.devices.push(device.to_string());
            return;
        }
        if !self.order.iter().any(|d| d == device) {
            self.order.push(device.to_string());
        }
        let rank = |name: &str| self.order.iter().position(|d| d == name);
        let at = self.devices.iter().position(|d| rank(d) > rank(device));
        self.devices.insert(at.unwrap_or(self.devices.len()), device.to_string());
    }

    /// Lock the order as it is now, or let it go.
    pub fn toggle_order_lock(&mut self) {
        self.lock_order = !self.lock_order;
        self.order = if self.lock_order { self.devices.clone() } else { Vec::new() };
    }

    /// Switch a whole device off, or on at the end of the line. Its ticked
    /// readings are remembered; a device with none gets all of them.
    pub fn toggle_device(&mut self, device: &str) {
        if let Some(i) = self.devices.iter().position(|d| d == device) {
            self.devices.remove(i);
            return;
        }
        self.switch_on(device);
        let of_device = || METRICS.iter().filter(|m| m.group == device);
        if !of_device().any(|m| self.metrics.iter().any(|k| k == m.key)) {
            self.metrics.extend(of_device().map(|m| m.key.to_string()));
        }
    }

    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        let (mut devices, mut locked) = (None, false);
        for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
            let (k, v) = (k.trim(), v.trim());
            match k {
                "placement" => s.saved = Saved::parse(v),
                "x" => s.x = v.parse().unwrap_or(s.x),
                "y" => s.y = v.parse().unwrap_or(s.y),
                "opacity" => s.opacity = v.parse().map_or(s.opacity, |o: u8| o.clamp(20, 100)),
                "interval_ms" => {
                    s.interval_ms = v.parse().map_or(s.interval_ms, |i: u32| i.clamp(500, 10_000));
                }
                "size" => s.size = v.parse().map_or(s.size, |z: f32| z.clamp(0.8, 3.0)),
                "shape" => {
                    s.shape = SHAPES.iter().find(|x| x.1 == v).map_or(s.shape, |x| x.0);
                }
                "graphics" => {
                    let at = graphics::CHOICES.iter().position(|x| x.0 == v);
                    s.graphics = at.unwrap_or(s.graphics);
                }
                "renderer" => s.d3d11 = v != "wgpu",
                "frosted" => s.frosted = v == "true",
                "on" => s.on = v != "false",
                "hotkey" => s.hotkey = v.to_string(),
                "position" => s.anchor = ANCHORS.iter().position(|x| x.0 == v).unwrap_or(s.anchor),
                "acpi_temp" => s.acpi_temp = v == "true",
                "glass" => s.glass = v != "false",
                "topmost" => s.topmost = v != "false",
                // from before "Locked" was one of the positions
                "locked" => locked = v == "true",
                "click_through" => s.click_through = v == "true",
                "devices" => {
                    let known = device_names();
                    let mut list: Vec<String> = Vec::new();
                    for d in v.split(',').map(device) {
                        if known.contains(&d) && !list.iter().any(|x| x == d) {
                            list.push(d.to_string());
                        }
                    }
                    devices = Some(list);
                }
                "lock_order" => s.lock_order = v == "true",
                "order" => {
                    let known = device_names();
                    s.order = v
                        .split(',')
                        .map(device)
                        .filter(|d| known.contains(d))
                        .map(str::to_string)
                        .collect();
                }
                "metrics" => {
                    s.metrics = v.split(',').map(|m| m.trim().to_string()).collect();
                    s.metrics.retain(|k| METRICS.iter().any(|m| m.key == k));
                }
                _ if k.starts_with("high.") || k.starts_with("critical.") => {
                    if let Ok(limit) = v.parse() {
                        s.limits.push((k.to_string(), limit));
                    }
                }
                _ => {}
            }
        }
        if locked && s.anchor == 0 {
            s.anchor = 1;
        }
        // a file from before devices: in the order the readings first name them
        s.devices = devices.unwrap_or_else(|| {
            let mut list: Vec<String> = Vec::new();
            for k in &s.metrics {
                if let Some(m) = METRICS.iter().find(|m| m.key == k)
                    && !list.iter().any(|d| d == m.group)
                {
                    list.push(m.group.to_string());
                }
            }
            list
        });
        s
    }

    pub fn write(&self) -> String {
        let mut out = format!(
            "x={}\ny={}\nopacity={}\ninterval_ms={}\nacpi_temp={}\nglass={}\ngraphics={}\nrenderer={}\nsize={}\nshape={}\nfrosted={}\nposition={}\n\
             topmost={}\nclick_through={}\non={}\nhotkey={}\nmetrics={}\ndevices={}\nlock_order={}\norder={}\n",
            self.x,
            self.y,
            self.opacity,
            self.interval_ms,
            self.acpi_temp,
            self.glass,
            graphics::CHOICES[self.graphics].0,
            if self.d3d11 { "d3d11" } else { "wgpu" },
            self.size,
            SHAPES.iter().find(|x| x.0 == self.shape).map_or("strip", |x| x.1),
            self.frosted,
            ANCHORS[self.anchor].0,
            self.topmost,
            self.click_through,
            self.on,
            self.hotkey,
            self.metrics.join(","),
            self.devices.join(","),
            self.lock_order,
            self.order.join(","),
        );
        if let Some(saved) = &self.saved {
            out += &format!("placement={}\n", saved.write());
        }
        for (k, v) in &self.limits {
            out += &format!("{k}={v}\n");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_bad_values_keep_defaults() {
        let s = Settings {
            saved: Some(Saved { monitor: "DISPLAY1, a".into(), fx: 0.25, fy: 1.0 }),
            x: -5,
            y: 9,
            opacity: 80,
            interval_ms: 2000,
            acpi_temp: true,
            glass: false,
            size: 2.0,
            frosted: true,
            on: false,
            hotkey: "Ctrl+F9".into(),
            graphics: 2,
            d3d11: false,
            anchor: 7,
            shape: Shape::Column,
            topmost: false,
            click_through: true,
            metrics: vec!["uptime".into(), "cpu".into()],
            devices: vec!["Up time".into(), "CPU".into()],
            lock_order: true,
            order: vec!["Up time".into(), "CPU".into()],
            limits: vec![("high.cpu".into(), 50.0)],
        };
        assert_eq!(Settings::parse(&s.write()), s);
        let bad = Settings::parse("x=abc\nopacity=0\ninterval_ms=1\nmetrics=cpu,nope\n");
        assert_eq!((bad.x, bad.opacity, bad.interval_ms), (693, 20, 500));
        assert_eq!(bad.metrics, ["cpu"]);
    }

    #[test]
    fn the_renderer_is_direct3d_unless_wgpu_is_asked_for() {
        assert!(Settings::parse("").d3d11);
        assert!(!Settings::parse("renderer=wgpu").d3d11);
        assert!(Settings::parse("renderer=d3d11").d3d11);
        assert!(Settings::default().write().contains("renderer=d3d11\n"));
    }

    #[test]
    fn the_strip_is_tightly_spaced() {
        let width = |t: &str| t.chars().count() as f32 * 7.0;
        let (w, _, pieces) = layout(&Readings::default(), &Settings::default(), &width, 1.0);
        // edge padding before the first name, and after the last value
        assert_eq!(pieces[0].x, 10.0);
        let last = pieces.last().unwrap();
        assert_eq!(w, last.x + width(&last.text) + 10.0);
    }

    #[test]
    fn missing_readings_show_a_dash() {
        let r = Readings { cpu_pct: Some(12.4), ..Default::default() };
        let g = groups(&r, &Settings::default());
        assert_eq!(g.len(), 3);
        assert_eq!(g[0].1[0].text, "12%");
        assert_eq!(g[2].1[4].text, "–");
        // graphics memory sits with system memory
        assert_eq!((g[1].0, g[1].1.len(), g[2].1.len()), ("MEM", 2, 5));
    }

    #[test]
    fn a_missing_reading_says_why() {
        let r = Readings { temp_needs_admin: true, ..Default::default() };
        let g = groups(&r, &Settings::parse("metrics=cpuTemperature,gpuPower,fps"));
        let texts: Vec<_> = g.iter().map(|(_, c)| c[0].text.as_str()).collect();
        assert_eq!(texts, ["admin", "–", "–"]);
    }

    #[test]
    fn shapes_arrange_the_same_readings() {
        let r = Readings { cpu_pct: Some(5.0), mem_pct: Some(50.0), ..Default::default() };
        // every character 7 px wide
        let measure = |t: &str| 7.0 * t.chars().count() as f32;
        let size = |shape: &str| {
            let s = Settings::parse(&format!("metrics=cpu,cpuClock,memory\nshape={shape}"));
            let (w, h, pieces) = layout(&r, &s, &measure, 1.0);
            assert!(pieces.iter().all(|p| p.x >= 0.0 && p.x + measure(&p.text) <= w && p.y < h));
            let mut lines: Vec<i32> = pieces.iter().map(|p| p.y as i32).collect();
            lines.dedup();
            (w, h, lines.len())
        };
        let (strip, panel, column) = (size("strip"), size("panel"), size("column"));
        assert_eq!((strip.2, panel.2, column.2), (1, 2, 5));
        assert!(strip.0 > panel.0 && strip.1 < panel.1 && panel.1 < column.1);
    }

    #[test]
    fn presets_hold_the_sides_of_the_work_area() {
        let area = [0, 0, 1000, 800];
        let at = |i: usize| place(i, area, (200, 40), 10);
        assert_eq!([at(2), at(3), at(4)], [(10, 10), (400, 10), (790, 10)]);
        assert_eq!([at(5), at(6), at(7)], [(10, 750), (400, 750), (790, 750)]);
    }

    #[test]
    fn a_device_switches_off_whole_and_comes_back_last() {
        let mut s = Settings::parse("metrics=cpu,cpuClock,memory,gpu");
        assert_eq!(s.devices, ["CPU", "RAM", "GPU"]);
        let keys = |s: &Settings| shown(s).iter().map(|m| m.key).collect::<Vec<_>>();
        s.toggle_device("CPU");
        assert_eq!(keys(&s), ["memory", "gpu"]);
        s.toggle_device("CPU");
        assert_eq!(keys(&s), ["memory", "gpu", "cpu", "cpuClock"]);
        // a device with nothing ticked gets all its readings
        s.toggle_device("NET");
        assert_eq!(keys(&s).last(), Some(&"network"));
        // ticking a reading switches its device on
        s.toggle("uptime");
        assert_eq!(s.devices, ["RAM", "GPU", "CPU", "NET", "Up time"]);
        assert_eq!(Settings::parse(&s.write()).devices, s.devices);
    }

    #[test]
    fn a_locked_order_survives_off_and_on() {
        let mut s = Settings::parse("metrics=cpu,memory,gpu\ndevices=GPU,CPU,RAM");
        s.toggle_order_lock();
        for d in ["GPU", "RAM", "RAM", "GPU"] {
            s.toggle_device(d);
        }
        assert_eq!(s.devices, ["GPU", "CPU", "RAM"]);
        // the lock holds across a restart, and a new device goes to the end
        let mut s = Settings::parse(&s.write());
        s.toggle_device("CPU");
        s.toggle_device("NET");
        s.toggle_device("CPU");
        assert_eq!(s.devices, ["GPU", "CPU", "RAM", "NET"]);
        s.toggle_order_lock();
        s.toggle_device("GPU");
        s.toggle_device("GPU");
        assert_eq!(s.devices, ["CPU", "RAM", "NET", "GPU"]);
    }

    #[test]
    fn a_lock_is_one_of_the_positions() {
        let old = Settings::parse("position=free\nlocked=true");
        assert_eq!((old.anchor, ANCHORS[old.anchor].0), (1, "locked"));
        assert!(!old.draggable() && !old.held() && !old.write().contains("locked=true"));
        assert_eq!(Settings::parse("locked=true\nposition=top").anchor, 3);
        let free = Settings::default();
        assert!(free.draggable() && !free.held());
        assert!(Settings::parse("position=top-left").held());
    }

    #[test]
    fn the_glass_has_no_bend_setting() {
        assert!(!Settings::parse("bend=max").write().contains("bend"));
    }

    #[test]
    fn readings_keep_their_order_whatever_the_file_says() {
        let s = Settings::parse(
            "metrics=gpuMemory,gpuFan,memoryUsed,gpu,cpuFan,cpuPower,cpu\ndevices=CPU,RAM,GPU",
        );
        let keys: Vec<_> = shown(&s).iter().map(|m| m.key).collect();
        assert_eq!(keys, ["cpu", "cpuPower", "cpuFan", "gpu", "gpuFan", "gpuMemory"]);
        assert!(!s.write().contains("memoryUsed"));
    }

    #[test]
    fn up_time_is_read_under_its_old_name() {
        let s = Settings::parse("metrics=uptime\ndevices=UP\norder=UP,CPU");
        assert_eq!(s.devices, ["Up time"]);
        assert_eq!(s.order, ["Up time", "CPU"]);
        assert_eq!(shown(&s).len(), 1);
    }

    /// Every character 7 px wide.
    fn seven(t: &str) -> f32 {
        7.0 * t.chars().count() as f32
    }

    #[test]
    fn cpu_and_gpu_readings_line_up_in_the_panel() {
        let r = Readings {
            cpu_pct: Some(5.0),
            cpu_watts: Some(45.0),
            gpu_pct: Some(6.0),
            gpu_ghz: Some(1.5),
            gpu_watts: Some(115.0),
            ..Default::default()
        };
        // the CPU row has no clock: its place stays empty
        let s = Settings::parse("shape=panel\nmetrics=cpu,cpuPower,gpu,gpuClock,gpuPower");
        let (_, _, pieces) = layout(&r, &s, &seven, 1.0);
        let left = |t: &str| pieces.iter().find(|p| p.text == t).expect(t).x;
        assert_eq!(left("5%"), left("6%"));
        assert_eq!(left("45 W"), left("115 W"));
    }

    #[test]
    fn changing_values_move_nothing_else() {
        let readings = |v: f64, off: bool| Readings {
            cpu_pct: Some(v.min(100.0)),
            cpu_temp: (!off).then_some(v.min(105.0)),
            temp_needs_admin: off,
            cpu_watts: Some(v),
            gpu_temp: (!off).then_some(v.min(99.0)),
            gpu_watts: (!off).then_some(v),
            disk_read: Some(v * v * v * v * 10.0),
            disk_write: Some(v),
            net_down: Some(v * 1e6),
            net_up: Some(v),
            uptime_secs: Some(v * 60_000.0),
            ..Default::default()
        };
        for shape in ["strip", "panel", "column"] {
            let s = Settings::parse(&format!(
                "shape={shape}\nmetrics=cpu,cpuTemperature,cpuPower,gpuTemperature,gpuPower,\
                 disk,network,uptime\ndevices=CPU,GPU,DISK,NET,Up time"
            ));
            let places = |r: &Readings| {
                let (w, h, pieces) = layout(r, &s, &seven, 1.0);
                // a panel starts values at their column; elsewhere they end their slot
                let ends: Vec<_> = pieces
                    .iter()
                    .map(|p| match p.ink {
                        Ink::Label => (p.x, p.y),
                        Ink::Value(_) if shape == "column" && p.x == 12.0 => (p.x, p.y),
                        Ink::Value(_) if shape == "panel" => (p.x, p.y),
                        Ink::Value(_) => (p.x + seven(&p.text), p.y),
                    })
                    .collect();
                (w, h, ends)
            };
            let small = places(&readings(5.0, false));
            assert_eq!(places(&readings(150.0, false)), small, "{shape}");
            assert_eq!(places(&readings(5.0, true)), small, "{shape}");
        }
    }

    #[test]
    fn battery_readings_hide_without_a_battery() {
        let s = Settings::parse("metrics=cpu,battery,batteryPower");
        assert_eq!(groups(&Readings::default(), &s).len(), 1);
        let r = Readings { battery_pct: Some(50.0), ..Default::default() };
        assert_eq!(groups(&r, &s)[1].1.len(), 2);
    }

    #[test]
    fn a_panel_is_one_grid() {
        let r = Readings {
            cpu_pct: Some(3.0),
            temp_needs_admin: true,
            gpu_temp: Some(42.0),
            mem_pct: Some(65.0),
            net_down: Some(4000.0),
            disk_read: Some(250_000.0),
            ..Default::default()
        };
        let measure = |t: &str| 7.0 * t.chars().count() as f32;
        let s = Settings::parse(
            "shape=panel\ndevices=CPU,GPU,RAM,DISK,NET\n\
             metrics=cpu,cpuTemperature,gpu,gpuTemperature,memory,disk,network",
        );
        let (_, _, pieces) = layout(&r, &s, &measure, 1.0);
        let left = |text: &str| pieces.iter().find(|p| p.text == text).expect(text).x;
        // memory is named and stands outside the grid
        assert_eq!(left("3%"), left("–"));
        assert!(left("65%") > left("RAM"));
        assert_eq!(left("admin"), left("42°C"));
        assert_eq!(left("R 250 KB/s"), left("↓4 KB/s"));
    }

    #[test]
    fn memory_shares_one_row_and_is_named() {
        let r = Readings {
            gpu_pct: Some(1.0),
            mem_pct: Some(66.0),
            gpu_mem_pct: Some(3.0),
            ..Default::default()
        };
        let s = Settings::parse("devices=GPU,RAM\nmetrics=gpu,gpuMemory,memory");
        let g = groups(&r, &s);
        let rows: Vec<_> = g
            .iter()
            .map(|(n, c)| (*n, c.iter().map(|c| format!("{}{}", c.tag, c.text)).collect()))
            .collect::<Vec<(&str, Vec<String>)>>();
        assert_eq!(rows[0], ("GPU", vec!["1%".to_string()]));
        assert_eq!(rows[1], ("MEM", vec!["RAM 66%".to_string(), "VRAM 3%".to_string()]));
    }

    #[test]
    fn toggling_keeps_the_usual_order() {
        let mut s = Settings::parse("metrics=cpu,gpu");
        s.toggle("memory");
        s.toggle("uptime");
        s.toggle("gpu");
        assert_eq!(s.metrics, ["cpu", "memory", "uptime"]);
    }

    #[test]
    fn limits_colour_values_and_a_battery_counts_down() {
        let mut s = Settings::parse("metrics=cpu,battery\ncritical.cpu=95");
        let level = |s: &Settings, cpu: f64, battery: f64| {
            let r = Readings {
                cpu_pct: Some(cpu),
                battery_pct: Some(battery),
                ..Default::default()
            };
            let g = groups(&r, s);
            (g[0].1[0].level, g[1].1[0].level)
        };
        assert_eq!(level(&s, 79.0, 21.0), (Level::Normal, Level::Normal));
        assert_eq!(level(&s, 80.0, 20.0), (Level::High, Level::High));
        assert_eq!(level(&s, 96.0, 90.0), (Level::Critical, Level::Normal));
        s.limits.push(("high.cpu".into(), 90.0));
        assert_eq!(level(&s, 80.0, 90.0).0, Level::Normal);
    }

    #[test]
    fn rates_pairs_and_uptime_format() {
        let r = Readings {
            disk_read: Some(2_500_000.0),
            disk_write: Some(4_000.0),
            uptime_secs: Some(90_000.0),
            ..Default::default()
        };
        let g = groups(&r, &Settings::parse("metrics=disk,uptime"));
        assert_eq!((&*g[0].1[0].text, &*g[0].1[1].text), ("R 2.5 MB/s", "W 4 KB/s"));
        assert_eq!(g[1].1[0].text, "1d 1h");
    }
}
