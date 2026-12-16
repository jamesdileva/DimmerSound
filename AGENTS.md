# AGENTS.md — DimmerSound working rules

Rules for any human or AI contributor. Read `architecture.md` + `docs/sprint-roadmap.md` before starting a sprint.

## The sprint ritual (non-negotiable, every sprint)

1. **Plan + Scope** — restate the sprint goal/in/out scope/DoD from `docs/sprint-roadmap.md` before writing code. If scope must change, amend the roadmap first.
2. **Implement** — only the scoped work. No drive-by features from later sprints.
3. **Test + Verify** — run the full gate, then the sprint's manual rows in `docs/test-plan.md`:
   ```powershell
   cargo fmt --check
   cargo clippy --all-targets -- -D warnings
   cargo test
   cargo build --release
   ```
   "It compiles" is not verification. Display/audio claims need manual evidence.
4. **Commit + Push** — one clean commit per sprint on `main`:
   `feat(sprint-N): <summary>` / `fix:` / `docs:` / `chore:`. Push after verify, never before.
5. **Worklog** — append the sprint entry to `WORKLOG.md` (date, scope, verified how, commit hash) in the same commit or immediately after with the hash.

## Hard safety rules (from architecture.md §4 — do not regress)

- **Brightness floor 15%** enforced in code (`clamp`), never trust callers. No path to 0%.
- **Panic reset** `Ctrl+Alt+Home` must always restore 100% brightness + ≤100% volume.
- **Gamma restoration on exit:** `Drop` guard — and note ADR-005: `panic="abort"` disables Drop-on-panic; do not enable it until Sprint 1 decides.
- **No feedback loops:** process-loopback capture must exclude our own PID tree; VB mode captures from the cable and renders only to the physical device.
- **Audio thread:** MMCSS "Pro Audio"; **zero heap allocation** (`Vec`/`String`/format!) in the sample loop.
- **Never bypass resampling:** init WASAPI with `AUTOCONVERTPCM | SRC_DEFAULT_QUALITY`.
- **Device changes:** handle `AUDCLNT_E_DEVICE_INVALIDATED` / `IMMNotificationClient` — drop, back off 250 ms, rebind. Never cache raw COM pointers across device changes.

## Code conventions

- Rust 2021, `windows-rs` only (ADR-004) — no GUI frameworks, no new crates without an ADR note.
- Pure logic (clamps, curves, limiter, config parse) goes in functions unit-tested with the feature (see `docs/test-plan.md`).
- `unsafe` Win32 blocks: keep minimal, comment why each call is safe (pointer lifetime, COM init per thread — every thread that touches COM calls `CoInitializeEx(MULTITHREADED)` and `CoUninitialize`).
- Constants for limits (`MIN_BRIGHTNESS_PCT = 15`, `MAX_VOLUME_PCT = 200`) — no magic numbers in handlers.
- `Cargo.lock` is committed (binary reproducibility). `config.toml` beside the exe is **never** committed (gitignored runtime state).

## Docs conventions

- `architecture.md` = original blueprint (edit only to correct errors, note changes in `docs/decisions.md`).
- Decisions → `docs/decisions.md` (append ADR, don't rewrite history).
- Roadmap changes → `docs/sprint-roadmap.md` (tick boxes as verified, not as intended).
