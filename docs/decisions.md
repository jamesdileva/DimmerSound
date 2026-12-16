# Architecture Decision Records (ADR)

Lightweight ADR log. New decision = new entry, never rewrite history;
mark superseded entries instead.

## ADR-001 — Project & binary name: DimmerSound

- **Status:** Accepted (Sprint 0)
- **Context:** Folder/repo is `DimmerSound`; `architecture.md` §6 starter used `win-dimmer-boost`.
- **Decision:** Repo `DimmerSound`, crate `dimmer_sound`, binary `DimmerSound.exe` (explicit `[[bin]] name`, ASCII-safe for muscle memory/paths).
- **Consequences:** Ignore the `win-dimmer-boost` name in the old blueprint.

## ADR-002 — Public repo, MIT licence

- **Status:** Accepted (Sprint 0)
- **Decision:** Public GitHub repo, MIT `LICENSE`, `license = "MIT"` in Cargo.toml.
- **Consequences:** Anyone may use/modify/redistribute; no code signing or CLA process for v0.1.

## ADR-003 — Audio routing priority: Process Loopback primary, VB-Cable fallback

- **Status:** Superseded by ADR-010 (Sprint 3 spike verdict)
- **Context:** `architecture.md` supports both modes. Process Loopback (Win10 2004+/Win11) captures all audio except our PID tree — **no VB-Cable install needed**, preserving the zero-installer single-exe goal (NFR-1). VB-Cable is simpler/more robust per-session but requires a separate driver install plus manual default-device switching, which breaks the portable-exe promise as the *only* path.
- **Decision:** Process Loopback is primary (Sprints 3–4); VB-Audio Cable is fallback (Sprint 5). Sprint 3 is a time-boxed go/no-go spike: if loopback proves unreliable on the test machine, swap the order and amend this ADR + roadmap.
- **Consequences:** Minimum OS Win10 2004+ for the primary path (NFR-7).

## ADR-004 — Pure Win32 (`windows-rs`), no GUI framework

- **Status:** Accepted (Sprint 0, from architecture.md)
- **Decision:** Tray/OSD/hotkeys via raw Win32 + `windows` crate; no egui/iced/etc. Keeps size, startup, and dependency surface minimal for a tray utility.
- **Consequences:** More manual HWND/message-loop code; accepted trade-off. Revisit only if OSD/tray scope grows.

## ADR-005 — Release profile: keep `panic = unwind` (measured, Sprint 1)

- **Status:** Decided (Sprint 1, 2026-12-15)
- **Context:** `architecture.md` §6.1 sets `panic = "abort"` for size. But abort does **not** unwind, so `GammaDimmer::drop` (gamma restoration, NFR-4) will not run on the panic path — this undermines a core safety valve.
- **Evidence (Sprint 1 builds, same profile otherwise):** unwind = 135,168 bytes; `panic=abort` (via `RUSTFLAGS`) = 129,536 bytes. Abort saves 5,632 bytes (4.2%) — irrelevant against the <600 KB target, and it forfeits Drop-on-panic.
- **Decision:** Keep default unwind; do **not** set `panic = "abort"`. Revisit only in Sprint 8 if size ever actually threatens the target (with explicit restore-on-error paths designed first).

## ADR-006 — Brightness floor 15%, exponential curve `powf(1.6)`

- **Status:** Accepted (Sprint 0, resolving blueprint inconsistencies)
- **Context:** `architecture.md` §1 says dimming to 10%, §3.1/§6.2 enforce 15%; §5 suggests `powf(1.8)` while §6.2 code uses `powf(1.6)`.
- **Decision:** Hard floor **15%** (code-enforced clamp, FR-1), curve exponent **1.6** initially, tuned manually in Sprint 1/6.

## ADR-007 — Tier 1 driver floor: dev machine rejects linear ramps below 0.50× scale

