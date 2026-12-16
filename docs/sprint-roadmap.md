# Sprint Roadmap — DimmerSound

> Canonical plan. `architecture.md` is the original idea/blueprint doc;
> this file is the executable delivery plan built from it.
> Every sprint follows: **Plan + Scope → Implement → Test + Verify → Commit + Push**.

## Working agreement (every sprint)

1. **Plan + Scope** — state the sprint goal, in-scope / out-of-scope, and Definition of Done (DoD) before coding. Update this file if scope changes.
2. **Implement** — smallest change that meets scope; no unplanned features/start-coding of later sprints.
3. **Test + Verify** — `cargo fmt`, `cargo clippy -D warnings`, `cargo test`, `cargo build --release`; manual checks from `docs/test-plan.md`. A sprint is not done on "it compiles" alone.
4. **Commit + Push** — conventional commit (`feat:`/`fix:`/`chore:`/`docs:`) prefixed with sprint, push to `main`. One sprint = at least one clean, building commit on `main`.
5. **Worklog** — append one entry to `WORKLOG.md` per sprint (date, scope, verified, commit).

## Roadmap overview

| Sprint | Theme | Exit gate |
|---|---|---|
| 0 | Foundation: docs suite, repo, scaffold exe, CI | Release exe builds in CI; public repo pushed |
| 1 | Dimmer core (GPU gamma, Tier 1) + safety valves | Sub-zero dimming on SDR; panic reset + Drop restore proven |
| 2 | Native volume 0–100% + config + single-instance | Hotkeys drive endpoint volume; settings persist across restarts |
| 3 | Audio spike: Process Loopback validation | Go/no-go recorded in `docs/decisions.md` (ADR) |
| 4 | Audio boost 101–200% (Process Loopback) | Boosted audio clean, no feedback/crackle on test machine |
| 5 | VB-Audio Cable fallback mode | Both routing modes selectable in config |
| 6 | HDR / multi-monitor overlay fallback (Tier 2) | Dimming works with HDR on / gamma locked |
| 7 | Tray icon + fading OSD HUD | Mouse-usable tray UI; visual 100%→200% warning state |
| 8 | Hardening + v0.1.0 release | Device-change/sleep-wake handled; signed-off test matrix; GitHub Release `.exe` |

---

## Sprint 0 — Foundation ✅ (this sprint)

**Goal:** Repo, docs suite, and a buildable single `.exe` skeleton. No features yet.

**In scope**
- [x] Architecture suite: `docs/requirements.md`, `docs/sprint-roadmap.md`, `docs/decisions.md`, `docs/test-plan.md`, `docs/release.md`
- [x] `README.md`, `AGENTS.md`, `WORKLOG.md`, `.gitignore`, `LICENSE` (MIT)
- [x] Cargo scaffold stub → `DimmerSound.exe` (`--version` smoke test)
- [x] GitHub Actions CI: fmt + clippy + test + release build on `windows-latest`
- [x] Public GitHub repo `DimmerSound`, initial commit pushed

**Out of scope:** any dimmer/audio Win32 behaviour (Sprint 1+).

**DoD:** `cargo build --release` produces `target\release\DimmerSound.exe`; CI green; repo public.

---

## Sprint 1 — Dimmer core (Tier 1 gamma) + safety ✅

**Goal:** SDR sub-zero dimming below the hardware floor, with no way to lock the user out.

**In scope**
- [x] `GammaDimmer` from `architecture.md` §6.2: `SetDeviceGammaRamp` per active monitor, exponential curve `powf(1.6)` (tunable), hard floor **15%**, steps of 5%.
- [x] Hotkeys: `Alt+↑/↓` brightness. Panic reset: `Ctrl+Alt+Home` → 100% + native volume 1.0.
- [x] `Drop` restoration of the original gamma ramp on clean exit; `panic` profile decided by measurement (ADR-005: keep unwind, abort saves only 4.2%).
- [x] Unit tests: clamp/floor, curve monotonicity, ramp generation bounds (8 tests).
- [x] `Ctrl+Alt+Q` clean-exit hotkey (added in planning: without it the Drop/restore path cannot be exercised until the Sprint 7 tray).

**Out of scope:** HDR overlay (Sprint 6), tray/OSD (Sprint 7), audio boost (Sprint 4).

**DoD:** driven-hotkey verification on the dev machine ✅ — dimming applied 100→65%, panic reset (`gamma_ok=true`, volume `ok=true`), post-reset dimming, clean-exit restore (`gamma restored: true`).

> **Measured driver limit (ADR-007):** the dev machine's driver rejects linear gamma ramps with scale <0.50 (`SetDeviceGammaRamp` → FALSE, Win32 error 0) — reproducible in isolation, direction-independent. Effective Tier 1 range on this machine is therefore **65%–100% slider (0.50–1.00 luminance scale)**; app state reports the last *applied* % on rejection. Partial range accepted by owner; full-range/HDR completion remains Sprint 6 (overlay). Kill-mid-dim recovery: relaunch + `Ctrl+Alt+Home` forces identity (`Drop` cannot run on hard kill — documented in code/test plan).

## Sprint 2 — Native volume + config + single-instance ✅

**Goal:** 0–100% volume feels native; settings survive restart; double-launch is harmless.

