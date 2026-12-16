# Work Log — DimmerSound

One entry per sprint, appended **after** test+verify and commit+push.
Newest at the bottom. Include: date, sprint, scope delivered, how verified, commit.

---

## Sprint 0 — Foundation
- **Date:** 2026-12-15
- **Scope:** Architecture suite (`architecture.md` + `docs/requirements.md`, `docs/sprint-roadmap.md`, `docs/decisions.md`, `docs/test-plan.md`, `docs/release.md`), `README.md`, `AGENTS.md`, `WORKLOG.md`, `.gitignore`, MIT `LICENSE`; Cargo scaffold stub producing `DimmerSound.exe`; GitHub Actions CI (fmt/clippy/test/release-build, `windows-latest`); public GitHub repo `DimmerSound`.
- **Decisions:** ADR-001 naming (DimmerSound), ADR-002 MIT/public, ADR-003 Process Loopback primary / VB-Cable fallback (pending Sprint 3 spike), ADR-005 `panic="abort"` flagged open (conflicts with Drop gamma restore), ADR-006 15% floor + `powf(1.6)`.
- **Verified:** `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, `cargo build --release` locally; CI green on `main`; `--version` smoke run of the release exe.
- **Commit:** `db67898091b95e3e935d607e51db792c1b87b58b` — `feat(sprint-0): architecture suite, scaffold exe, CI and public repo foundation`
- **Next:** Sprint 1 — dimmer core (gamma Tier 1) + safety valves. Also resolve ADR-005 (`panic` profile) with size measurements.

---

## Sprint 1 — Dimmer core (Tier 1 gamma) + safety
- **Date:** 2026-12-15
- **Scope:** `src/dimmer.rs` — pure clamp/vcurve/ramp/step logic + `GammaDimmer` (per-monitor `SetDeviceGammaRamp`, original-ramp capture, `Drop` restore, panic-reset forces identity); `src/audio.rs` — native endpoint volume for the panic-reset path only; `src/main.rs` — hotkeys `Alt+↑/↓` (5% steps), `Ctrl+Alt+Home` panic reset, `Ctrl+Alt+Q` clean exit (planning addition so the restore path is exercisable before the Sprint 7 tray). `windows` crate v0.101.0 with minimal features. 8 unit tests.
- **Decisions:** ADR-005 decided by measurement — keep `panic=unwind` (135,168 B) over abort (129,536 B; only 4.2% saving, would break Drop-on-panic). ADR-007 — dev-machine driver rejects linear gamma ramps <0.50× scale (isolated probe, both directions; power-curve ramps accepted but leave whites bright, rejected as mechanism): Tier 1 effective range here is 65%–100% slider, app reports last *applied* %, partial range accepted by owner; full-range/HDR overlay remains Sprint 6 (re-evaluate there).
- **Verified:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (8 passed), `cargo build --release` (exe 135,168 B) locally. Driven-hotkey test (synthetic `Alt+Down`/`Ctrl+Alt+Home`/`Ctrl+Alt+Q`, console log captured): applied 95→65%, rejection at 60% held state at 65% with diagnostics (`monitors_seen=1`), panic reset logged `gamma_ok=true` + volume `ok=true`, post-reset dimming worked, clean exit logged `gamma restored on exit: true`, process exited. Standalone gamma probe confirmed the <0.50× driver rejection threshold (screen restored to identity afterwards).
- **Commit:** `98ff4e2f79f389976819129e9c85f2a4286948fc` — `feat(sprint-1): gamma dimmer core, hotkeys, panic reset and Drop restore`
- **Next:** Sprint 2 — native volume 0–100% hotkeys + `config.toml` persistence + single-instance mutex.

---

## Sprint 2 — Native volume + config + single-instance
- **Date:** 2026-12-15
- **Scope:** `src/config.rs` — flat-schema `config.toml` (brightness/volume/routing mode/remappable hotkeys), tolerant parser with per-line warnings + default fallbacks, serializer, probed exe-dir → `%APPDATA%\DimmerSound\` path resolution; `src/audio.rs` — native volume clamp/step/scalar helpers (0–100 only, >100% can never reach the endpoint); `src/main.rs` — `Ctrl+Alt+↑/↓` volume, config load/apply-on-startup/persist-on-change+exit+panic, single-instance mutex (`Local\DimmerSoundSingleton`, acquired before COM/config). No audio worker yet (Sprint 4). 21 unit tests.
- **Decisions:** ADR-008 hand-rolled config parser, no new crates (serde/toml deferred unless schema grows nesting; plain non-atomic save, corruption-safe via defaults). ADR-009 single-instance semantics (second launch exits; focus-existing deferred to Sprint 7 tray).
- **Verified:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (21 passed), `cargo build --release` (exe 178,176 B). Driven test (15 assertions, synthetic hotkeys + logs + config file): first run created default config; brightness→85% and volume→90% applied via native endpoint; persisted values re-applied on relaunch; second instance exited via mutex while first kept running; panic reset restored/persisted 100%/100% (`gamma_ok=true`, volume `ok=true`); clean-exit gamma restore held; stderr empty throughout. Read-only exe-dir fallback is unit-tested only (real read-only run still manual, noted in test plan).
- **Commit:** `65017c1c2d03c06b9f51bb00aff026628ef7f67b` — `feat(sprint-2): native volume hotkeys, persistent config and single-instance mutex`
- **Next:** Sprint 3 — audio spike: Process Loopback validation (time-boxed go/no-go ADR).

---

## Sprint 3 — Audio spike: Process Loopback validation (decision gate)
- **Date:** 2026-12-15
- **Scope:** Spike harness on branch `spike/process-loopback` (`--loopback-spike`): `ActivateAudioInterfaceAsync` against `VAD\Process_Loopback` with `EXCLUDE_TARGET_PROCESS_TREE` (own PID), explicit PCM16/48 kHz capture init, optional boosted render, optional session mute/duck (immediate or delayed). Activation required a real `IActivateAudioInterfaceCompletionHandler` (null → `E_INVALIDARG`), result extraction inside the callback (`GetActivateResult` pre-completion from the activating thread → `RPC_E_WRONG_THREAD`), and a `CoTaskMemAlloc`'d `VT_BLOB` the caller must not free (double-free corruption otherwise — all recorded in ADR-010). `windows-core` direct dep added on the spike branch only.
- **Evidence:** A (capture-only): external 880 Hz tone captured at RMS 0.212 for 3 s → silence. B (capture+render ×1.5): tone1 captured; capture **silent 2.5–4.5 s** after tone1 ended while boosted render played (self-exclusion proven, no feedback); tone2 launched mid-run captured; 0 dropped frames. C: **delayed mute at 2.5 s** and separately **delayed duck-to-volume-0.0 at 2.5 s** both dropped capture RMS 0.212→~0 while the 10 s tone kept playing — the tap is post-session-volume/mute, so originals cannot be suppressed without suppressing capture.
- **Verdict (ADR-010):** **NO-GO** for Process Loopback as boost route. **VB-Audio Cable becomes Sprint 4 primary** (isolation by routing); Sprints 4/5 swapped in roadmap, requirements FR-6/7 and README updated, ADR-003 superseded. Spike archived on branch, not merged.
- **Verified:** spike branch `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (21 passed), `cargo build --release`; driven tone runs A/B/C2/C3 above with bucket assertions. Main after docs: fmt/test/build green.
- **Commit:** spike `fa1d0b8` on `spike/process-loopback`; decision `e4605a850302f6a7587b57e38bd7b2cce8cf4787` — `docs(sprint-3): ADR-010 no-go for process-loopback isolation, VB-Cable becomes Sprint 4 primary`
- **Next:** Sprint 4 — VB-Audio Cable boost 101–200% (classic loopback capture of `CABLE Output`, MMCSS worker, limiter, volume range to 200, default `routing_mode = "vb_cable"`).

