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
