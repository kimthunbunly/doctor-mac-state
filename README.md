# Doctor Mac State

A tiny macOS menu bar system monitor written in Rust. It looks like the battery
indicator: an icon plus a number, nothing else.

```
[cpu] 12%   [memorychip] 64%   [internaldrive] 48%   [thermometer] 52°
```

- Template SF Symbols that follow light/dark mode
- Monospaced digits, so the width doesn't jump when numbers change
- Numbers turn red above 90%
- One combined item by default (fits next to the MacBook notch), or separate items
- Click for details: usage, cores and load, memory breakdown, free disk space,
  and the top 3 apps by CPU and by memory
- Show/hide each metric; settings are saved
- No Dock icon, low CPU use of its own

## Status

| Step | Feature | State |
|---|---|---|
| 1 | Project setup, `.app` bundle script, CPU item | ✅ done |
| 2 | RAM and Disk items, detail lines in menus | ✅ done |
| 3 | Top apps in menus, show/hide toggles, combined item, saved settings | ✅ done |
| 4 | Notifications (thresholds, duration, cooldown) | ⏳ next |
| 5 | CPU temperature (Apple Silicon sensors, SMC fallback) | planned |
| 6 | Launch at Login, polish | planned |

See [PLAN.md](PLAN.md) for the full design.

## Requirements

- macOS 14 Sonoma or later (developed on Apple Silicon)
- Rust stable (`rustup` or Homebrew `rust`)
- Xcode Command Line Tools (for `codesign`): `xcode-select --install`

## Build

```sh
git clone https://github.com/kimthunbunly/doctor-mac-state.git
cd doctor-mac-state
./scripts/bundle.sh            # release build → target/MacState.app
```

The script builds the binary, wraps it in an `.app` bundle with `bundle/Info.plist`
(`LSUIElement` = no Dock icon), and signs it ad hoc. Notifications (coming in Step 4)
only work when the app runs as a bundle, not via `cargo run`.

## Run

```sh
open target/MacState.app
```

Quit from any item's menu (**Quit MacState**, ⌘Q) or with `pkill -x macstate`.

To see logs, run the binary inside the bundle from a terminal:

```sh
RUST_LOG=debug target/MacState.app/Contents/MacOS/macstate
```

## Install

```sh
pkill -x macstate; cp -R target/MacState.app /Applications/ && open /Applications/MacState.app
```

Rearrange the items with ⌘-drag in the menu bar; macOS remembers the order.

## Menu

Click the item to see details and settings:

```
CPU
  Usage: 23%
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
✓ Combine into One Item
──────────
Quit MacState                 ⌘Q
```

Top apps group helper processes under their app (all "Google Chrome Helper"
processes count as "Google Chrome"). Memory is the app's footprint, like the
Memory column in Activity Monitor.

## Settings

Saved to `~/Library/Application Support/MacState/config.json`:

```json
{
  "version": 1,
  "combined": true,
  "show": { "cpu": true, "ram": true, "disk": true }
}
```

Reset everything with `rm -rf ~/Library/Application\ Support/MacState`.

## Debugging

```sh
# Render the menu bar items to PNGs and log the menu text
MACSTATE_SNAPSHOT=/tmp/macstate-snap RUST_LOG=debug target/MacState.app/Contents/MacOS/macstate
```

## How values are measured

| Item | Source |
|---|---|
| CPU | Total usage from tick deltas (`sysinfo`), sampled every 2 s |
| RAM | `host_statistics64`: app memory (internal − purgeable) + wired + compressed, the same figure as Activity Monitor's "Memory Used" |
| Disk | Volume `/`, "available capacity for important usage" (counts purgeable space as free, like Finder), read every 60 s |

## Project layout

```
src/main.rs          app setup, 2 s timer
src/menubar.rs       status items, icons, menus
src/details.rs       detail lines shown in the menus
src/config.rs        settings load/save
src/metrics/         cpu.rs, ram.rs, disk.rs, procs.rs (top apps)
bundle/Info.plist    bundle metadata
scripts/bundle.sh    build + bundle + sign
```

## Credits

The measurement approach is informed by [Stats](https://github.com/exelban/stats)
by Serhiy Mytrovtsiy (MIT). See [CREDITS](CREDITS).
