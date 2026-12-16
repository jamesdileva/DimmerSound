# DimmerSound

A single portable Windows `.exe` that brings two Linux-style features to Windows:

1. **Sub-zero screen dimming** — go darker than your monitor's hardware minimum (GPU gamma ramp, with a click-through overlay fallback for HDR), never below a safe 15% floor.
2. **200% volume boost** — native volume to 100%, then real software gain to 200% with a soft limiter so loud audio compresses instead of crackling.

Portable single `.exe` for DimmerSound itself (no installer, no admin). The 101–200% boost route additionally needs VB-Audio Virtual Cable, installed separately by you — it is **not bundled** (proprietary signed driver, own licence; see ADR-011).

> **Status: Sprint 5 complete (amended).** Dimming, native volume, config, and VB-Cable boost to 200% shipped (Sprints 1–4); Process Loopback duck-and-compensate isolation is a conditional pass — steady-state clean, engagement transient + dedicated listening still required before it can ship (ADR-013), VB-Cable remains the supported boost route meanwhile. Next: Sprint 6 planning decides 5b integration vs HDR overlay order. Plan: [`docs/sprint-roadmap.md`](docs/sprint-roadmap.md). Original design/blueprint: [`architecture.md`](architecture.md).

## Planned usage (once built)

| Action | Keys |
|---|---|
| Brightness down / up | `Alt` + `↓` / `↑` |
| Volume down / up (to 200%) | `Ctrl+Alt` + `↓` / `↑` |
| Emergency reset (100% brightness, ≤100% volume) | `Ctrl+Alt` + `Home` |

## Audio routing modes

- **VB-Audio Cable (primary boost route):** DimmerSound loopback-captures the `CABLE Input` endpoint, boosts it, and renders to your physical speakers/headphones. Isolation is by routing — originals never reach the physical device.
- **Process Loopback (deferred pending 5b):** Sprint 3 proved capture/render/self-exclusion (muting kills the tap, ADR-010); Sprint 5 duck-and-compensate (duck others to ~1%, restore ÷F in gain) is steady-state clean by measurement and listening, but needs engagement-transient fixes + a dedicated real-content listening pass before it can ship (ADR-013). VB-Cable above is the supported route until then.

### VB-Cable setup (for >100% boost)

1. Install [VB-Audio Virtual Cable](https://vb-audio.com/Cable/) yourself (free for home use; not bundled with DimmerSound — see ADR-011).
2. In Windows *Sound settings*, set the output device to **CABLE Input (VB-Audio Virtual Cable)**. App audio then flows into the cable instead of directly to your speakers.
3. Run DimmerSound and raise volume above 100% with `Ctrl+Alt+↑`. Boosted audio plays through your normal output device (DimmerSound auto-detects it; pin a specific one with `output_device = "Headphones (LIT)"` in `config.toml` if it picks wrong).
4. Without the cable (or without step 2 for apps playing elsewhere), boost simply has nothing to capture — DimmerSound logs the reason and keeps retrying; dimming and ≤100% volume work regardless (native volume then controls your then-default device).

## Requirements

- Windows 10 2004+ or Windows 11 (64-bit)
- For 101–200% boost: VB-Audio Virtual Cable installed separately (not bundled). Dimming and 0–100% volume need nothing extra.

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