- **Status:** Accepted (Sprint 1, 2026-12-15); owner accepted partial Tier 1 range
- **Context:** Driven-hotkey testing found `SetDeviceGammaRamp` succeeds down to 65% slider (scale ≈0.50) then returns FALSE (Win32 error 0) for every lower linear ramp. A standalone probe reproduced it exactly: linear scales 1.00→0.50 accepted, 0.45→0.00 rejected, in both directions, exponent or linear, with identity resets between. Power-curve ramps with endpoint 65535 are accepted at any midtone darkness, but leave whites at full brightness (not true dimming) — rejected as the mechanism.
- **Decision:** (1) Tier 1 reports the last *applied* percentage — on total rejection `current_pct` does not advance, so UI/logs never claim dimming that did not happen. (2) The 15% code floor/clamp remains (it governs requests and machines whose drivers accept deeper ramps). (3) Full-range dimming below a driver floor, and dimming where gamma is HDR-locked entirely, remains the Sprint 6 overlay's job; Sprint 6 scope may be descoped at its planning if HDR testing shows Tier 1 suffices.
- **Consequences:** Effective Tier 1 range on the dev machine is 65%–100% slider (0.50–1.00 scale). Panic-reset forces identity (100%), which every tested driver accepts.

## ADR-008 — Config: hand-rolled flat-schema parser, no new crates (Sprint 2)

- **Status:** Accepted (Sprint 2, 2026-12-15)
- **Context:** AGENTS.md forbids new crates without an ADR note. Options were `serde`+`toml` (idiomatic, but adds dependency weight against the <600 KB target for a 9-key schema) vs a small parser for exactly our schema.
- **Decision:** Hand-rolled parser/serializer for a flat `key = value` subset (comments `#`, quoted or bare values). Sections/arrays/dotted keys are unsupported by design. Invalid lines/values warn and fall back to defaults; unknown keys are ignored with a warning. Save is a plain write (not atomic): the file is tiny, loads tolerate corruption by falling back to defaults, and `MoveFileEx` atomic-replace can be added later if corruption is ever observed.
- **Consequences:** `config.toml` must stay flat; if the schema ever grows sections/nesting, revisit this ADR and adopt `serde`/`toml` properly. Exe-dir writability is probed with a create/delete sentinel; fallback is `%APPDATA%\DimmerSound\config.toml` (NFR-6).

## ADR-009 — Single instance: named mutex, second launch exits (Sprint 2)

- **Status:** Accepted (Sprint 2, 2026-12-15)
- **Context:** Two running instances would fight over gamma ramps, endpoint volume, hotkeys, and `config.toml`.
- **Decision:** `CreateMutexW("Local\\DimmerSoundSingleton")` at startup, before COM/config application; handle kept for process lifetime. A second launch detects `ERROR_ALREADY_EXISTS` and exits immediately with a log line. Focusing/signalling the existing instance is deferred to the Sprint 7 tray.
- **Consequences:** `Local\` namespace scopes the mutex to the logon session (per-user, same-user double-click is the case that matters). Mutex creation failure warns and continues unguarded rather than refusing to start.

## ADR-010 — Sprint 3 spike verdict: Process Loopback NO-GO for boost isolation; VB-Cable primary (Sprint 3)

- **Status:** Decided (Sprint 3, 2026-12-15). Supersedes ADR-003 priority. Spike archived on branch `spike/process-loopback` (`fa1d0b8`), not merged.
- **What works (proven on dev machine):** `ActivateAudioInterfaceAsync` with `VAD\Process_Loopback` + `PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE` (own PID); capture of external audio at full fidelity (0.3-amp tone → RMS 0.212 buckets); boosted render to the default endpoint; **self-exclusion** (capture silent while our own boosted render plays — no feedback); apps launching mid-run are captured without reconfiguration. Activation lessons (kept for any revisit): a null completion handler fails with `E_INVALIDARG` — implement `IActivateAudioInterfaceCompletionHandler` (`#[implement]` + `ComObject`), extract the result *inside* the callback (`GetActivateResult` from the activating thread pre-completion → `RPC_E_WRONG_THREAD` 0x8000000E); the virtual device has no mix format (init explicit PCM16 stereo + `LOOPBACK|AUTOCONVERTPCM|SRC_DEFAULT_QUALITY`); the `VT_BLOB` data must be `CoTaskMemAlloc`'d and **not** freed by the caller (empirically: freeing = heap-corruption double-free, API takes ownership).
- **What kills it:** suppressing the original audio. With a tone playing, applying session **mute** at t=2.5 s dropped capture RMS 0.212→~0 within one bucket while the tone continued; applying session **volume 0.0** did exactly the same. The process-loopback tap is post-session-volume/mute, so any gain reduction on originals reduces the capture identically — there is no gain at which originals are inaudible but capture survives (residual direct audio would remain as echo at any nonzero setting).
- **Decision:** Process Loopback is **not** the boost routing mode. **VB-Audio Cable becomes primary** (Sprint 4): isolation by routing (apps play to `CABLE Input`, we capture `CABLE Output`, render boosted to physical) needs no session suppression at all. Process Loopback is deferred behind a future isolation spike (Sprint 5 placeholder; APO/per-app-routing research only if ever revisited).
- **Consequences:** v0.1 boost requires VB-Cable installed + set as default output (documented in README/Sprint 4) — the zero-driver single-exe ideal is deferred, not forgotten. Classic endpoint loopback (Sprint 4) needs none of the async-activation machinery above. `windows-core` became a direct dependency on the spike branch only (for `#[implement]`); main does not carry it unless Sprint 5 reopens.

