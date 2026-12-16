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
| 3 | Audio spike: Process Loopback validation | **No-go for boost isolation** (ADR-010); spike archived on branch |
| 4 | Audio boost 101–200% (VB-Audio Cable primary) | Boost pipeline proven via cable route (tone stats, panic restart/stop) |
| 5 | Process Loopback isolation gate | **Conditional pass** (steady-state clean; engagement transient + dedicated listening still required) — ADR-013 |
| 5b | Process Loopback integration (duck-and-compensate) | Real-content listening pass to 200%; VB-Cable fallback retained (ADR-014) |
| 6 | HDR / multi-monitor overlay fallback (Tier 2) | Overlay completes range below driver gamma floor (single-monitor verified; HDR-on/multi-monitor hardware rows deferred to Sprint 8) |
| 7 | Tray icon + fading OSD HUD | Mouse-usable tray UI; visual 100%→200% warning state |
| 8 | Hardening + v0.1.0 release | Device-change/sleep-wake handled; signed-off test matrix; GitHub Release `.exe` |
| 8.1 | Start-on-startup setting (v0.1.1) | HKCU Run toggle verified on/off via tray + registry |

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

## Sprint 3 — Audio spike: Process Loopback validation ⚠️ decision gate ✅

**Goal:** Prove or kill the zero-driver path before building on it. Time-boxed spike (branch `spike/process-loopback`, may be throwaway).

**In scope**
- [x] `ActivateAudioInterfaceAsync` + `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`, `PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE` with own PID.
- [x] Verify: no feedback echo; approach for muting original sessions; behaviour with media apps launching mid-boost; Win10 2004+/Win11 only.
- [x] Recorded **go/no-go ADR-010** in `docs/decisions.md`. **Verdict: NO-GO for boost isolation** (capture/render/self-exclusion all proven; session mute *and* volume-zero both silence the tap — it is post-session-gain). Sprints 4/5 swapped below. Spike archived on branch `spike/process-loopback` (`fa1d0b8`), not merged.

**Evidence (dev machine, external tone processes, 500 ms RMS buckets):** A capture-only: tone RMS 0.212 for 3 s → silence. B capture+render×1.5: tone1 captured, capture silent 2.5–4.5 s after tone1 ended (own render excluded), tone2 launched mid-run captured. C: delayed mute at 2.5 s and (separately) delayed duck-to-zero at 2.5 s both dropped capture RMS 0.212→~0 while the tone kept playing — tap is post-session-volume/mute, so originals cannot be suppressed without suppressing the capture itself.

**DoD:** ADR-010 with evidence ✅; spike archived on branch ✅; roadmap amended ✅.

## Sprint 4 — Audio boost 101–200% (VB-Audio Cable primary) ✅

**Goal:** Real 101–200% audio, clean and crackle-free, via cable routing isolation (ADR-010 swapped this ahead of Process Loopback).

