# GlassStat

A small always-on-top strip of system readings for Windows, drawn as live glass over whatever is behind it.
Native Rust, Direct3D 11 (Vulkan optional).

![GlassStat in its strip, panel and column shapes, its three styles and the six position presets](docs/glassstat.png)

*Each window is captured separately over a generated desktop and placed on one picture. FPS and CPU temperature need
administrator rights and are not shown.*

Built and tested on one laptop: ASUS TUF A15 (Ryzen 7 4800H, GTX 1660 Ti), Windows 11. Fan speeds need the ASUS
driver, and CPU power and temperature paths are AMD-specific. Elsewhere, expect some entries to be missing or greyed.

## Install
1. Download `glassstat.exe` from Releases.
2. Run `glassstat.exe --install` (one approval prompt). It starts with Windows.

The exe is not code-signed, so Windows SmartScreen will warn: "More info", then "Run anyway".
Uninstall from "Installed apps", or with `glassstat.exe --uninstall`.

## Use
- Position presets: top left, top, top right, bottom left, bottom, bottom right, or locked where you put it.
- Drag to move. Right-click the strip or the tray icon for readings, shape, style, position and startup.
- **Alt+S** or "Show stat" switches it off and on.

## Readings
CPU load, temperature, clock, power and fan; RAM; GPU load, memory, temperature, clock, power and fan; FPS; disk;
network; battery; up time. CPU temperature and FPS need administrator rights, and the temperature also needs the
[PawnIO](https://pawnio.eu) driver.

## Settings
`%APPDATA%\GlassStat\glassstat.ini` when installed, else `glassstat.ini` beside the exe.

## Build and test
    cargo build --release
    cargo test --release
    python -I tests/settings_check.py

The tests need a real graphics card and desktop.

## Licence
MIT, see [LICENSE](LICENSE). `vendor/pawnio/AMDFamily17.bin` is from
[PawnIO.Modules](https://github.com/namazso/PawnIO.Modules) and is LGPL-2.1-or-later, see
[vendor/pawnio](vendor/pawnio).
