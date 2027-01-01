# Changelog

## 0.6.4 (2027-01-01)
- CPU temperature was missing on any PC with Windows Sandbox, virtualisation security or Hyper-V on:
  GlassStat took Windows for a virtual machine.
- GPU readings, fan speed and frame rate are retried the same way.
- A graphics card or Windows counter that is not there at the start is looked for again later.
- CPU temperature: a sensor that fails to open, or stops answering, is opened again, after 30 seconds and then less often,
  instead of staying blank until a restart. The log says which step failed.
- Alt+PrtScn and Win+PrtScn work as usual again, and plain PrtScn copies the screen where Windows is set to.
  The strip may be missing from such pictures.
- The plain strip stays under menus, popups and the snip overlay.
- Only the readings on show are read. Reading and capture pause while the PC is locked or the display is off.
- Turning off "Start with Windows" keeps the administrator rights, and an upgrade keeps your choice.
- With administrator rights, folders and output files no longer come from environment variables.
- A rotated screen no longer stalls or restarts the strip.
- Network speed no longer spikes after a reconnect, and some Ryzen X and Threadripper chips no longer read high.
- The log keeps one older file, has dates, and is no longer flooded with "compositor took" lines.
- Smaller fixes: screens unplugged mid-drag, replacing a slow old copy, Intel with another graphics card,
  a small leak.

## 0.6.3 (2026-12-24)
- The glass stays live behind full screen videos and games. It no longer turns into a dark box (which also
  restarted the strip over and over). This uses the GPU while you play.
- The picture comparison no longer waits without a time limit for the graphics card.
- "Always on top" no longer pushes the strip over a screenshot, the tray's hidden icons or Windows' popups.
- Performance menu: "Auto" names the graphics it picks here.
- The log names the capture step that froze, and counts how many pictures of a video reach the glass.
- The log notes when the glass falls behind the screen, to find the cause of a stuck background.

## 0.6.2
- A setup program (`glassstat-setup-0.6.2.exe`, Inno Setup) replaces the exe's own installer. A 0.6.1 install is upgraded.
- The plain `glassstat.exe` only runs: it no longer asks to install, and `--install` / `--uninstall` are removed.
- Setup and uninstall ask a running copy to quit; only one that does not answer in 15 seconds is forced.
- Uninstall keeps the settings unless "Yes" is chosen (No is preselected).

## 0.6.1 (2026-12-22)
- Sensors: every device and driver read (counters, ASUS fans, NVML, drive temperature, battery, CPU
  temperature, fps trace) runs on a worker with a time limit; a stuck one only hides its reading, never freezes
  the strip. The CPU temperature driver is loaded only on AMD Zen CPUs outside a virtual machine. The fps trace
  session is bounded and ended when it fails to open. The release workflow runs the tests without a GPU and
  attaches a SHA-256 file.
- Double-clicking a downloaded glassstat.exe now asks: Install / Run once / Cancel (not asked for installed copies, copies with settings beside them, startup entries or test runs).
- Setup no longer hangs: helper programs (schtasks, reg, powershell) are killed after 15 s; a refused administrator prompt is reported; the copy is retried while the old exe exits; the FPS trace session is ended when other copies are stopped.
- Glass: after a screenshot the strip could keep a picture of itself and old text inside the glass; fixed. A picture
  that could not be copied is asked for again, and live capture is retried after a passing failure.
- A hung graphics driver: the plain strip takes over (one draw stuck for 8 s, or no draw 20 s after the start).
- Starting GlassStat again shows a hidden installed strip; the tray icon returns after Explorer restarts.
- Install removes a leftover startup entry of a portable copy; uninstall also works from a copy run elsewhere. A portable copy's startup entry carries `--portable`.

