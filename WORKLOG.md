# Work Log — DimmerSound

One entry per sprint, appended **after** test+verify and commit+push.
Newest at the bottom. Include: date, sprint, scope delivered, how verified, commit.

---

## Sprint 0 — Foundation
- **Date:** 2026-12-15
- **Scope:** Architecture suite (`architecture.md` + `docs/requirements.md`, `docs/sprint-roadmap.md`, `docs/decisions.md`, `docs/test-plan.md`, `docs/release.md`), `README.md`, `AGENTS.md`, `WORKLOG.md`, `.gitignore`, MIT `LICENSE`; Cargo scaffold stub producing `DimmerSound.exe`; GitHub Actions CI (fmt/clippy/test/release-build, `windows-latest`); public GitHub repo `DimmerSound`.
- **Decisions:** ADR-001 naming (DimmerSound), ADR-002 MIT/public, ADR-003 Process Loopback primary / VB-Cable fallback (pending Sprint 3 spike), ADR-005 `panic="abort"` flagged open (conflicts with Drop gamma restore), ADR-006 15% floor + `powf(1.6)`.
- **Verified:** `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, `cargo build --release` locally; CI green on `main`; `--version` smoke run of the release exe.
- **Commit:** _(filled in at commit time — initial commit)_
- **Next:** Sprint 1 — dimmer core (gamma Tier 1) + safety valves. Also resolve ADR-005 (`panic` profile) with size measurements.
