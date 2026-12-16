# Changelog

All notable changes to DimmerSound are documented here.
Format follows [Keep a Changelog](https://keepachangelog.com/); versioning is SemVer.

## [0.1.1] — 2026-12-15

### Added

- **Start-on-startup setting** (`start_on_startup` in `config.toml`, tray-menu toggle with checkmark): registers the exe in the per-user `HKCU\...\Run` key so DimmerSound launches at sign-in. Config is the source of truth and is reconciled (self-healing if the exe moves) at every startup. Off by default.

## [0.1.0] — 2026-12-15

First public release: sub-zero screen dimming + 200% volume boost in one portable Windows tray app.

### Added

- **Screen dimmer (15%–100%, hard floor 15%)** — GPU gamma ramp (Tier 1) with exponential curve, plus a click-through layered overlay (Tier 2) that completes the range below driver gamma floors / when gamma is locked (HDR). Original gamma is captured and restored on clean exit; overlays are cleaned up on reset/exit.
- **Volume 0–200%** — native endpoint volume to 100%; above that, software PCM gain with a `tanh` soft limiter and the endpoint pinned at 100%.
  - *VB-Audio Cable route (default):* loopback-captures `CABLE Input`, boosts, renders to your physical output. Cable is a separate user-installed driver (not bundled).
  - *Process-loopback route (`routing_mode = "process_loopback"`):* zero-driver capture of all system audio except DimmerSound itself; other apps are ducked to ~1% while boosting and restored afterwards (duck-and-compensate). No VB-Cable needed (Windows 10 21H1+ / Windows 11).
- **Safety valves:** `Ctrl+Alt+Home` panic reset (100% brightness + 100% volume), 15% brightness floor enforced in code, gamma restoration on exit/`Drop`.
- **UX:** global hotkeys (remappable in `config.toml`), system-tray icon with menu (brightness/volume steppers, routing toggle, panic reset, exit), dynamic tooltip, fading OSD HUD (blue ≤100%, amber above), persistent `config.toml` beside the exe (with `%APPDATA%` fallback), single-instance mutex, `dimmersound.log` diagnostics beside the exe.

### Known limitations

- 100→105% boost engagement has a brief pause/crunch (activation latency); later steps are smooth.
- Process-loopback mode ducks only sessions on the default endpoint; newly launched apps are ducked within ~1 s.
- Overlay cannot brighten a monitor whose gamma is stuck below target (panic reset reports failure there instead of pretending).
- HDR-on and multi-monitor hardware passes pending (fallback path verified via driver-floor on a single display).
- Unsigned exe: Windows SmartScreen may warn on first run.

### Notes

- Builds on a single portable `DimmerSound.exe` (no installer). Rust + `windows-rs` only.