## ADR-011 — VB-Cable integration: not bundled; capture via `CABLE Input` loopback (Sprint 4)

- **Status:** Accepted (Sprint 4, 2026-12-15)
- **Context:** (1) Boost now needs VB-Audio Virtual Cable — should the driver ship inside our exe? (2) Where to tap the cable audio: the `CABLE Output` *capture* endpoint, or loopback on the `CABLE Input` *render* endpoint?
- **Evidence:** Probes on the dev machine: every `Initialize` on capture endpoints (`CABLE Output` shared/exclusive, all formats, and the headset mic as control) returns `ACCESS_DENIED` (0x80070005) — microphone-privacy behaviour. Loopback `Initialize` on the `CABLE Input` render endpoint with canonical PCM16/48 kHz + `AUTOCONVERTPCM|SRC_DEFAULT_QUALITY` succeeds. Friendly names are full strings (`"CABLE Input (VB-Audio Virtual Cable)"`); property strings must be released with `PropVariantClear` (manual `CoTaskMemFree` → heap corruption, observed twice).
- **Decision:** (1) **VB-Cable is an external, user-installed dependency — never bundled.** Proprietary signed driver, its own licence/EULA, needs admin installation; bundling breaks the portable single-exe design and likely the licence. The app detects the cable, logs a clear setup error and retries if absent; everything ≤100% works without it. (2) **Capture via loopback on `CABLE Input`** (render endpoint), render boosted audio to the physical endpoint (default unless virtual; pinnable via `output_device` config). No microphone permission is needed for this route.
- **Consequences:** Setup requires the user to install VB-Cable once and set `CABLE Input` as the Windows default output for app audio to be captured (direct-to-cable sources also work). If a future Windows version changes capture-endpoint privacy behaviour, the capture endpoint remains a fallback option to revisit.

## ADR-012 — Sprint 5 gate: duck-and-compensate fails listening (echo); Process Loopback deferred indefinitely

