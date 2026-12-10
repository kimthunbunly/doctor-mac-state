# Doctor Mac State

<img src="bundle/AppIcon.png" width="96" align="right" alt="MacState icon">

A tiny macOS menu bar system monitor written in Rust. It looks like the battery
indicator: an icon plus a number, nothing else.

```
[cpu] 12%(52°)   [memorychip] 64%   [internaldrive] 48%
```

- CPU usage with CPU temperature, memory, and disk usage
- Template SF Symbols that follow light/dark mode; monospaced digits so the width doesn't jump
- Numbers turn red above 90% (temperature above 90°C)
- One combined item by default (fits next to the MacBook notch), or separate items
- Click for details: usage, temperature, cores and load, memory breakdown, free disk space,
  and the top 3 apps by CPU and by memory
- Notifications when something **stays** high (not on brief spikes), with the app causing it
- Launch at Login, settings saved, no Dock icon, under 1% CPU of its own

## Requirements

- macOS 14 Sonoma or later (developed on an Apple Silicon M2 Pro; Intel should work via the SMC fallback)
- Rust stable (`rustup` or Homebrew `rust`)
- Xcode Command Line Tools (for `codesign`, `iconutil`, `swift`): `xcode-select --install`

## Build and install

```sh
git clone https://github.com/kimthunbunly/doctor-mac-state.git
cd doctor-mac-state
./scripts/install.sh           # build → /Applications/MacState.app → start
```

Or build without installing:

```sh
./scripts/bundle.sh            # release build → target/MacState.app
open target/MacState.app
```

The app must run as a bundle (`MacState.app`), not via `cargo run`: notifications
and Launch at Login need a bundle identifier. `bundle.sh` signs it ad hoc.

Quit from the menu (**Quit MacState**, ⌘Q) or with `pkill -x macstate`.
Rearrange items with ⌘-drag in the menu bar; macOS remembers the order.

## Menu

```
CPU
  Usage: 23%
  Temperature: 52°C (average of 26 sensors)
  10 cores (6 performance + 4 efficiency)
  Load average: 2.10  1.84  1.60
  Top apps:
      Brave Browser  —  27%
      ...
Memory
  Used: 11.1 GB of 16 GB (70%)
  App 3.6 GB · Wired 4.7 GB · Compressed 2.9 GB
  Top apps:
      Brave Browser  —  3.6 GB
      ...
Disk (Macintosh HD)
  Used: 467.8 GB of 494.4 GB (95%)
  Free: 26.6 GB
──────────
✓ Show CPU
✓ Show Memory
✓ Show Disk
✓ Show Temperature           (shown next to CPU: 12%(52°))
✓ Combine into One Item
──────────
Notifications ▸              CPU / Memory / Disk / Temperature Alerts, Edit Thresholds…
✓ Launch at Login
──────────
Quit MacState         ⌘Q
```

Hold **⌥ Option** while opening the menu to reveal **Send Test Notification**.

## Notifications

On first launch macOS asks for permission. If you missed it: System Settings →
Notifications → MacState.

| Item | Warning               | Critical                 |
|------|-----------------------|--------------------------|
| CPU  | > 90% for 1 minute    | > 95% for 3 minutes      |
| RAM  | > 85% for 1 minute    | > 95% for 1 minute       |
| Disk | > 85% used            | > 95% used / < 5 GB free |
| Temp | > 85°C for 30 seconds | > 95°C for 10 seconds    |

- Brief spikes are ignored: the value must stay above the threshold for the whole time.
- The same alert repeats at most every 15 minutes (disk: once a day), and only after the
  value dropped 10% below the threshold and went high again.
- Critical alerts play a sound; warnings are silent.
- Clicking opens Activity Monitor (Storage settings for disk alerts).
- Change thresholds with **Notifications ▸ Edit Thresholds…**; turn each metric's alerts on/off there too.

