# DimmerSound

A single portable Windows `.exe` that brings two Linux-style features to Windows:

1. **Sub-zero screen dimming** — go darker than your monitor's hardware minimum (GPU gamma ramp, with a click-through overlay fallback for HDR), never below a safe 15% floor.
2. **200% volume boost** — native volume to 100%, then real software gain to 200% with a soft limiter so loud audio compresses instead of crackling.

Portable single `.exe` for DimmerSound itself (no installer, no admin). The 101–200% boost route additionally needs VB-Audio Virtual Cable, installed separately by you — it is **not bundled** (proprietary signed driver, own licence; see ADR-011).

> **Status: v0.1.1 released.** Full dimming range (gamma + overlay), native/boost volume (VB-Cable or process-loopback), tray icon + OSD HUD, optional start-on-startup, windowed subsystem with `dimmersound.log` diagnostics (Sprints 1–8.1). Download `DimmerSound.exe` from [GitHub Releases](https://github.com/jamesdileva/DimmerSound/releases) (unsigned — SmartScreen may warn on first run). Plan: [`docs/sprint-roadmap.md`](docs/sprint-roadmap.md). Original design/blueprint: [`architecture.md`](architecture.md).

## Usage

| Action | Keys / tray |
|---|---|
| Brightness down / up | `Alt` + `↓` / `↑`, or tray menu |
| Volume down / up (to 200%) | `Ctrl+Alt` + `↓` / `↑`, or tray menu |
| Emergency reset (100% brightness, ≤100% volume) | `Ctrl+Alt` + `Home`, or tray menu |
| Start on startup (optional, off by default) | Tray menu toggle, or `start_on_startup = true` in `config.toml` |
| Exit cleanly | `Ctrl+Alt` + `Q`, or tray menu → Exit |
| Status OSD | Double-click tray icon (hotkey changes also pop the OSD) |

DimmerSound runs from the system tray (no console window); diagnostics are appended to `dimmersound.log` beside the exe.

## Audio routing modes

- **VB-Audio Cable (primary boost route):** DimmerSound loopback-captures the `CABLE Input` endpoint, boosts it, and renders to your physical speakers/headphones. Isolation is by routing — originals never reach the physical device.
- **Process Loopback (zero-driver, opt-in):** set `routing_mode = "process_loopback"` in `config.toml` — no VB-Cable needed (Windows 10 21H1+/11). DimmerSound captures all system audio except itself, ducks other apps to ~1% while boosting (restored afterwards), and compensates the gain digitally. Passed real-content listening to 200% (brief pause/crunch possible at the 100→105% engagement moment). If it ever echoes on your setup, switch back to `vb_cable`.

### VB-Cable setup (for >100% boost)

1. Install [VB-Audio Virtual Cable](https://vb-audio.com/Cable/) yourself (free for home use; not bundled with DimmerSound — see ADR-011).
2. In Windows *Sound settings*, set the output device to **CABLE Input (VB-Audio Virtual Cable)**. App audio then flows into the cable instead of directly to your speakers.
3. Run DimmerSound and raise volume above 100% with `Ctrl+Alt+↑`. Boosted audio plays through your normal output device (DimmerSound auto-detects it; pin a specific one with `output_device = "Headphones (LIT)"` in `config.toml` if it picks wrong).
4. Without the cable (or without step 2 for apps playing elsewhere), boost simply has nothing to capture — DimmerSound logs the reason and keeps retrying; dimming and ≤100% volume work regardless (native volume then controls your then-default device).

## Requirements

- Windows 10 2004+ or Windows 11 (64-bit)
- For 101–200% boost: either VB-Audio Virtual Cable installed separately (not bundled, default route) or `routing_mode = "process_loopback"` (no driver needed, Windows 10 21H1+/11). Dimming and 0–100% volume need nothing extra.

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
