# Release Process — DimmerSound

Goal: every release is one portable `DimmerSound.exe` from a GitHub Release. No installer, ever (unless a future ADR says otherwise).

## Versioning

- SemVer (`MAJOR.MINOR.PATCH`) in `Cargo.toml`; `0.x` until v1.0.
- `Cargo.lock` is committed (this is a binary — reproducible builds matter).

## Build locally

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
# artefact: target\release\DimmerSound.exe
```

Release profile (measure, then tune — see ADR-005):
`opt-level="z"`, `lto=true`, `codegen-units=1`, `strip=true`. Size/RAM/CPU actuals get recorded in WORKLOG at release time; targets are in `docs/requirements.md` (NFR-2/3).

## Release checklist

1. All sprints in scope complete; `docs/test-plan.md` matrix passed and recorded in `WORKLOG.md`.
2. Bump `version` in `Cargo.toml`; update `CHANGELOG.md` (create at first release).
3. `cargo build --release`; smoke-run the exe on the dev machine.
4. Commit `release: vX.Y.Z`, push, tag: `git tag vX.Y.Z; git push origin vX.Y.Z`.
5. GitHub Release from the tag:
   - Asset: `DimmerSound.exe` (CI-built or locally built — state which).
   - SHA-256 checksum in release notes: `Get-FileHash target\release\DimmerSound.exe -Algorithm SHA256`.
   - Notes: features, known limitations (HDR, unsigned exe/SmartScreen warning, min Windows version), routing-mode setup (incl. VB-Cable steps if applicable).
6. Verify the downloaded asset runs standalone (fresh folder, no `config.toml`).

## CI

`.github/workflows/ci.yml` runs fmt/clippy/test/release-build on `windows-latest` for every push/PR and uploads the exe as a workflow artefact. Artefacts are for verification; Releases are the public download channel.