---

## Sprint 4 — Audio boost 101–200% (VB-Audio Cable primary)
- **Date:** 2026-12-15
- **Scope:** `src/audio_boost.rs` — boost worker thread (own COM MTA, MMCSS "Pro Audio", sleeps ≤100%), endpoint discovery by friendly name, canonical PCM16/48 kHz clients with `AUTOCONVERTPCM|SRC_DEFAULT_QUALITY`, gain+`tanh` limiter sample loop (zero allocation; 5 s stats), partial-packet render writes, retry-with-backoff on pipeline errors. `src/audio.rs` — 0–200 clamp/step, boost gain, limiter pure logic. `src/config.rs` — `vb_cable` default, volume range to 200, new `output_device` key (auto physical-endpoint selection + pin). `src/main.rs` — shared atomic state + endpoint lock (serialises pin vs ≤100% writes), >100% hotkeys, panic to 100%, worker join on clean exit, `process_loopback` mode capped at 100% (ADR-010 gate). **VB-Cable is not bundled** (ADR-011: proprietary signed driver/EULA, separate install; app detects it and guides setup in README; ≤100% needs no cable).
- **Key findings:** `CABLE Output` is a *capture* endpoint; every capture endpoint on the dev machine (incl. headset mic control) returns `ACCESS_DENIED` at Initialize (microphone privacy), while **loopback on the `CABLE Input` render endpoint initializes cleanly** — capture uses that (ADR-011). Friendly-name strings need `PropVariantClear` (manual `CoTaskMemFree` = heap corruption, observed). Initial pipeline dropped ~0.2 s of frames; partial-packet writes fixed it (dropped=0 on re-test).
- **Verified:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (24 passed), `cargo build --release` (exe 259,584 B). Driven test (external tone player rendering into `CABLE Input` by name): boost engaged at 105%, gain tracked each step to 140%, stats `gain=1.40x peak_recent=0.300 frames_captured=239520 dropped=0`, panic reset stopped pipeline (`gamma_ok=true, ok=true`), re-engagement at 110% restarted it, clean exit while boosting logged `boost worker: stopped` + gamma restore; config persisted 110%/vb_cable; stderr empty. 44.1↔48 kHz rig, under-load and idle-CPU checks remain Sprint 8 rows.
- **Commit:** `37b925d8a449552c693c5d6237d925fc73fa39a2` — `feat(sprint-4): VB-Cable boost worker to 200% with limiter and endpoint-locked transitions`
- **Next:** Sprint 5 — Process Loopback revisit gate (blocked on a new isolation spike per ADR-010; likely a short research spike or descope decision at planning).