Examples: `⚠️ RAM is 92% full — top app: Chrome (3.1 GB)`, `🔥 CPU is hot: 96°C`,
`💾 Disk almost full — only 4.2 GB left`.

## Launch at Login

**Launch at Login** in the menu uses `SMAppService` (macOS 13+). Install to
`/Applications` first (`./scripts/install.sh`). If macOS asks for approval, it opens
System Settings → General → Login Items.

## Settings

Saved in `~/Library/Application Support/MacState/`:

- `config.json`: what to show, combined mode, alert thresholds
- `alert_state.json`: when each alert last fired (so restarts don't re-alert)

```json
{
  "version": 1,
  "combined": true,
  "show": { "cpu": true, "ram": true, "disk": true, "temp": true },
  "alerts": {
    "cooldown_mins": 15.0,
    "disk_cooldown_hours": 24.0,
    "disk_crit_free_gb": 5.0,
    "cpu":  { "enabled": true, "warn": 90.0, "warn_secs": 60.0, "crit": 95.0, "crit_secs": 180.0 },
    "ram":  { "enabled": true, "warn": 85.0, "warn_secs": 60.0, "crit": 95.0, "crit_secs": 60.0 },
    "disk": { "enabled": true, "warn": 85.0, "warn_secs": 0.0,  "crit": 95.0, "crit_secs": 0.0 },
    "temp": { "enabled": true, "warn": 85.0, "warn_secs": 30.0, "crit": 95.0, "crit_secs": 10.0 }
  }
}
```

Reset everything with `rm -rf ~/Library/Application\ Support/MacState`.

## How values are measured

| Item | Source |
|---|---|
| CPU | Total usage from tick deltas (`sysinfo`), every 2 s |
| RAM | `host_statistics64`: app memory (internal − purgeable) + wired + compressed, the same figure as Activity Monitor's "Memory Used" |
| Disk | Volume `/`, "available capacity for important usage" (counts purgeable space as free, like Finder), every 60 s |
| Temperature | Apple Silicon: average of the CPU die sensors from IOKit's HID event system (private API, like Stats); fallback: AppleSMC keys. Hidden if no sensor is found |
| Top apps | `sysinfo` process list grouped by `.app` bundle; memory = `phys_footprint`. Refreshed only while a menu is open (and once a minute) |

Apple has no public temperature API, so the sensor names/keys may change with new
chips or macOS versions; the app then hides temperature instead of crashing.

## Debugging

```sh
# Logs
RUST_LOG=debug target/MacState.app/Contents/MacOS/macstate
# Render the menu bar items to PNGs and log the menu text
MACSTATE_SNAPSHOT=/tmp/macstate-snap target/MacState.app/Contents/MacOS/macstate
# List every temperature sensor and SMC key on this Mac
MACSTATE_SENSORS=1 target/MacState.app/Contents/MacOS/macstate
# Unit tests (alert logic etc.)
cargo test
```

## Project layout

```
src/main.rs            app setup, 2 s timer, wiring
src/menubar.rs         status items, icons, menus
src/details.rs         detail lines shown in the menus
src/alerts.rs          alert state machine (pure, unit-tested)
src/watch.rs           feeds samples to alerts, builds messages, saves alert state
src/notify.rs          UNUserNotificationCenter wrapper
src/settings_ui.rs     Edit Thresholds dialog
src/login.rs           Launch at Login (SMAppService)
src/config.rs          settings load/save
src/metrics/           cpu.rs, ram.rs, disk.rs, procs.rs, temp.rs (+ temp/smc.rs)
bundle/Info.plist      bundle metadata
bundle/AppIcon.icns    app icon (generated by scripts/make_icon.swift)
scripts/bundle.sh      build + bundle + sign
scripts/install.sh     install to /Applications and start
```

## Credits

The measurement approach (RAM formula, temperature sensors and SMC key lists) is
adapted from [Stats](https://github.com/exelban/stats) by Serhiy Mytrovtsiy (MIT).
See [CREDITS](CREDITS).

## License

[MIT](LICENSE)
