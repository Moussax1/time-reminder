# Time Reminder

![Time Reminder](branding/dist/horizontal/time-reminder-horizontal-mono-00ff9d-1200.png)

**Native Windows HUD timer and session tracker for PC gamers.**
Built in pure Rust. Zero hooks, zero DLL injection, 388 KB standalone binary.

[Overview](#overview) &bull; [Features](#features) &bull; [Quick Start](#quick-start) &bull; [Controls](#controls) &bull; [CLI Options](#cli-options) &bull; [Configuration](#configuration) &bull; [How It Works](#how-it-works) &bull; [Building from Source](#building-from-source)

---

## Overview

Time Reminder is a background Windows application that briefly flashes a retro 8-bit Split Pod Card over your screen at set intervals. It displays the current digital clock alongside your active gaming session time, helping you keep track of time during immersive full-screen gaming sessions without breaking focus.

<p align="center">
<img src="docs/assets/split-pod-card.png" />
</p>

## Features

- **Safe for Anti-Cheat**: Zero process memory modification, zero DirectX/Vulkan/OpenGL hooking, and no DLL injection. Time Reminder renders through the standard Windows desktop window manager as a click-through layered window.
- **Minimal Resource Footprint**:
  - Binary size: **388 KB** standalone executable (no external runtimes, no extra DLLs).
  - Memory: **< 3 MB RAM** working set.
  - CPU: **0.0%** at idle.
- **Smart Game Detection**: Uses Win32 user notification state (`SHQueryUserNotificationState`) and foreground window bounds to detect full-screen games. Session playtime pauses automatically when you Alt-Tab or close the game.
- **Click-Through HUD**: Rendered with `WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST`. Mouse clicks pass through directly to your game without interrupting input or stealing focus.
- **Custom 8-Bit Software Renderer**: Handcrafted arcade bitmap font rendered into a 32bpp BGRA buffer with antialiased rounded pill corners and slide-in animations.
- **Interactive Retro Settings GUI with Live Preview**: Live on-screen HUD preview that dynamically updates as you configure screen position and clock format in real time, disappearing cleanly when saved or dismissed. Toggle intervals (15m, 30m, 45m, 60m), 12h/24h format, and Windows startup behavior.

<p align="center">
<img src="docs/assets/retro-settings-window.png" />
</p>

## Quick Start

### Download and Run

1. Grab the latest release archive (`time-reminder-v0.2.3-windows-x64.zip`) from the Releases page or [`dist/`](dist/).
2. Extract the folder anywhere on your computer.
3. Double-click `TimeReminder.bat` or run `time-reminder.exe`.

When launched, the reminder card flashes once at the configured screen position to confirm it is active, then sits quietly in your system tray.

### Controls

| Action | How to Trigger |
|---|---|
| **Manual Flash** | Press `Alt + T` anytime (including during full-screen games) |
| **System Tray Menu** | Right-click the hourglass icon in the Windows taskbar tray |
| **Open Settings GUI** | Left-click the tray icon, click **Settings...** in the tray menu, or run `time-reminder.exe --settings` |
| **Reset Session** | Click `[RESET SESSION]` in the Settings GUI or **Reset Session Timer** in the tray menu |
| **Test Notification** | Click **Test Notification** in the tray menu, or run `time-reminder.exe --test-overlay` |
| **Quit** | Click `EXIT APP` in the Settings GUI or **Exit** in the tray menu |

## CLI Options

```cmd
# Run daemon normally
time-reminder.exe

# Flash test overlay for 4 seconds and exit
time-reminder.exe --test-overlay

# Open retro settings dialog directly
time-reminder.exe --settings

# Gracefully stop the running daemon
time-reminder.exe --exit
```

## Configuration

Settings are saved atomically in `config.json` next to `time-reminder.exe`. UTF-8 BOMs are stripped on load, and malformed JSON is backed up to `config.json.bak` instead of being overwritten. You can edit this file directly or use the Settings GUI:

```json
{
  "interval_minutes": 30,
  "display_duration_secs": 4,
  "time_format": "12h",
  "position": "top-center",
  "hotkey": "Alt+T",
  "run_on_startup": false,
  "ignored_processes": [],
  "custom_games": []
}
```

| Field | Options | Default | Description |
|---|---|---|---|
| `interval_minutes` | `15`, `30`, `45`, `60` | `30` | Active gaming time between reminder alerts. |
| `display_duration_secs` | Integer (e.g. `4`) | `4` | How long the reminder card stays visible on screen. |
| `position` | `"top-center"`, `"top-left"`, `"top-right"` | `"top-center"` | Screen anchor location for the overlay. |
| `time_format` | `"12h"`, `"24h"` | `"12h"` | Clock display format (12-hour with AM/PM or 24-hour). |
| `hotkey` | String (e.g. `"Alt+T"`) | `"Alt+T"` | Global hotkey combination to manually trigger the HUD. |
| `run_on_startup` | `true`, `false` | `false` | Automatically launch Time Reminder when Windows boots. |
| `ignored_processes` | Array of names/paths | `[]` | Processes to exclude from full-screen game detection. |
| `custom_games` | Array of names/paths | `[]` | Additional game executables or paths to always track. |

## How It Works

1. **Detection Loop**: On each tick, the tracker checks the foreground window bounds, `SHQueryUserNotificationState`, and the executable path against known game roots (with UWP media exclusions plus `ignored_processes` / `custom_games` overrides). Active keyboard, mouse, and XInput gamepad input advances playtime using clamped monotonic `Instant` deltas (max `5s` per tick), pausing when idle or Alt-Tabbed and resetting automatically after exit or extended inactivity.
2. **Overlay Presentation**: When the target interval elapses, Time Reminder calculates the bounding box on the target display monitor and positions a layered window (`WS_EX_LAYERED`). The window alpha transitions smoothly via cubic easing equations (`ease_out_cubic` on entry, `ease_in_cubic` on exit).
3. **Software Pixel Pipeline**: Software buffers (`PixelBuffer`) are bounds-checked and copied into a reusable pre-multiplied 32bpp DIB section (`LayeredSurface`), drawn via `UpdateLayeredWindow`, and handed off to Desktop Window Manager (DWM) for compositing.

## Building from Source

### Prerequisites

- [Rust toolchain](https://www.rust-lang.org/tools/install) (Rust 1.70+ or 2021 edition)
- Windows 10 or 11 (x86_64)

### Build Commands

```cmd
# Clone the repository
git clone https://github.com/Moussax1/time-reminder.git
cd time-reminder

# Run the test suite (50 unit and integration tests)
cargo test

# Compile optimized release binary
cargo build --release
```

The compiled standalone executable is generated at:
```
target\release\time-reminder.exe
```

## License

This project is licensed under the [MIT License](LICENSE).