**In scope**
- [x] `IAudioEndpointVolume` for 0–100% (`Ctrl+Alt+↑/↓`, 5% steps). No audio worker exists yet (the ≤100% sleeping worker of `architecture.md` §3.2 State A arrives with the Sprint 4 boost pipeline; until then ≤100% is native-only by construction).
- [x] `config.toml` beside the exe (fallback `%APPDATA%\DimmerSound\` if exe dir is read-only — see NFR-6; writability probed): last brightness/volume, routing mode, remappable hotkeys. Hand-rolled flat-schema parser, no new crates (ADR-008). Invalid entries fall back to defaults with warnings.
- [x] Single-instance named mutex (`Local\DimmerSoundSingleton`); second launch exits immediately (focusing the existing instance needs the Sprint 7 tray).
- [x] Unit tests: native volume clamp/step (incl. >100% never reaching endpoint), config parse/serialize round-trip, bindings, path resolution (21 tests total).

**DoD:** driven verification ✅ — fresh run created default config; brightness→85% + volume→90% persisted and re-applied on relaunch; second instance exited via mutex while the first kept running; panic reset restored/persisted 100%/100%; clean-exit gamma restore held. Note: this test changes then restores system volume (90%→100%).

## Sprint 3 — Audio spike: Process Loopback validation ⚠️ decision gate

**Goal:** Prove or kill the zero-driver path before building on it. Time-boxed spike (branch `spike/process-loopback`, may be throwaway).

**In scope**
- `ActivateAudioInterfaceAsync` + `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`, `PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE` with own PID.
- Verify: no feedback echo; approach for muting original sessions; behaviour with media apps launching mid-boost; Win10 2004+/Win11 only.
- Record **go/no-go ADR** in `docs/decisions.md`. No-go ⇒ swap Sprints 4/5 order (VB-Cable first), roadmap amended here.

**DoD:** ADR written with test-machine evidence; spike code either promoted (basis for Sprint 4) or archived on branch.

## Sprint 4 — Audio boost 101–200% (Process Loopback)

**Goal:** Real 101–200% system audio, clean and crackle-free.

**In scope**
- WASAPI capture → gain `1.01–2.0×` → `tanh()` soft limiter → render; hardware locked at 1.0 above 100%.
- MMCSS `AvSetMmThreadCharacteristicsW("Pro Audio")`; no heap allocation in the audio loop.
- `AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | SRC_DEFAULT_QUALITY` (sample-rate safety).
- Unit tests: limiter bounds (`|out| < 1.0` for all inputs/gains), gain mapping.

**DoD:** dialogue/quiet audio boosts cleanly; loud peaks compress not crackle; 0% CPU when ≤100% (Task Manager check); under-load test (heavy browser/game) per test plan.

## Sprint 5 — VB-Audio Cable fallback

**Goal:** Second routing mode for machines where loopback fails or is unavailable.

**In scope**
- Enumerate endpoints, find `CABLE Output` capture → boost → physical output render.
- `routing_mode` in `config.toml` (`ProcessLoopback` | `VbCable`); graceful error if cable absent.
- Docs: README section on setting Windows default output to `CABLE Input`.

**DoD:** both modes work on test machine; switching mode needs no reinstall.

## Sprint 6 — HDR / multi-monitor overlay fallback (Tier 2)

**Goal:** Dimming when gamma is locked (HDR / ACM / Optimus), and below driver gamma floors (dev machine rejects linear ramps <0.50 scale — Sprint 1 / ADR-007; partial Tier 1 range accepted by owner, so this sprint is re-evaluated/descope-able at its planning if HDR testing shows gamma works acceptably).

**In scope**
- Detect `SetDeviceGammaRamp` failure / HDR active (`DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO`) → per-monitor borderless `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW` topmost overlay, alpha via `SetLayeredWindowAttributes`.
- Multi-monitor enumeration (`EnumDisplayDevicesW`/`MONITORINFOEXW`), per-monitor state.
- Overlay cleanup on exit/reset (no leftover black windows).

**DoD:** HDR-on manual check dims via overlay; clicks pass through; fullscreen game check documented.

## Sprint 7 — Tray icon + OSD HUD

**Goal:** Mouse-friendly, Linux-style feedback.

**In scope**
- `Shell_NotifyIconW` tray icon + menu (brightness/volume sliders or steppers, routing mode, exit).
- Fading OSD HUD (bottom-centre, ~1.2 s fade): white/blue 0–100%, amber/orange 101–200%.
- Switch binary to `#![windows_subsystem = "windows"]` (no console) once tray exists.

**DoD:** full control without hotkeys; OSD never steals focus; exit from tray restores gamma + ≤100% volume.

## Sprint 8 — Hardening + v0.1.0 release

**Goal:** Ship the first public `.exe`.

**In scope**
- Device disconnect / sleep-wake: `IMMNotificationClient` or `AUDCLNT_E_DEVICE_INVALIDATED` catch → drop, 250 ms backoff, rebind.
- Full pass of `docs/test-plan.md` matrix; record results in `WORKLOG.md`.
- Measure size/RAM/idle CPU vs targets (<600 KB / <5 MB / 0% idle is the aspiration — record actuals, don't fudge).
- Bump to `0.1.0`, tag `v0.1.0`, GitHub Release with `DimmerSound.exe` + checksum (see `docs/release.md`). Note SmartScreen/unsigned-exe caveat in release notes.

**DoD:** release asset downloadable and runs on a clean-ish VM/second machine; README install/run instructions accurate.

---

## Explicitly deferred / future

- Code signing (SmartScreen trust) — post-1.0, needs a cert decision.
- Auto-start on login, per-app volume, microphone boost — only if requested after v0.1.
- Linux/macOS ports — permanently out of scope (Windows-only Win32/WASAPI design).