---

## Sprint 5 — Process Loopback isolation gate (failed)
- **Date:** 2026-12-15
- **Scope:** Branch `spike/loopback-isolation` off the Sprint 3 harness: duck-and-compensate experiment — float32 canonical capture/render, other sessions ducked to F=0.01/0.05, gain stage compensates ÷F, periodic re-duck of mid-run sessions, restore on exit. Paper checks: APO (needs production-signed driver package via Hardware Dev Center, admin INF install — incompatible with portable exe) and per-app routing policy (`IAudioPolicyConfigFactory`: undocumented, build-dependent vtable, preference not honoured across relaunches, still needs a silent endpoint to route to).
- **Evidence:** Measurements exact — F=0.01: capture RMS 0.00212 (1% of 0.212 undipped), compensated RMS 0.31765 at ×1.5 (eff_gain 150), silent tails; F=0.05 identical scaled (eff_gain 30). Mid-run tone: re-duck logged `SPIKE_SESSION_DUCKED_NEW`, no loud unducked burst bucket (one anomaly: a bucket at −50 dB comp_rms, consistent with double-duck of the new session — fail-quiet direction, noted for any future revisit). **Listening gate (owner): echo audible → NO-GO.** The −40 dB direct residual against ~20 ms pipeline latency is perceptible despite the maths.
- **Verdict (ADR-012):** Process Loopback deferred indefinitely (Future); VB-Cable (Sprint 4) remains the boost route — so yes, an unblock *would* have removed the VB-Cable need for boost, but no portable mechanism meets the quality bar. Spike branch archived, not merged.
- **Verified:** branch `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (21 passed), `cargo build --release`; driven runs R1/R2/R3 bucket logs above; owner listening verdict recorded. Main docs gate: fmt/test green (24 passed).
- **Commit:** spike `e623369` on `spike/loopback-isolation`; decision `e8c62f4bd63d4609409194ddef00e8d9eefddc31` — `docs(sprint-5): ADR-012 duck-and-compensate fails listening (echo), process loopback deferred indefinitely`
- **Next:** Sprint 6 — HDR/multi-monitor overlay fallback (Tier 2), re-evaluated at planning: dev-machine gamma works to 65% slider (ADR-007 partial range accepted), so Sprint 6 planning must decide overlay scope (HDR-locked machines / below-driver-floor) vs descope.

---

## Sprint 5 amendment — listening verdict re-evaluated (ADR-013)
- **Date:** 2026-12-15
- **Scope:** Owner clarified the original "echo audible" selection: double beep at run starts, single tone after, one very quiet trailing beep in one test. The startup double is the harness timeline (tone plays ~400 ms before ducking engages), not steady echo; the quiet beep matches the R3 double-duck anomaly (bucket RMS 2E-05 = 0.01²). Two confirmatory delayed-duck runs (duck+boost engages at 3 s while tone plays; fresh-named tone exe to avoid Windows per-app persisted-volume compounding, which also surfaced as a harness artifact): data identical/clean — pre-duck RMS 0.21176, post-duck capture 0.00212, compensated 0.31765 steady, dropped=0. Owner: steady window = one clean tone; short crunch at engagement transitions (mid-packet duck + instant ×100 compensation; transition bucket RMS 0.044–0.053); overall unsure, suspects speakers.
- **Verdict (ADR-013):** ADR-012's steady-echo premise does not hold → duck-and-compensate reclassified **CONDITIONAL PASS**. Shipping blocked on a 5b integration fixing: engagement transient (duck before pipeline start + gain ramp), per-pid/exe volume restore correctness (ducking mutates persisted per-app volume; record originals once), and a dedicated real-content listening acceptance. If 5b listening fails, revert to ADR-012 NO-GO. VB-Cable remains supported route until then; a passing 5b would make boost work with no VB-Cable on Win10 21H1+/Win11.
- **Verified:** 2× confirmatory run bucket logs (above); owner steady-state listening statements recorded verbatim in ADR-013 context (paraphrased in commit/docs).
- **Commit:** `f4a78349bf9fc81961fe20ac9856abedea005607` — `docs(sprint-5): ADR-013 amendment - duck-and-compensate conditional pass (steady clean, engagement transient to fix in 5b)`
- **Next:** Sprint 6 planning: choose order — Sprint 5b (Process Loopback integration + listening acceptance) vs Sprint 6 (HDR overlay).

---

## Sprint 5b — Process Loopback integration (duck-and-compensate) ✅
- **Date:** 2026-12-15
- **Scope:** `src/audio_boost.rs` — loopback mode in the boost worker: handler-based `ActivateAudioInterfaceAsync` (own PID tree excluded, `windows-core` now a direct dep for `#[implement]`), sessions ducked to 1% *before* pipeline start with 30 ms volume ramps, float32 capture/render, exponential compensation ramp (~100 ms), periodic re-duck of new sessions (record-once per pid), exact restore after clients stop. `src/main.rs` — `routing_mode = "process_loopback"` ungated to 200%; VB mode/default unchanged as fallback. `src/audio.rs` — limiter gain no longer upper-clamped (compensation up to ×200; tanh bounds output).
- **Acceptance (real music/TV content, owner physical keypresses — synthetic key injection stopped reaching global hotkeys mid-sprint, isolated with a minimal receiver repro; environment, not app):** engagement 100→105% brief pause/crunch (activation latency; subsequent steps smooth), steady playback clean single sound to 200% ("sounding great"), panic ×2 clean (pipeline stopped, sessions restored), exit-while-boosting clean (direct sound returned, sessions restored, gamma restored). Log: ducked 2 sessions, final segment 8,467,680 frames, dropped=0, limiter peaks ~1.0–1.4 pre-limiter on mastered content.
- **Verdict (ADR-014):** ACCEPTED as opt-in mode (default stays `vb_cable`). Known limitations: engagement blip at 100→105 (future polish: pre-activate pipeline at 100%), non-default-endpoint sessions not ducked, mid-run apps unducked ≤1 s until re-duck. Answer to the motivating question: yes — loopback mode needs **no VB-Cable** (Win10 21H1+/11); VB remains fallback by config switch.
- **Verified:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (24 passed), `cargo build --release` (exe 297,472 B); real-content driven test + log evidence above; owner listening verdicts at each phase.
- **Commit:** `1cd48540cfa01d4d52c0d0d6bf12c61170b3e688` — `feat(sprint-5b): process-loopback boost mode (duck-and-compensate, ramped engagement, exact restore)`
- **Next:** Sprint 6 — HDR/multi-monitor overlay fallback (Tier 2), scoped at planning against ADR-007's accepted partial gamma range.