## 0.6.0 (2026-12-18)
- The glass is the Glasswright engine's shaders.
- The icon is rust-coloured, and the README shows it.
- The exe no longer needs the Visual C++ runtime, so it starts on a fresh Windows.
- Renamed from win-stats to GlassStat (`glassstat.exe`). `--install` carries over the settings of a win-stats
  install and removes it. Test variables are now `GLASSSTAT_*`.
- The glass could still keep an old picture with nothing logged. The screen copy is now started afresh every
  5 s, and a hung capture thread restarts the strip.

## 0.5.2 (2026-12-18)
- If no picture of the screen behind arrives for a few seconds (the glass then showed an old one), the strip
  restarts itself and logs where capture was stuck. The cause of the stall is not known yet.

## 0.5.1 (2026-12-18)
- The shortcut is Alt+S (Alt+R belongs to the NVIDIA overlay). "Show stat" sits next to Exit.
- The exe has the strip's icon, so the Start menu and "Installed apps" show it.

## 0.5.0 (2026-12-18)
- `--install` / `--uninstall`: copies to Program Files, Start menu and Installed apps entries, and a logon
  task with full rights, so Windows asks for approval once. Settings of that copy are in `%APPDATA%\win-stats`.
- "Show strip" in the menu and Alt+Shift+R (`hotkey=`) switch the strip off and on; off, the tray icon is
  grey and nothing is captured or read.
- "Start with Windows" in the menu.

## 0.4.2 (2026-12-18)
- Menu entries for hardware this PC does not have are greyed, as battery ones already were: NVIDIA
  readings, ASUS fans, AMD CPU temperature, and the AMD/NVIDIA choices under Performance.
- Tests recompile the shaders only when their source, settings or files changed
  (`WINSTATS_FXC=1` forces it).

## 0.4.1 (2026-12-18)
- The right-click and tray menu is dark.

## 0.4.0 (2026-12-18)
- The Direct3D 11 renderer (0.3.7 below) is merged in and is the default. Right-click > Performance picks
  "Direct3D 11" or "Vulkan"; the strip restarts to change. Both draw the same pixels.
- The horizontal strip has less space between readings.

## 0.3.7 (2026-12-16)
- Audit fixes: no read past the text buffer after a failed resize; a second lost graphics device falls back
  to wgpu; a timed-out GPU wait no longer cuts the next one short.
- Light look: white text with a soft dark rim, so it reads over bright and dark windows.
- "Always on top" now holds (the strip raises itself again each reading), and the dock's edge bleed.
- Includes 0.3.6 (the dock's preset).
- Direct3D 11 renderer (`renderer=d3d11`, default; `renderer=wgpu` keeps the old one): the screen behind
  the strip stays on the GPU when the strip's screen is driven by the drawing GPU. Same shaders (translated
  by naga), pixel-identical frames. Falls back to wgpu if Direct3D 11 cannot start.