- **Status:** Decided (Sprint 5, 2026-12-15). Spike branch `spike/loopback-isolation` (`e623369`) archived, not merged.
- **Candidates examined:** (1) **Duck-and-compensate** — duck other sessions to F (0.01/0.05), capture the post-gain tap, multiply back by 1/F in the gain stage (float capture). Measurements were exact: tone RMS 0.212 → 0.00212 at F=0.01, compensated RMS restored to 0.318 at ×1.5, silent tails at print precision; periodic re-duck caught mid-run sessions. **But the owner's listening verdict was "echo audible"** — the direct residual (1% ≈ −40 dB, delayed against the ~20 ms pipeline) is perceptible. Quality gate failed despite numeric success. (2) **APO-level tap** — rejected on paper: APOs load signed in audiodg (session 0); production use needs a Hardware-Dev-Center-signed driver package installed via INF as admin. Incompatible with a portable exe. (3) **Per-app endpoint routing** (`IAudioPolicyConfigFactory`) — rejected: undocumented, build-dependent vtable layout, persisted preference not honoured across relaunches (needs a watcher), and routing everyone to a silent endpoint still needs a virtual endpoint to route to (circular — VB-Cable already is one, with cleaner capture).
- **Decision:** **NO-GO.** Process Loopback boost is deferred indefinitely (Future section); VB-Audio Cable (Sprint 4) is the supported 101–200% route. No further Process Loopback work without a genuinely new mechanism/API.
- **Consequences:** Answer to "would unblocking remove the VB-Cable need?" — yes for boost on Win10 21H1+/Win11, which is exactly why it was worth gating properly; the gate says the quality bar isn't met by any portable mechanism found. `routing_mode = "process_loopback"` remains a capped-at-100% placeholder (not removed, so config stays forward-compatible).

## ADR-013 — Amendment: duck-and-compensate is a CONDITIONAL PASS (steady-state), shipping blocked on engagement transient + dedicated listening

- **Status:** Amends ADR-012's listening conclusion (Sprint 5 addendum, 2026-12-15). ADR-012's APO/routing rejections stand.
- **What changed:** The owner's initial "echo audible" selection was clarified: a double beep at each run's *start*, then a **single** tone; one run had a very quiet trailing beep. That matches the harness timeline (tone started ~400 ms before the spike ducked sessions: direct onset, then boosted onset), not steady-state echo. Two confirmatory delayed-duck runs (engage at 3 s while tone playing) were then run: bucket data identical and clean (pre-duck RMS 0.212 → post-duck 0.00212, compensated 0.31765 steady, dropped=0). Owner: steady window "one clean tone", with a short **crunch at the engagement moment** (and a smaller one at start) — cause identified in data: session volume drops mid-packet while compensation jumps ×100 in the same instant (transition bucket RMS 0.044–0.053). Owner overall verdict: **unsure** (suspects their speakers exaggerate crunches).
- **Decision:** Reclassify duck-and-compensate from NO-GO to **CONDITIONAL PASS**: steady-state isolation is proven by measurement and by two owner listening runs ("one clean tone"). It does **not** ship on this evidence alone. An integration sprint (5b) must first fix: (1) engagement transient — duck sessions *before* starting the render pipeline and ramp the compensation gain over ~50–100 ms instead of an instant ×100 jump; (2) session-restore correctness — ducking mutates Windows' per-app persisted volume, so originals must be recorded once per pid/exe and restored exactly (the spike's periodic re-collect double-ducked one session to 0.01², heard as the "really quiet beep"); (3) a dedicated listening acceptance with real content (music/dialogue, engage/disengage while playing, best available output) — sine tones through poor speakers are not a shipping bar. If 5b listening fails, revert to ADR-012's NO-GO.
- **Consequences:** Yes — a passing 5b means Process Loopback boost with **no VB-Cable required** (Win10 21H1+/Win11), with VB mode kept as fallback. Until then VB-Cable remains the supported boost route and `process_loopback` stays capped at 100%.

## ADR-014 — Sprint 5b: Process Loopback integration accepted (real-content listening pass), VB-Cable retained as fallback