---

## Sprint 6 — Tier 2 overlay fallback (per-monitor)
- **Date:** 2026-12-15
- **Scope:** `src/overlay.rs` — layered click-through black overlay windows (class registration, create/set-alpha/destroy, monitor rects via EnumDisplayMonitors). `src/dimmer.rs` — per-monitor state with fallback chain (target gamma → 0.50 floor gamma + overlay → previous gamma + overlay), pure `fallback_gamma_scale`/`overlay_alpha_for`/`achieved_scale`, snapshot rollback on partial failure, overlays destroyed on restore/reset/exit/Drop. No separate HDR DisplayConfig query (failure-driven trigger, ADR-015). 27 unit tests.
- **Verified:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (27 passed), `cargo build --release` (exe 313,344 B). Owner visual test (physical keypresses; synthetic keys still unreliable this session): Alt+Down dimmed through the old 65% gamma stop to a near-black 15% floor ("basically black out the whole screen"), manually restored; final sequence dim→60% (overlay-assisted success in log), panic reset (`gamma_ok=true`), dim→90%, clean exit (`gamma restored on exit: true`, config saved, process gone). Earlier same-session volume confusion (Ctrl+Alt+Up in VB mode with direct-to-headphones music = silent capture) explained in-test; not a dimming defect.
- **Honestly deferred:** HDR-on toggle not exercised (same fallback path as driver-floor, Sprint 8 row); multi-monitor implemented (enumeration + per-monitor state) but owner has one display — hardware pass deferred; monitor hotplug/resolution-change repositioning is Sprint 8 hardening.
- **Commit:** `da34dbca7649a529f2761c93f87ba9d5141c4a42` — `feat(sprint-6): Tier 2 click-through overlay fallback completes dimming range per-monitor`
- **Next:** Sprint 7 — tray icon + fading OSD HUD; switch to `windows_subsystem`.