- Less CPU with things moving behind (fixes 0.3.5's rise): unchanged capture regions, such as the strip's own
  presents, are found on the GPU and no longer read back to memory.

## 0.3.9 (2026-12-18)
- Removed "Dark: keep the dock's look" (`dock_look`), which was not asked for.
- Style "Frosted" is now called "Regular". Style: Glass, Regular, Translucent.
- The rim light no longer steps along the corners: it is averaged over each pixel (same as before at 3x).

## 0.3.8 (2026-12-18)
- Where the dock is dark, the strip has a measured glass: clear, or the
  regular one with Style > Frosted. Style > "Dark: keep the dock's look" (`dock_look`) brings the old
  look back. The light look and `apple = off` are as before. Corner outline unchanged.
- The Direct3D copy (`wip\d3d11`, 0.3.7) does not have this yet.

## 0.3.6 (2026-12-16)
- Light look: white text with a soft dark rim, so it reads over bright and dark windows.
- "Always on top" now holds: the glass strip raises itself again each reading, so windows that were put
  on top later no longer stay above it.
- The dock preset has an edge bleed, which the dock itself does not use. Corners stay as before.
- The tray icon is the strip's own (three level bars) instead of the generic Windows one.
- `apple = on` follows the Windows taskbar theme as the dock does; `dark` and `light` also work. The
  light look keeps white text.
- `apple = on` in the dock's settings now gives the strip the dock's fitted preset (dark), as the
  dock has it. The bend and tint sliders do not apply to it, as in the dock.

## 0.3.5 (2026-12-16)
- Copies only what changed (or only the strip's area while much of the screen is moving), one GPU
  submit a frame, screen capture only where a strip is, and a restart after a lost graphics device.

## 0.3.4 (2026-12-16)
- A drag whose button release went elsewhere (lock screen, UAC) now ends on the next reading.
- Auto chooses the GPU from the saved screen, not the window's outer corner.
- No restart while a screen is briefly unknown during a display change.
- The screen capture is kept 3 s after a pause, so a drag no longer reopens every output.
- Dragging waits for the strip's own screen too (screens with different refresh rates).
- A log beside the settings file records stalls; `WINSTATS_TIMING=1` adds stage timings.

## 0.3.3 (2026-12-16)
- Dragging: the glass no longer lags a frame behind the strip on quick moves.

## 0.3.2 (2026-12-16)
- Dragging is done by the strip itself: each step draws the glass for the new spot, waits for the GPU,
  then moves the window, so picture and window arrive together (no trailing).
- The screen picture for a drag is taken only once the pointer passes the drag threshold (not on a click);
  the live capture sleeps while dragged.
- New pixels behind a strip at rest are drawn without layout, screen listing or full-screen checks.
- The screens are read once per move, not at every step of a keyboard/Windows move.

## 0.3.1 (2026-12-16)
- Capture as the dock app does: only the area behind the strip, one screen snapshot while dragged.

## 0.3.0 (2026-12-16)
- Performance menu: Auto (the GPU that drives the screen; stops copying the screen behind
  full-screen apps), AMD, NVIDIA.
- System and graphics memory share a "MEM" row. The order-lock hint is gone.
- Devices with one reading (RAM, network, FPS, up time) are a single menu entry.

## 0.2.1 (2026-12-16)
- Panel is one left-aligned grid. GPU memory in percent; battery power says "in" or "out"; "–" for a
  powered-down GPU.
- Shorter menu: opacity under Translucent, Position as Free, Lock, Top, Bottom; hint on "Lock device order".

- Position holds lock too: free, locked where it is, or six presets. Stays inside the screen,
  works across monitors, returns to a reconnected monitor, and shrinks to fit.
- Glass no longer trails while dragged. "Glass bend" removed: the dock's values only.
- Aligned columns, same reading order for CPU and GPU, "Up time", "asleep", no RAM "Used".
- Battery hidden and greyed out without a battery (`WINSTATS_FAKE_BATTERY` to preview).

## 0.1.1 (2026-12-15)
- A master switch per device; devices show in the order switched on.
- "Lock device order": off and on again keeps a device's place.
- Style: liquid glass, frosted blur, translucent. Position presets (top/bottom, left/middle/right).
- Shapes: strip, panel, column. Glass bend: as the dock, strong, maximum.
- The menu stays open while ticking; changes apply when it closes.
- PrtScn and Win+Shift+S include the glass strip; no title-bar flash on click.
- Missing readings say why ("admin", "off"); an idle but awake dGPU is read every 20 s.
- "Run as administrator": CPU temperature (PawnIO) and FPS.
- Strip size in the menu (100-250%).
- Tray icon with the same menu, so the settings stay reachable with click-through on.
- Fixed: glass strip taking focus or staying off-screen; plain strip not always on top.

## 0.1.0 (2026-12-15)
- Stat strip: CPU, RAM, GPU, both fans, disk, network, battery, uptime.
- Liquid-glass pane (the dock app's engine) or light GDI strip.
- Right-click menu: readings, always on top, lock, click-through, opacity (light strip).
- Glass look is the dock app's own, followed live.
