# DimmerSound

A single portable Windows `.exe` that brings two Linux-style features to Windows:

1. **Sub-zero screen dimming** — go darker than your monitor's hardware minimum (GPU gamma ramp, with a click-through overlay fallback for HDR), never below a safe 15% floor.
2. **200% volume boost** — native volume to 100%, then real software gain to 200% with a soft limiter so loud audio compresses instead of crackling.

No installer, no drivers required in the primary mode, no admin rights.

> **Status: Sprint 0 — foundation.** Docs suite + buildable scaffold exe. Features land sprint-by-sprint (`docs/sprint-roadmap.md`). Original design/blueprint: [`architecture.md`](architecture.md).

## Planned usage (once built)

| Action | Keys |
|---|---|
| Brightness down / up | `Alt` + `↓` / `↑` |
| Volume down / up (to 200%) | `Ctrl+Alt` + `↓` / `↑` |
| Emergency reset (100% brightness, ≤100% volume) | `Ctrl+Alt` + `Home` |

## Audio routing modes

- **Process Loopback (primary, zero-driver):** Windows 10 2004+ / Windows 11 captures all system audio except DimmerSound itself and plays it back boosted. No VB-Cable needed.
- **VB-Audio Cable (fallback):** if you already use VB-Cable, set it as default output and DimmerSound boosts from `CABLE Output` to your real speakers/headphones.

## Requirements

- Windows 10 2004+ or Windows 11 (64-bit)
- Optional: VB-Audio Virtual Cable, only for the fallback routing mode

## Build from source

```powershell
cargo build --release
# -> target\release\DimmerSound.exe
```

## Project docs (architecture suite)

| Doc | Purpose |
|---|---|
| [`architecture.md`](architecture.md) | Original blueprint: subsystem design, pitfalls, starter code |
| [`docs/requirements.md`](docs/requirements.md) | Functional/non-functional requirements, constraints, success criteria |
| [`docs/sprint-roadmap.md`](docs/sprint-roadmap.md) | Sprint plan (Sprint 0–8), per-sprint scope + Definition of Done |
| [`docs/decisions.md`](docs/decisions.md) | ADR log (naming, licence, audio routing, panic profile, …) |
| [`docs/test-plan.md`](docs/test-plan.md) | Automated checks + manual SDR/HDR/audio/device-change matrix |
| [`docs/release.md`](docs/release.md) | How the portable `.exe` is built, versioned, and released |
| [`AGENTS.md`](AGENTS.md) | Working rules for AI/human contributors (plan → implement → test → commit+push) |
| [`WORKLOG.md`](WORKLOG.md) | Per-sprint log of what shipped and how it was verified |

## Licence

MIT — see [`LICENSE`](LICENSE).
