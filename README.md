<div align="center">

<img src="docs/icon.png" width="112" height="112" alt="GlassStat icon">

# GlassStat

**A small always-on-top strip of system readings for Windows, drawn as live glass over whatever is behind it**

![Windows 11](https://img.shields.io/badge/Windows-11-0078D4)
![Direct3D 11](https://img.shields.io/badge/Direct3D-11-107C10)
![Rust](https://img.shields.io/badge/Rust-native-DE6428)
[![Licence: MIT](https://img.shields.io/badge/licence-MIT-2ea44f)](LICENSE)

[Tested on](#tested-on) · [Install](#install) · [Use](#use) · [Readings](#readings) · [Build](#build-and-test) · [Credits](#credits)

</div>

![GlassStat in its strip, panel and column shapes, its three styles and the six position presets](docs/glassstat.png)

*Each window is captured separately over a generated desktop and placed on one picture. FPS and CPU temperature need
administrator rights and are not shown.*

## Tested on
Works on Windows 11. Some readings depend on your hardware:

| Reading | Needs |
|---|---|
| Fan speeds | an ASUS laptop |
| CPU temperature | an AMD processor, administrator rights and PawnIO |
| GPU temperature, clock and power | NVIDIA graphics |
| CPU power | tested on AMD only |

Tested on one ASUS laptop with an AMD processor and NVIDIA graphics. Reports from other PCs are welcome.

## Install
Download `glassstat-setup-<version>.exe` from [Releases](https://github.com/Anurodh1122/glassstat/releases) and run it.
It asks for administrator approval once, installs to Program Files and starts with Windows. Running it over an older
install upgrades it.

The plain `glassstat.exe` on the same page runs without installing.

Neither file is code-signed, so Windows SmartScreen will warn: "More info", then "Run anyway".
Uninstall from "Installed apps"; it asks whether to delete your settings too.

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

The setup program needs [Inno Setup](https://jrsoftware.org/isinfo.php) 6.3 or newer and PowerShell 7:

    pwsh installer/notices.ps1
    iscc /DAppVersion=0.6.2 installer/glassstat.iss

The tests need a real graphics card and desktop.

## Credits
Created and maintained by [Anurodh1122](https://github.com/Anurodh1122).

- [Glasswright](https://github.com/Anurodh1122/glasswright): the glass shaders.
- [PawnIO.Modules](https://github.com/namazso/PawnIO.Modules): the CPU temperature module.

## Licence
MIT, see [LICENSE](LICENSE). `vendor/pawnio/AMDFamily17.bin` is from
[PawnIO.Modules](https://github.com/namazso/PawnIO.Modules) and is LGPL-2.1-or-later, see
[vendor/pawnio](vendor/pawnio).