- **Status:** Accepted (Sprint 5b, 2026-12-15). Satisfies ADR-013's conditions.
- **Implementation:** `routing_mode = "process_loopback"` now runs the boost worker in loopback mode: sessions on the default endpoint are ducked to 1% *before* activation/render (volume ramped over ~30 ms), process-loopback capture (handler-based activation, own PID tree excluded), float32 pipeline with exponential compensation ramp (~100 ms), periodic re-duck of newly launched sessions (tracked pids recorded once — no double-duck), exact restore after clients stop. `windows-core` is now a direct dependency on main (for `#[implement]`).
- **Acceptance evidence (real music/TV content, headphones):** engagement 100→105% produced a brief pause/crunch (activation latency + duck ramp — known blip, subsequent steps smooth; a future polish is pre-activating the pipeline at 100% so crossing is seamless); steady playback clean single sound to 200% (owner: "boosted sounding great"); log: 8.47M frames in final segment, dropped=0 throughout, limiter peaks ~1.0–1.4 pre-limiter; panic reset ×2 clean (pipeline stopped, sessions restored); exit while boosting clean (direct sound returned, sessions restored, gamma restored). Synthetic-key driven tests were environmentally blocked mid-sprint (agent SendInput stopped reaching global hotkeys), so acceptance used the owner's physical keypresses — the more realistic path anyway.
- **Decision:** Ship process-loopback mode as an opt-in routing mode. Default remains `vb_cable` (no engagement blip, no session ducking side effects). If a future regression report shows echo on real content, the fallback is switching the config key back — no code change needed.
- **Consequences:** Boost now has a zero-driver path on Win10 21H1+/Win11 (activation params require build 20348+; older Windows gets a clear activation error and should use VB mode). Known limitations: 100→105 engagement pause/crunch; sessions on non-default endpoints are not ducked (their direct audio remains); mid-run launched apps play unducked for up to ~1 s until re-duck.

## ADR-015 — Sprint 6: Tier 2 overlay completes the dimming range (single-monitor verified)

- **Status:** Accepted (Sprint 6, 2026-12-15)
- **Context:** ADR-007 measured the dev driver rejecting linear gamma ramps below 0.50× (slider ~65%). Sprint 6 adds the click-through layered overlay as the per-monitor fallback: target gamma → floor gamma (0.50) + overlay → previous gamma + overlay alone. Success is per-monitor perceptual achievement with snapshot rollback, preserving Sprint 1's "never claim dimming that didn't happen" semantics.
- **Evidence:** Owner visual test (single monitor): Alt+Down dimmed through the old 65% stop to a near-black 15% floor ("basically black out the whole screen"), Alt+Up restored manually; log shows clean 100→15→100 sweeps with success at every step (60% and below now *applied* via overlay, previously rejected). Final sequence: dim to 60%, panic reset (`gamma_ok=true`), dim to 90%, clean exit (`gamma restored on exit: true`, overlays destroyed, config saved). HDR toggle was **not** exercised (same fallback code path as the driver-floor rejection, but the HDR-on row remains honestly untested); multi-monitor is implemented (per-monitor enumeration/state) but untested on real hardware — owner has one display.
- **Decision:** Ship overlay fallback. No separate HDR DisplayConfig detection: gamma failure per monitor is the operative trigger (overlay covers HDR-locked and driver-floored cases identically). Overlay can only darken further — it cannot brighten a monitor whose gamma is stuck below target (panic reset reports failure there rather than pretending).
- **Consequences:** Full 15–100% range now works on the dev machine. Sprint 8 hardening should add: HDR-on manual pass, multi-monitor pass when hardware allows, monitor hotplug/resolution-change overlay repositioning (rects are fetched per `set_brightness` call, so repositioning mostly follows; stale overlays for removed monitors are destroyed on next application/restore).

## ADR-017 — Sprint 8 hardening + v0.1.0 release decisions

