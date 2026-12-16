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
- [x] SDR (Sprint 1, dev machine): `Alt+↓` dims 100→65% applied; below that the driver rejects ramps <0.50× scale (ADR-007) and the app holds/reports the last applied % (65%). The 15% code floor is clamp-enforced + unit-tested; treat driver floor as machine-specific.
- [x] `Ctrl+Alt+Home` after dimming restores 100% (`gamma_ok=true`) + native volume 100% (`ok=true`) — Sprint 1 driven test.
- [x] Clean exit (`Ctrl+Alt+Q`, Sprint 1) restores original gamma (`gamma restored: true`); `Drop` path also runs on unwind.
- [x] Below driver gamma floor (Sprint 6, owner visual): Alt+Down dims through 65% to a near-black 15% via floor-gamma + overlay; panic reset from dimmed state restores instantly (`gamma_ok=true`); clean exit destroys overlays + restores gamma (`gamma restored: true`).
- [ ] HDR on: gamma path fails → overlay dims instead; clicks/scroll pass through; no focus theft. (Not toggled in Sprint 6 — same fallback path as driver-floor, exercised above; do at Sprint 8.)
- [ ] Multi-monitor: all monitors dim; overlay (if used) sized per-monitor, no stray windows on Alt+Tab. (Architecture implemented Sprint 6; single-display machine — hardware pass deferred.)
- [ ] Fullscreen game/DirectX: dimming visible (Tier 1) or documented limitation (Tier 2).

### Audio
- [x] ≤100% (Sprint 2): `Ctrl+Alt+↓/↑` set the native endpoint (driven test: 100→90% logged `(native endpoint)`). Idle-CPU spot-check deferred to Sprint 8 (no worker thread exists until Sprint 4).
- [x] 101–200% pipeline (Sprint 4 driven test): external tone into `CABLE Input` → boost stats `gain=1.40x peak_recent=0.300` with 0 dropped frames; limiter bounds unit-tested (loud-peak behaviour by construction + listening check still worthwhile at Sprint 8).
- [x] Process Loopback spikes (Sprint 3 + Sprint 5, archived branches): capture/render/self-exclusion proven; session mute/volume-zero silence the tap (ADR-010); duck-and-compensate steady-state clean by measurement and two confirmatory listening runs (one clean tone; crunch only at engagement transitions — duck-before-start + gain ramp required in 5b) → **conditional pass**, dedicated real-content listening still required before shipping the mode (ADR-013). VB route proved no echo/feedback in Sprint 4 driven test.
- [x] Process Loopback real-content acceptance (Sprint 5b, owner physical keypresses): music/TV engaged 100→105% (brief pause/crunch noted), steady clean single sound to 200% (8.4M frames, dropped=0), panic ×2 clean restores, exit-while-boosting clean direct return (ADR-014).
- [ ] Sample-rate mismatch rig: cable 44.1 kHz vs output 48 kHz (VB mode) plays at correct pitch. (Sprint 4)
- [ ] Under load (heavy browser tab / game compiling): no clicks/pops (MMCSS check).
- [x] Unplug/replug headphones mid-boost (Sprint 8, owner): first cycle exposed stale-endpoint rendering to the monitor after rebind (quiet direct only); fixed with follow-default-output rebinding, retest returned boosted by itself with no keypresses (that cycle needed no rebind — device object survived; follow-default path log-untriggered, code-reviewed).
- [ ] Sleep → wake with boost active: recovers or exits boost cleanly. (Deferred — same error/rebind path as unplug; do a real cycle post-v0.1.0.)
- [x] Returning to ≤100% (Sprint 4 driven test): panic reset logged pipeline `stopped`, native volume responsive, and re-raising >100% restarted the pipeline; clean exit while boosting joined the worker.

### Tray / OSD (Sprint 7, owner-driven)
- [x] Tray icon present in notification area; tooltip shows live brightness/volume/routing (needs `NIF_SHOWTIP` on Win11 — fixed after first attempt).
- [x] Hotkey changes pop the fading OSD (brightness blue bar; volume amber beyond 100%); OSD does not steal focus (typing continued with it up).
- [x] Right-click menu: Volume ±/Brightness ± actions take effect, routing toggle flips mode (tooltip + log confirm, loopback pipeline verified capturing music after toggle), Panic reset and Exit work (clean exit logged, icon removed).
- [x] Double-click tray icon pops the OSD with current values.
- [x] Windowed subsystem: no console window; `dimmersound.log` beside exe records startup/hotkeys/pipelines; `--version` verified via log in CI.
- [x] Start-on-startup (Sprint 8.1, owner tray toggles): on → `HKCU\...\Run` value `DimmerSound = "<exe path>"` present + config `start_on_startup = true` + log line; off → value deleted + config `false`; on again final state left on at owner's request. Actual sign-in launch after reboot not exercised (standard Run-key mechanism; value verified).

### Lifecycle / config
- [x] Second launch while running (Sprint 2 driven test): mutex declines it (`already running`), first instance keeps running.
- [x] Restart (Sprint 2 driven test): brightness 85% + volume 90% re-applied from `config.toml` on relaunch; routing mode persists (acted on from Sprint 4/5).
- [ ] Read-only exe folder: config falls back to `%APPDATA%\DimmerSound\` — path-resolution logic unit-tested (Sprint 2); real read-only-dir run still to do manually.
- [x] Kill process mid-dim (Sprint 1 definition): `Drop` cannot run on hard kill; next launch capturing ramps may see the dimmed ramp — recover by relaunch + `Ctrl+Alt+Home`, which forces identity 100% and re-baselines (ADR-007). Tray exit (Sprint 7) removes the console-close kill path.

## Performance spot-checks (Sprint 8, record actuals in WORKLOG)

- [x] Release exe size: **353,792 bytes** (345.5 KiB) — target <600 KB ✅.
- [x] Idle RAM: private memory **2.0 MB** (working set 13.7 MB incl. shared Windows DLL pages) — target <5 MB ✅ on private bytes.
- [x] Idle CPU ≤100%: **0.00%** of one core (10 s sample) ✅; while boosting (VB pipeline): **~0.94%** of one core ✅ negligible.