**In scope**
- [x] Classic WASAPI loopback capture on the `CABLE Input` render endpoint → gain `1.01–2.0×` → `tanh()` soft limiter → render to physical output. (Deviation from §7's letter, per ADR-011: the `CABLE Output` *capture* endpoint returns ACCESS_DENIED under microphone privacy on the dev machine — incl. the headset mic as control — while render loopback on `CABLE Input` initializes cleanly, canonical PCM16 + AUTOCONVERT. Same audio, no mic permission needed.)
- [x] Enumerate endpoints by friendly name (`CABLE Input`); graceful error + retry log if cable absent; `routing_mode = "vb_cable"` is now the default; physical render endpoint auto-selected (default unless virtual, else first non-virtual) or pinned via new `output_device` config key.
- [x] Audio worker thread: sleeps at ≤100% (State A, 25 ms poll), MMCSS `AvSetMmThreadCharacteristicsW("Pro Audio")` registered at thread start, no heap allocation in the sample loop (stats log every 5 s only), `AUTOCONVERTPCM | SRC_DEFAULT_QUALITY` on both clients with canonical PCM16/48 kHz (44.1↔48 kHz rig still to verify manually — Sprint 8).
- [x] Volume hotkeys extended to 200% (config `volume_pct` 0–200; panic reset still returns to 100%; `routing_mode = "process_loopback"` caps at 100% with a warning until Sprint 5).
- [x] Unit tests: limiter bounds, gain mapping, volume clamp/step 0–200 (24 tests total).
- [x] Docs: README VB-Cable setup section (install separately — **not bundled**, ADR-011 — set `CABLE Input` as default output, `output_device` pin).
- [x] Friendly-name property strings are released with `PropVariantClear` (manual `CoTaskMemFree` corrupts the heap — observed).

**DoD:** driven verification ✅ — external tone rendered into `CABLE Input` appeared in boost stats (`gain=1.40x peak_recent=0.300`, dropped=0 after partial-packet writes), gain tracked each hotkey step, panic reset stopped the pipeline, re-engagement at 110% restarted it, clean exit while boosting joined the worker (`boost worker: stopped`) with gamma restore. Idle-CPU/under-load rows remain for Sprint 8.

## Sprint 5 — Process Loopback isolation gate ✅ (gate failed)

**Goal:** Prove an original-audio isolation mechanism that does not silence the capture (ADR-010 killed mute/volume-zero). Branch `spike/loopback-isolation` off the Sprint 3 harness.

**In scope**
- [x] **Duck-and-compensate spike:** duck other sessions to 1%/5% (tap is post-gain, so capture scales equally — measured exactly: RMS 0.212→0.00212), compensate ÷F in the gain stage (float capture; compensated RMS restored to 0.318 at ×1.5), periodic re-duck of mid-run sessions, restore on exit.
- [x] **Paper check — APO:** needs a production-signed driver package (INF, admin, Hardware Dev Center signing, loads in audiodg) — incompatible with a portable exe. Rejected.
- [x] **Paper check — per-app routing policy:** undocumented `IAudioPolicyConfigFactory` (build-dependent vtable slots, preference not persisted across relaunch, needs a silent endpoint to route to — circular with VB-Cable). Rejected for v1.
- [x] **Listening gate (amended by ADR-013):** initial "echo audible" verdict was clarified as the *startup* double-onset (tone started before ducking engaged). Two confirmatory delayed-duck runs: steady window = **one clean tone** (owner), with a short crunch at the engagement transition (mid-packet duck + instant ×100 compensation — mitigable by duck-before-start + gain ramp). Owner overall: unsure (speakers suspected). Verdict: **CONDITIONAL PASS** — steady-state isolation proven; shipping blocked on engagement-transient fix + dedicated real-content listening in a 5b integration sprint.

**DoD:** gate ADR-012 recorded, then amended by ADR-013 ✅; both spike branches archived ✅; Process Loopback stays deferred until 5b passes its listening acceptance; VB-Cable remains the supported boost route meantime. No boost code landed on hope.

## Sprint 5b — Process Loopback integration ✅

**Goal:** Ship duck-and-compensate as `routing_mode = "process_loopback"` under ADR-013's conditions, gated on real-content listening.

**In scope**
- [x] Worker loopback pipeline: duck-before-start (30 ms volume ramps), handler-based activation, float32 capture/render, exponential compensation ramp (~100 ms), periodic re-duck of new sessions (record-once tracking), exact restore after stop.
- [x] `process_loopback` ungated (0–200%); `vb_cable` remains default + fallback.
- [x] Real-content acceptance (owner physical keypresses; synthetic keys stopped reaching hotkeys mid-sprint): engage blip only at 100→105, steady clean to 200% (8.4M frames, dropped=0), panic ×2 clean, exit-while-boosting clean (ADR-014).

**Known limitations:** engagement pause/crunch at 100→105 (activation latency; future polish = pre-activated pipeline at 100%); non-default-endpoint sessions not ducked; mid-run apps unducked ≤1 s until re-duck.

**DoD:** listening pass ✅; fallback retained ✅.

## Sprint 6 — HDR / multi-monitor overlay fallback (Tier 2) ✅ (single-monitor verified)

**Goal:** Dimming when gamma is locked (HDR / ACM / Optimus), and below driver gamma floors (dev machine rejects linear ramps <0.50 scale — Sprint 1 / ADR-007; partial Tier 1 range accepted by owner, so this sprint is re-evaluated/descope-able at its planning if HDR testing shows gamma works acceptably).

**In scope**
- [x] Per-monitor failure-driven fallback (no separate DisplayConfig HDR query — gamma rejection is the operative trigger, ADR-015): target ramp → floor ramp (0.50) + overlay → previous gamma + overlay alone. Overlay: borderless `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST` black window, alpha via `SetLayeredWindowAttributes` (`src/overlay.rs`).
- [x] Multi-monitor architecture: `EnumDisplayDevicesW` + `EnumDisplayMonitors`/`MONITORINFOEXW` rects, per-monitor gamma/overlay state, snapshot rollback on partial failure. (Owner has one display — multi-monitor hardware test deferred to Sprint 8.)
- [x] Overlay cleanup on panic-reset (alpha 0 → destroyed), clean exit and `Drop` via `restore_originals` (no leftover black windows); pure fallback/alpha math unit-tested (27 tests).

**DoD:** single-monitor visual pass ✅ — dimmed through the old 65% gamma stop to a near-black 15% floor (overlay-assisted below 65%), panic reset restored instantly (`gamma_ok=true`), exit left screen normal (`gamma restored on exit: true`). HDR-on toggle and multi-monitor rows remain honestly untested (Sprint 8).

## Sprint 7 — Tray icon + OSD HUD ✅

**Goal:** Mouse-friendly, Linux-style feedback.

**In scope**
- [x] `Shell_NotifyIconW` tray icon (embedded generated ICO, dynamic tooltip with brightness/volume/routing) + popup menu (brightness/volume steppers, live routing toggle, panic reset, exit). Menu actions post to the main loop; hidden popup window (not message-only) so menu selection registers; `NIF_SHOWTIP` for Win11 tooltips (ADR-016).
- [x] Fading OSD HUD (bottom-centre of primary work area, ~1.2 s hold+fade): blue ≤100%, amber >100% segment for volume. Shown on hotkey/tray changes and tray double-click.
- [x] `#![windows_subsystem = "windows"]`; diagnostics via `dimmersound.log` beside the exe (`logln!`); CI `--version` smoke asserts on the log file.

**DoD:** owner-driven pass ✅ — tray icon present, hotkey OSDs seen (brightness + amber volume), right-click menu + Volume+ click works, tooltip shows live values, routing toggle switches mode in tooltip/log (loopback pipeline verified capturing real music at ×1.70 that same session), double-click OSD works, tray Exit quits cleanly (`gamma restored on exit: true`, icon removed). Known: synthetic key injection stopped reaching hotkeys this session (environmental; physical input used).

## Sprint 8 — Hardening + v0.1.0 release ✅

**Goal:** Ship the first public `.exe`.

**In scope**
- [x] Device disconnect handling: pipeline error → drop, 250 ms/1 s backoff, re-enumerate + rebind (explicit `AUDCLNT_E_DEVICE_INVALIDATED` logging). Owner unplug test found a stale-endpoint defect (pipeline rebound to monitor while headphones were off and stayed there); fixed with follow-default-output rebinding in loopback mode and retested (returned boosted by itself). Sleep/wake cycle not exercised (same error/rebind path; deferred row).
- [x] Log rotation at 1 MB; stale-overlay cleanup for removed monitors; `CHANGELOG.md` created.
- [x] Test-plan pass recorded in WORKLOG/test-plan: automated gate + owner tests (loopback volume recheck clearly louder to 200%, unplug/replug, panic/exit clean). Deferred rows honestly listed: HDR-on toggle, multi-monitor hardware, sleep/wake, VB 44.1↔48 kHz rig, under-load, read-only-dir launch.
- [x] Measured actuals: exe 353,792 B (<600 KB ✓); idle private RAM 2.0 MB (working set 13.7 MB incl. shared DLLs) ✓ vs <5 MB private aspiration; idle CPU 0.00% (1 core); boosting ~0.94% (1 core).
- [x] Version `0.1.0` (already set), tag `v0.1.0`, GitHub Release with `DimmerSound.exe` + SHA-256 checksum in notes (see `docs/release.md`); SmartScreen/unsigned caveat in notes.

**DoD:** release asset downloadable and smoke-verified from a fresh temp folder ✅ (second-machine run still welcome post-release); README accurate ✅.

## Sprint 8.1 — Start-on-startup setting ✅ (v0.1.1)

**Goal:** Optional launch at sign-in via the standard per-user Run key.

**In scope**
- [x] `start_on_startup` config key (default off), reconciled into `HKCU\...\Run` (`DimmerSound` = quoted exe path) at every startup; tray-menu toggle with checkmark, persisted to config, live-applied (ADR-018).
- [x] Verified by owner: tray toggle on → registry value present + config `true` in log; toggle off→on again both logged; final state left **on** at owner's request. Actual sign-in launch not reboot-tested (registry mechanism is the standard Run key; value verified).

**DoD:** toggle on/off proven via tray + registry query ✅; shipped as v0.1.1.

---

## Explicitly deferred / future

- **Post-v0.1.0 hardening rows:** HDR-on pass, multi-monitor hardware pass, sleep/wake cycle, VB sample-rate mismatch rig, under-load check, read-only-dir launch, second-machine clean run (see test-plan deferred rows).
- Code signing (SmartScreen trust) — post-1.0, needs a cert decision.
- Auto-start on login, per-app volume, microphone boost — only if requested after v0.1.
- Linux/macOS ports — permanently out of scope (Windows-only Win32/WASAPI design).