- **Status:** Accepted (Sprint 8, 2026-12-15)
- **Device-change handling:** pipelines already drop on any WASAPI error, back off (250 ms / 1 s fast-fail) and rebind by re-enumerating endpoints. Sprint 8 makes `AUDCLNT_E_DEVICE_INVALIDATED` (0x88890004) explicit in logs instead of adding a full `IMMNotificationClient` — the owner unplug test showed the gap that mattered: after a disconnect/reconnect cycle the pipeline had rebound to the *monitor* (then-default) and stayed there (owner heard only ducked direct audio until panic+re-engage). Fix: loopback mode now checks the default endpoint at each 5 s stats tick and rebinds when it changes to a different non-virtual endpoint (pinned `output_device` opts out). Retest: unplug/replug mid-boost at 200% returned boosted audio by itself; that cycle needed no rebind (same device object survived), so the follow-default path is code-reviewed + gate-tested but not log-triggered — recorded honestly.
- **Log rotation:** `dimmersound.log` rotates once per process at >1 MB to `dimmersound.log.old` (previous file replaced).
- **Measured actuals (vs architecture targets):** exe 353,792 bytes (< 600 KB ✓); idle private memory 2.0 MB (working set 13.7 MB incl. shared Windows DLL pages) vs <5 MB aspiration — private is the honest comparator and passes; idle CPU 0.00% (one core, 10 s sample); boosting (VB pipeline, silent cable) ~0.94% of one core.
- **Release:** `v0.1.0` tagged from the Sprint 8 commit; GitHub Release carries `DimmerSound.exe` + SHA-256 in notes. Unsigned-exe SmartScreen caveat in notes. Deferred rows carried to post-1.0: HDR-on toggle pass, multi-monitor hardware pass, sleep/wake cycle, VB 44.1↔48 kHz rig, under-load check, read-only-dir launch — none block v0.1.0 because every one is either same-code-path-verified or hardware-gated, and the app fails safe (gamma/overlay/session restore) on each.

## ADR-018 — Start-on-startup via HKCU Run key, config as source of truth (Sprint 8.1, v0.1.1)

- **Status:** Accepted (Sprint 8.1, 2026-12-15)
- **Context:** Requested post-v0.1.0 setting to launch DimmerSound at sign-in.
- **Decision:** Standard per-user autostart: value `DimmerSound` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` containing the quoted exe path. No admin, no scheduled task, no service. `start_on_startup` (default false) in `config.toml` is the source of truth: applied at every startup (self-heals registry to the current exe path, deletes the value when off) and toggled live from the tray menu (checkmark, persisted to config). Registry failures log a warning and never block startup or the toggle reverts in the tray path.
- **Consequences:** Moving/deleting the exe while enabled leaves a stale Run value until next launch reconciles it (launching from the new location rewrites it; deleting the value manually is also respected until config is re-applied at next launch — config wins by design, documented here).

## ADR-016 — Sprint 7: tray/OSD architecture, windowed subsystem, file logging

- **Status:** Accepted (Sprint 7, 2026-12-15)
- **Context:** Console subsystem was the diagnostic channel through Sprint 6; tray/OSD need real windows and a message loop that also owns tray callbacks without data races on app state.
- **Decisions:** (1) **Windowed subsystem** (`#![windows_subsystem = "windows"]`): all `println!` diagnostics become `logln!` → `dimmersound.log` beside the exe (timestamped, mutex-guarded append). `--version` logs its line (CI smoke updated to assert on the log file); `--help` logs + MessageBox. (2) **Tray window** is a hidden popup window (not `HWND_MESSAGE` — message-only windows can't reliably foreground for `TrackPopupMenu` item selection, measured: first attempt menu clicks didn't land). Its wndproc touches no app state: right-click posts `WM_TRAY_SHOW_MENU`, double-click posts `WM_TRAY_SHOW_OSD`; the main loop builds the menu from live locals and handles the selection there. Tooltip needs `NIF_SHOWTIP` on Windows 11 (measured: without it, no tooltip). Icon is an embedded generated ICO parsed at runtime (`CreateIconFromResourceEx`). (3) **Routing toggle is live**: mode lives in an atomic on `SharedAudioState`, read per pipeline entry — toggling from the tray takes effect on the next boost entry (a running pipeline finishes in its current mode, by design).
- **Consequences:** No console window ever; `dimmersound.log` is the support artifact (near the exe / CI artefact on failure). Second-launch focus-existing (FR-10 stretch) still not implemented — second launch exits, double-click tray shows OSD instead. Tray/OSD windows are main-thread only, matching overlay ownership.
