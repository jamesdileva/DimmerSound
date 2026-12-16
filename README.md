# DimmerSound

A single portable Windows `.exe` that brings two Linux-style features to Windows:

1. **Sub-zero screen dimming** — go darker than your monitor's hardware minimum (GPU gamma ramp, with a click-through overlay fallback for HDR), never below a safe 15% floor.
2. **200% volume boost** — native volume to 100%, then real software gain to 200% with a soft limiter so loud audio compresses instead of crackling.

No installer, no drivers required in the primary mode, no admin rights.

> **Status: Sprint 3 complete.** Dimmer + native volume + config shipped (Sprints 1–2); audio spike verdict: VB-Cable is the boost route (Sprint 4 next), Process Loopback deferred (ADR-010). Plan: [`docs/sprint-roadmap.md`](docs/sprint-roadmap.md). Original design/blueprint: [`architecture.md`](architecture.md).

## Planned usage (once built)

| Action | Keys |
|---|---|
| Brightness down / up | `Alt` + `↓` / `↑` |
| Volume down / up (to 200%) | `Ctrl+Alt` + `↓` / `↑` |
| Emergency reset (100% brightness, ≤100% volume) | `Ctrl+Alt` + `Home` |

## Audio routing modes

- **VB-Audio Cable (primary boost route, Sprint 4):** set VB-Cable as your default output (`CABLE Input`) and DimmerSound captures from `CABLE Output`, boosts it, and renders to your real speakers/headphones. Isolation is by routing — originals never reach the physical device.
- **Process Loopback (deferred):** the Sprint 3 spike proved capture/render/self-exclusion work, but muting/ducking other apps also silences the capture tap, so boosted audio can't be isolated from the original that way (ADR-010). Revisit only if a future isolation mechanism is proven.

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
