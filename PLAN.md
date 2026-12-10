# MacState — Implementation Plan

Rust menu bar system monitor for macOS: icon + number for CPU, RAM, Disk, and Temp,
plus notifications when a value stays high.

- Working name: **MacState**, bundle id **`local.macstate.MacState`** (both easy to change in `bundle/Info.plist` + `config.rs`)
- Target: macOS 14+, Apple Silicon (arm64) first. Dev machine: macOS 26.6, arm64, Rust 1.98.
- Config: `~/Library/Application Support/MacState/config.json` (+ `state.json` for alert timestamps)

---

## 0. Key technical decisions (decide once, used by all steps)

| Topic | Decision | Why |
|---|---|---|
| App loop | `NSApplication` + `setActivationPolicy(Accessory)` + `LSUIElement=true`; one repeating `NSTimer` (2 s) on the main thread | AppKit must be touched on the main thread; a single timer is cheap and simple |
| Cheap sampling | Each tick refreshes **only** CPU + memory. Disk every 30th tick (60 s). Temp every tick (one IOKit call). **Process list is refreshed only** when a menu opens or an alert is about to fire | `sysinfo` process refresh is the most expensive call; doing it every 2 s would break the < 1 % CPU goal |
| CPU % | `sysinfo` `refresh_cpu_usage()` → `global_cpu_usage()` (first sample discarded) | Same approach Stats uses (host_processor_info deltas) |
| RAM % | Call `host_statistics64(HOST_VM_INFO64)` directly (via `libc`/`mach2`): used = app (internal − purgeable) + wired + compressed | Matches Activity Monitor's "Memory Used" (Stats does the same); `sysinfo`'s "used" differs |
| Disk % | `NSURL` resource values on `/`: total capacity + `volumeAvailableCapacityForImportantUsageKey` | `/` is the sealed system snapshot; this key matches what Finder/Settings show (includes purgeable space) |
| Temp | Provider chain: **1)** `IOHIDEventSystemClient` (private, Apple Silicon), **2)** AppleSMC keys (Intel + newer M-chips), **3)** none → hide item | No public API; same approach as Stats' Sensors module |
| Icons | `NSImage::imageWithSystemSymbolName_accessibilityDescription` + `setTemplate(true)`, `imagePosition = ImageLeft` | Template = auto light/dark |
| Number font | `NSFont::monospacedDigitSystemFontOfSize_weight` via attributed title; red = `NSColor::systemRedColor` only when over limit (no color attribute otherwise so it follows the menu bar appearance) | No width jumping |
| Show/hide | `NSStatusItem.setVisible(...)` + `setAutosaveName` | Keeps ⌘-drag order across restarts |
| Notifications | `UNUserNotificationCenter` + an `objc2::define_class!` delegate (`didReceiveNotificationResponse` → open app/URL; `willPresentNotification` → banner) | Required for click handling |
| Launch at login | `SMAppService::mainAppService().register()/unregister()` (`objc2-service-management`) | macOS 13+ API, no helper app |
| Bundle | Shell script `scripts/bundle.sh` (not cargo-bundle): build → assemble `.app` → ad-hoc `codesign -s -` | Full control of Info.plist; ad-hoc signing is enough for local notifications |
| Errors | Never panic on a missing metric: each metric returns `Option<f64>`; `None` → item shows `--` (temp: hidden) | Robustness |

### Crates (use latest versions at implementation time)
`objc2`, `objc2-foundation`, `objc2-app-kit`, `objc2-user-notifications`, `objc2-service-management`,
`block2`, `sysinfo`, `serde`, `serde_json`, `dirs`, `libc` (or `mach2`), `log` + `env_logger`.
IOKit / CoreFoundation: hand-written `extern "C"` + `#[link(name = "IOKit", kind = "framework")]`
(small surface; avoids extra deps).

