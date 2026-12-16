# Test Plan — DimmerSound

Win32 display/audio paths cannot be meaningfully automated in CI.
Strategy: **automated unit tests for pure logic + a manual hardware matrix per sprint.**

## Automated (every sprint, CI on `windows-latest`)

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release   # must produce target\release\DimmerSound.exe
```

Unit-testable logic (add tests with the code, Sprint 1+):
- Brightness clamp: never below 15, never above 100 (incl. 0 / u32::MAX inputs).
- Curve: monotonic increasing; `curve(100) == 1.0`; low-end steps smaller than high-end.
- Gamma ramp generation: 256 entries/channel, values within `0..=65535`, scaled ≤ identity.
- Volume clamp 0..=200; gain mapping 101%→1.01 … 200%→2.00.
- Limiter: for gains 1.0–2.0 and inputs in [-2, 2], `|tanh(in*gain)| < 1.0`; output sign preserved.
- Config round-trip: write `config.toml` → parse → equal values; missing file → defaults.

## Manual matrix (run relevant rows per sprint; record pass/fail + build in WORKLOG)

### Dimmer
- [ ] SDR: `Alt+↓` repeatedly stops at 15% floor; screen stays readable.
- [ ] `Ctrl+Alt+Home` at 15% restores 100% instantly (incl. while a fullscreen app is focused).
- [ ] Clean exit from tray/console restores original gamma (Drop path).
- [ ] HDR on: gamma path fails → overlay dims instead; clicks/scroll pass through; no focus theft.
- [ ] Multi-monitor: all monitors dim; overlay (if used) sized per-monitor, no stray windows on Alt+Tab.
- [ ] Fullscreen game/DirectX: dimming visible (Tier 1) or documented limitation (Tier 2).

### Audio
- [ ] ≤100%: native volume keys behaviour unchanged; Task Manager shows ~0% CPU for DimmerSound.
- [ ] 101–200%: quiet dialogue boosts cleanly; loud peaks compress (no digital crackle).
- [ ] No echo/feedback screech in either routing mode; own process excluded from capture.
- [ ] Sample-rate mismatch rig: cable 44.1 kHz vs output 48 kHz (VB mode) plays at correct pitch.
- [ ] Under load (heavy browser tab / game compiling): no clicks/pops (MMCSS check).
- [ ] Unplug headphones / switch default device mid-boost: stream drops + rebinds, no crash/hang.
- [ ] Sleep → wake with boost active: recovers or exits boost cleanly.
- [ ] Returning to ≤100%: boost worker exits, hardware volume control responsive.

### Lifecycle / config
- [ ] Second launch while running: single instance (no duplicate tray/process controllers).
- [ ] Restart: brightness/volume/mode restored from `config.toml`.
- [ ] Read-only exe folder: config falls back to `%APPDATA%\DimmerSound\`.
- [ ] Kill process mid-dim: document actual gamma state on next launch (Drop cannot run on kill) — Sprint 1 must define expected behaviour, e.g. relaunch restores 100% first.

## Performance spot-checks (Sprint 8, record actuals in WORKLOG)

- [ ] Release exe size (`Get-Item target\release\DimmerSound.exe`).Target: <600 KB.
- [ ] Idle RAM in Task Manager. Target: <5 MB.
- [ ] Idle CPU ≤100% volume / while boosting (short sample). Target: ~0% / negligible.