---

## Sprint 7 — Tray icon + OSD HUD + windowed subsystem
- **Date:** 2026-12-15
- **Scope:** `src/tray.rs` — NotifyIcon (embedded generated ICO in `assets/dimmersound.ico`, parsed via CreateIconFromResourceEx), hidden popup window wndproc posting menu/OSD requests to the main loop, dynamic tooltip, popup menu (brightness/volume ±, routing toggle live via SharedAudioState mode atomic, panic, exit). `src/osd.rs` — layered click-through HUD at bottom-centre of primary work area (label + bar, blue ≤100%, amber >100% segment for volume; hold 0.8 s + 0.4 s fade via WM_TIMER). Logging: all `println!` → `logln!` → `dimmersound.log` beside exe; `#![windows_subsystem = "windows"]`; `--help` logs + MessageBox; CI `--version` smoke now asserts on the log file. First driven attempt found two real bugs, both fixed and retested: tooltip needs `NIF_SHOWTIP` on Win11; `TrackPopupMenu` selection doesn't register from an `HWND_MESSAGE` owner — switched to a hidden popup window.
- **Verified:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (30 passed), `cargo build --release` (exe 347,136 B); local `--version` log check. Owner-driven: tray icon present, hotkey OSDs seen (brightness + volume), right-click menu Volume+ works after fix, tooltip shows live values and routing mode, routing toggle switched vb_cable→process_loopback→vb_cable in log (loopback pipeline captured real music at ×1.70, peaks ~0.85, dropped=0 during that window — also answering the recurring "volume not going up" confusion: in VB mode with music direct-to-headphones, boost captures silence by design), double-click OSD works, tray Exit clean (worker stopped, gamma restored, icon removed). Note: a smoke-test force-kill once left gamma at 90%; restored immediately with identity-ramp tool + config reset (recorded here so the mistake isn't repeated — never force-kill a dimmed instance).
- **Commit:** `aef61f1d5f915be0ea0982b23f1070aecb9990c1` — `feat(sprint-7): tray icon + menu, OSD HUD, windowed subsystem with file logging`
- **Next:** Sprint 8 — hardening + v0.1.0 release (device-change/sleep-wake, HDR-on + multi-monitor rows if hardware allows, full test-plan pass, size/RAM/CPU actuals, GitHub Release).

---

## Sprint 8 — Hardening + v0.1.0 release ✅
- **Date:** 2026-12-15
- **Scope:** Device-change resilience (pipeline error → backoff → rebind, explicit `AUDCLNT_E_DEVICE_INVALIDATED` logging); loopback follow-default-output rebinding (found by owner's unplug test: pipeline had rebound to the monitor while headphones were off and stayed there — now rebinds when default changes to a different non-virtual endpoint, pinned `output_device` excepted); stale-overlay cleanup for removed monitors; `dimmersound.log` rotation at 1 MB; `CHANGELOG.md` created; README/roadmap/test-plan updated with measured actuals and honest deferred rows.
- **Measured actuals:** exe 353,792 B local release build (<600 KB ✓; published asset 355,328 B after final rebuild); idle private RAM 2.0 MB (working set 13.7 MB incl. shared DLLs); idle CPU 0.00% (1 core); boosting ~0.94% (1 core).
- **Verified:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (30 passed), `cargo build --release`; CI green on the Sprint 8 commit. Owner end-tests: loopback volume recheck clearly louder to 200%; unplug/replug mid-boost — first cycle exposed the stale-endpoint defect (quiet direct only after reconnect), follow-default fix implemented, retest returned boosted by itself with no keypresses (that cycle needed no rebind — device survived — so follow-default path is code-reviewed, not log-triggered; recorded honestly in ADR-017). Deferred rows carried post-v0.1.0: HDR-on toggle pass, multi-monitor hardware pass, sleep/wake cycle, VB 44.1↔48 kHz rig, under-load check, read-only-dir launch, second-machine clean run.
- **Release:** tag `v0.1.0` on `597f74038d0567489062e0885453f0409a2ff862`; GitHub Release https://github.com/jamesdileva/DimmerSound/releases/tag/v0.1.0 with `DimmerSound.exe` (355,328 B, SHA-256 `D53005BAACF9B4F879F77DFFC556A3DE9CE3F95B520388746CBA1C88E0DD41C0` in notes). Asset verified by downloading to a fresh temp folder: hash matches, `--version` runs (exit 0, log line written).
- **Commit:** `597f74038d0567489062e0885453f0409a2ff862` — `feat(sprint-8): hardening (follow-default rebind, log rotation, stale overlay cleanup) for v0.1.0`
- **Next:** Post-v0.1.0 — deferred test-plan rows (HDR-on, multi-monitor, sleep/wake, sample-rate rig, under-load, read-only-dir, second machine), then v0.2 planning from real-world use.

---

## Sprint 8.1 — Start-on-startup setting (v0.1.1)
- **Date:** 2026-12-15
- **Scope:** `start_on_startup` config key (default off) reconciled into `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` at every startup (self-heals moved exe paths, deletes value when off); tray-menu toggle with checkmark (live-applies registry + persists config, reverts on registry failure). New `src/autostart.rs` over `Win32_System_Registry`; version bumped to 0.1.1.
- **Verified:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (31 passed), `cargo build --release`. Owner tray toggles: on → registry `DimmerSound = "C:\Users\j\Projects\DimmerSound\target\release\DimmerSound.exe"` + config `true` + log line; off → value deleted + config `false`; on again (owner's preferred final state, left enabled). Clean exit via Ctrl+Alt+Q (`gamma restored on exit: true`). Actual sign-in launch after reboot not exercised (standard Run-key mechanism, value verified; ADR-018).
- **Release:** tag `v0.1.1` on `911b3478d4c73f1a290bb348346e1d4e44b063f0`; https://github.com/jamesdileva/DimmerSound/releases/tag/v0.1.1 — asset 359,424 B, SHA-256 `7BCB0ECC7AF84C35864837BFE30168889B3BA02D9E55286CF7C63F086C6DDA71`; verified by fresh-folder download (hash match, `--version` exit 0 with log line `DimmerSound 0.1.1`).
- **Commit:** `911b3478d4c73f1a290bb348346e1d4e44b063f0` — `feat(sprint-8.1): start-on-startup setting via HKCU Run key (config + tray toggle)`
- **Next:** Real-world use + deferred test-plan rows as they become testable; v0.2 planning from owner feedback.
- **CI fix (same day):** first Sprint 7 CI runs failed at the smoke step — pwsh doesn't set `$LASTEXITCODE` for GUI-subsystem exes launched with `&` (null ≠ 0 threw). Fixed by `Start-Process -Wait -PassThru` + exit-code check (verified locally: exit 0, log line present). Commit `2b2de2f12a2de626a727ef78a00ce4d088839ce3` — `fix(sprint-7): CI smoke uses Start-Process -Wait for windowed exe exit code`; CI green thereafter.