### Final layout
```
Cargo.toml
build.rs               (optional: embed version)
bundle/Info.plist      (template, version substituted by script)
bundle/AppIcon.icns    (optional)
scripts/bundle.sh      build + bundle + sign  →  target/MacState.app
scripts/install.sh     copy to /Applications, relaunch
src/main.rs            app setup, timer, wiring
src/app.rs             AppState (metrics, config, alert engine) shared on main thread
src/menubar.rs         status items, icons, attributed titles, menus, menu actions
src/metrics/mod.rs     Sample struct, Sampler (owns sysinfo::System)
src/metrics/cpu.rs
src/metrics/ram.rs
src/metrics/disk.rs
src/metrics/temp.rs    provider trait + hid / smc impls
src/metrics/procs.rs   top-N processes by CPU / RAM (on demand)
src/alerts.rs          pure logic, unit-tested, no AppKit
src/notify.rs          UNUserNotificationCenter wrapper + delegate
src/config.rs          Config / State structs, load/save (atomic write)
src/login.rs           SMAppService wrapper
CREDITS                Stats (exelban/stats) MIT notice
README.md
```

---

## Step 1 — Project setup, bundle script, CPU item

**Build**
1. `cargo init --name macstate`; add deps; set `[profile.release] lto = true, opt-level = 3, strip = true`.
2. `bundle/Info.plist`: `CFBundleIdentifier`, `CFBundleName`, `CFBundleExecutable=macstate`,
   `CFBundlePackageType=APPL`, `CFBundleShortVersionString`, `CFBundleVersion`,
   `LSMinimumSystemVersion=14.0`, `LSUIElement=true`, `NSHumanReadableCopyright`.
3. `scripts/bundle.sh`: `cargo build --release` → `target/MacState.app/Contents/{MacOS,Resources}` →
   copy binary + plist → `codesign --force --deep -s - target/MacState.app`.
4. `main.rs`: `MainThreadMarker`, `NSApplication::sharedApplication`, Accessory policy,
   create `Sampler`, create the CPU status item, start 2 s `NSTimer` (block-based), `app.run()`.
5. `menubar.rs`: `StatusItemView { item, kind }` with `update(value: Option<f64>, alert: bool)` →
   attributed title `" 12%"` with monospaced-digit font; template SF Symbol `cpu`.
6. Temporary menu with just **Quit** so the app can be closed.

**Test**
```
./scripts/bundle.sh && open target/MacState.app
```
- `[cpu] NN%` appears, updates every 2 s, no Dock icon, width stable 5%→55%.
- Toggle Light/Dark mode → icon follows.
- `top -pid $(pgrep macstate)` → < 1 % CPU.
- Logs: `target/MacState.app/Contents/MacOS/macstate` run from terminal with `RUST_LOG=debug`.

---

## Step 2 — RAM and Disk items

1. `metrics/ram.rs`: `host_statistics64` → `RamSample { used_bytes, total_bytes, pct }`
   (total from `sysinfo`/`hw.memsize`).
2. `metrics/disk.rs`: `NSURL fileURLWithPath:"/"` → `resourceValuesForKeys` →
   `DiskSample { total, free_important, used_pct }`. Refresh on first tick and every 60 s.
3. Generalize `menubar.rs`: `MetricKind { Cpu, Ram, Disk, Temp }` → symbol name, formatter,
   red threshold. Create items in fixed order (CPU, RAM, Disk; macOS places newest leftmost — create in reverse to get the requested order).

**Test**: rebuild/open; compare RAM % with Activity Monitor → Memory ("Memory Used" / total),
Disk % with Settings → General → Storage (±1 %). Fill disk check: optional `mkfile` of a few GB and watch value after ≤ 60 s.

---

## Step 3 — Click menus, toggles, settings persistence

1. `config.rs`
   ```rust
   struct Config {
     version: u32,
     show: ShowFlags { cpu, ram, disk, temp: bool },
     alerts: AlertConfig { cpu, ram, disk, temp: MetricAlertCfg { enabled, warn, crit, warn_secs, crit_secs } },
     disk_crit_free_gb: f64,          // 5.0
     launch_at_login: bool,
   }
   ```
   `#[serde(default)]` everywhere so old files keep loading; save = write `config.json.tmp` + `rename`.
   Corrupt file → log, back it up as `config.json.bad`, use defaults.
2. Menu per item (built once, contents refreshed in `NSMenuDelegate::menuWillOpen`):
   ```
   RAM: 10.2 GB / 16 GB used            (disabled, info)
   Top apps:  Chrome 3.1 GB · Xcode 2.0 GB · Slack 0.8 GB
   ─────────
   ✓ Show CPU    ✓ Show RAM    ✓ Show Disk    ✓ Show Temp
   ─────────
   Notifications…                        (submenu, Step 4)
   Launch at Login                       (Step 6)
   ─────────
   Quit MacState                 ⌘Q
   ```
   Details: CPU → top 3 by CPU % ; RAM → top 3 by memory ; Disk → "312 GB / 494 GB used, 182 GB free";
   Temp → sensor source + max/avg.
3. Menu actions need an Objective-C target: one `define_class!` `MenuHandler` (NSObject subclass)
   holding an `Rc<RefCell<AppState>>`, selectors `toggleShow:`, `quit:`, etc.; item `tag` = metric id.
4. Guard: hiding the last visible item is not allowed (otherwise the app becomes unreachable) —
   checkbox for the last one is disabled.
5. Process names: group helpers by app where cheap (e.g. "Google Chrome Helper (Renderer)" → parent app name via `NSRunningApplication` for the responsible pid, fallback to process name).

**Test**: open each menu; values match Activity Monitor; toggle items off/on; quit and relaunch →
same items visible; `cat ~/Library/Application\ Support/MacState/config.json`.

---

## Step 4 — Notifications (thresholds, duration, cooldown, reset)

### alerts.rs (pure Rust, no AppKit, injected `Instant`/time → unit-testable)
Per metric × level (warning, critical) a small state machine:

```
Armed ──value > thr──▶ Pending(since)
Pending ──value ≤ thr──▶ Armed                (brief spike ignored)
Pending ──now - since ≥ duration──▶ Fire → Fired(at)
Fired ──value < reset_level──▶ Armed-but-cooling   (reset_level = thr × 0.9)
Armed-but-cooling: may go Pending again, but only fires if now - last_fired ≥ cooldown
```
Rules:
- cooldown 15 min; disk 24 h. **Disk last-fired timestamps persisted in `state.json`** (so a restart doesn't re-alert the same day); others are in memory.
- Disk has no duration (fires on first sample over threshold) and critical also triggers on `free < disk_crit_free_gb`.
- Critical fires → the warning for that metric is marked fired too (no warning after a critical).
  Warning → critical escalation is allowed even inside the warning's cooldown.
- Reset uses 10 % *of the threshold* (CPU 90 → resets below 81 %, Temp 85 °C → below 76.5 °C).
- Thresholds/durations come from `Config` (editable).

Unit tests: spike shorter than duration → no alert; sustained → exactly one; stays high → no repeat;
drops below reset + high again within cooldown → none; after cooldown → fires; escalation; disk once per day.

### notify.rs
- On launch: `requestAuthorizationWithOptions(Alert | Sound)` once; remember result.
- `send(alert: Alert)`: `UNMutableNotificationContent` (title, body, `userInfo["action"] = "activity"|"storage"`),
  `sound = defaultSound` only for critical, identifier = `"{metric}-{level}"` (replaces stale ones).
- Delegate: click → `NSWorkspace` open `/System/Applications/Utilities/Activity Monitor.app`
  or URL `x-apple.systempreferences:com.apple.settings.Storage`; `willPresent` → `[.banner, .sound]`.
- Messages: `⚠️ RAM is 92% full — top app: Chrome (3.1 GB)`, `🔥 CPU is hot: 96°C`,
  `💾 Disk almost full — only 4.2 GB left`, `⚠️ CPU at 97% for 3 min — top app: …`.
  Top app looked up (process refresh) only at fire time.

### Menu
- **Notifications…** submenu: per metric "Enabled" checkbox + "Edit thresholds…" →
  small `NSAlert` with an accessory view of `NSTextField`s (warn %, crit %, durations); validated and saved.
  (Alternative later: open config.json in TextEdit + reload on save.)
- Hidden **Test notification** = alternate menu item shown when holding ⌥ (`setAlternate(true)` + option modifier).
  Sends one warning (silent) and one critical (sound).

**Test**: `cargo test` (alert logic). In the app: hold ⌥ → Test notification → banner appears, click opens
Activity Monitor. Real check: `yes > /dev/null &` × number of cores for > 1 min → CPU warning; `killall yes`.
Lower a threshold temporarily (e.g. RAM warn 30 %) to see it fire after 1 min and not repeat.

> Note: notifications only work from the signed `.app` launched via `open`/Finder — not `cargo run`.

---

## Step 5 — Temperature

`metrics/temp.rs`
```rust
trait TempProvider { fn read_cpu_celsius(&mut self) -> Option<f64>; fn name(&self) -> &str; }
```
1. **HID provider (Apple Silicon)** — private IOKit functions declared via `extern "C"`:
   `IOHIDEventSystemClientCreate`, `IOHIDEventSystemClientSetMatching`
   (`PrimaryUsagePage = 0xff00`, `PrimaryUsage = 5`), `IOHIDEventSystemClientCopyServices`,
   `IOHIDServiceClientCopyProperty("Product")`, `IOHIDServiceClientCopyEvent(type 15 = temperature)`,
   `IOHIDEventGetFloatValue(field 15 << 16)`.
   Pick CPU-related sensors by name (`PMU tdie*`, `pACC MTR Temp*`, `eACC MTR Temp*`); report **max** (or average — decide after viewing real data on this machine). Cache the matched service list; only re-read values each tick.
2. **SMC provider** — open `AppleSMC` service, `IOConnectCallStructMethod` (selector 2) with the SMC param struct;
   read keys by family: Intel `TC0P`/`TC0D`/`TC0E`; Apple Silicon M1–M4+ `Tp01`, `Tp05`, `Tp09`, `Tp0D`, `Tp0T`… (lists from Stats' Sensors module, credited). Decode `flt `, `sp78` types.
3. Startup probe: try HID → SMC; first that returns a plausible value (10–130 °C) wins. None → temp item
   hidden, its "Show Temp" checkbox disabled with "(no sensor found)".
4. Sanity filter: ignore readings outside 0–150 °C; optional 3-sample moving average to avoid flicker.
5. Temp alerts wired in (85 °C/30 s, 95 °C/10 s) — already supported by `alerts.rs`.
6. App must **not** be sandboxed (private IOKit access).

**Test**: compare against `sudo powermetrics --samplers smc -n 1` (or Stats if installed) — within a few °C.
Run CPU stress → temperature rises; stop → falls. Log which provider/sensors were selected (`RUST_LOG=debug`).

---

## Step 6 — Launch at Login, red numbers, polish, README

1. `login.rs`: menu toggle → `register()`/`unregister()`; checkmark reflects `status()` (source of truth,
   not just config). If status is `requiresApproval`, open `SMAppService.openSystemSettingsLoginItems()`.
   Works best when installed in `/Applications` → `scripts/install.sh`.
2. Red numbers: value > 90 (CPU/RAM/Disk %) or > 90 °C → `systemRedColor` (configurable later).
3. Polish:
   - Tooltips on items ("CPU usage"); accessibility descriptions on the SF Symbols.
   - Handle sleep/wake (`NSWorkspaceDidWakeNotification`): reset CPU baseline and alert `Pending` timers.
   - Optional universal binary (`--target x86_64-apple-darwin` + `lipo`) — Intel bonus.
   - App icon (`AppIcon.icns`) for the notification sender.
   - Measure CPU over 10 min with `top`/Instruments; if > 1 %, lower temp polling or cache more.
4. `README.md`: requirements, build (`./scripts/bundle.sh`), install (`./scripts/install.sh`), first-launch
   permission prompt, where config lives, how to reset (`rm -rf ~/Library/Application\ Support/MacState`),
   troubleshooting (notifications not appearing → System Settings → Notifications → MacState).
5. `CREDITS`: Stats by Serhiy Mytrovtsiy — MIT license text; note that RAM/Disk/Sensors approach and
   SMC key lists were adapted from it.

**Test**: install to /Applications, enable Launch at Login, log out/in → app starts. Toggle off → no start.
Push a value over 90 → number turns red, back to normal color when it drops.

---

## Risks / open points
- **Temperature** uses private APIs; sensor names/keys differ per chip (M1/M2 vs M3/M4) and may change with macOS updates. Mitigation: provider chain + hide when nothing found.
- `objc2` crate APIs change between minor versions — pin exact versions in `Cargo.lock` once Step 1 builds.
- Ad-hoc signed apps: macOS may re-ask for notification permission after rebuilds if the signature changes. Fine for personal use; a Developer ID would fix it.
- Accessory apps can't show a normal window easily — threshold editing via `NSAlert` accessory view keeps it simple.
