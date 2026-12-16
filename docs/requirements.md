# Requirements — DimmerSound

Source of truth for *what* the product must do. Technical *how* lives in
`architecture.md`; delivery order lives in `docs/sprint-roadmap.md`.

## Functional requirements

| ID | Requirement | Sprint |
|---|---|---|
| FR-1 | Brightness adjustable 15%–100% (hard floor 15%, never 0%) below hardware backlight minimum via GPU gamma ramp (SDR), completed below driver gamma floors by the FR-8 overlay (ADR-007/015) | 1, 6 |
| FR-2 | Brightness above floor dims smoothly (exponential curve) | 1 |
| FR-3 | `Ctrl+Alt+Home` emergency reset restores 100% brightness and ≤100% volume, unconditionally | 1 |
| FR-4 | Volume 0%–100% delegated to native endpoint (`IAudioEndpointVolume`), 0% idle CPU | 2 |
| FR-5 | Volume 101%–200% via software PCM gain (1.01–2.00×) + soft limiter, hardware pinned at 100% | 4 |
| FR-6 | Primary audio routing: VB-Audio Cable capture → physical device render (boost isolation by routing; swapped ahead of Process Loopback by ADR-010) | 4 |
| FR-7 | Process Loopback routing (zero external drivers): implemented Sprint 5b (duck-and-compensate). Real-content listening pass to 200% (engagement blip at 100→105 noted); opt-in via `routing_mode`, VB-Cable (FR-6, default) retained as fallback (ADR-014) | 5b ✅ |
| FR-8 | Dimming still works when gamma is locked (HDR/ACM) or driver-floored (<0.50×, ADR-007): click-through layered overlay (Sprint 6; driver-floor path verified single-monitor, HDR-on/multi-monitor hardware rows deferred to Sprint 8) | 6 |
| FR-9 | Settings persist in `config.toml` (brightness, volume, routing mode, hotkeys) | 2 |
| FR-10 | Single instance: second launch does not spawn a competing controller | 2 |
| FR-11 | Tray icon + fading OSD HUD; OSD warns visually above 100% volume (Sprint 7: menu steppers/routing toggle/exit, dynamic tooltip, double-click OSD; windowed subsystem + `dimmersound.log`) | 7 ✅ |
| FR-12 | Global hotkeys: `Alt+↑/↓` brightness, `Ctrl+Alt+↑/↓` volume, `Ctrl+Alt+Home` reset | 1–2 |
| FR-13 | Optional start-on-startup (`start_on_startup` config + tray toggle; HKCU Run key, config reconciled at startup) | 8.1 ✅ |

## Non-functional requirements

| ID | Requirement | Target / note |
|---|---|---|
| NFR-1 | Single portable `.exe`, no installer, no runtime deps beyond Windows itself | Release asset from GitHub Actions |
| NFR-2 | Binary size | Aspirational <600 KB (architecture.md); measure in Sprint 8, publish actual |
| NFR-3 | Idle RAM / CPU | Aspirational <5 MB / 0% idle (audio worker asleep ≤100%) |
| NFR-4 | Exit safety | Clean exit (incl. tray Exit) restores original gamma ramp and sane volume |
| NFR-5 | No admin rights required | Runs as standard user; document if an operation proves otherwise |
| NFR-6 | Config location | Beside exe (portable); if read-only (e.g. `Program Files`), fall back to `%APPDATA%\DimmerSound\config.toml` |
| NFR-7 | OS support | Windows 10 2004+ / Windows 11. VB-Cable primary route (Sprint 4) needs only classic WASAPI loopback; the 2004+ floor applied to the deferred Process Loopback route |
| NFR-8 | Licence | MIT (public repo) |

## Constraints & assumptions

- Rust + `windows-rs` Win32/WASAPI, no GUI framework (matches `architecture.md`).
- Audio formats: float PCM via `AUTOCONVERTPCM | SRC_DEFAULT_QUALITY` resampling — never hand-roll sample-rate conversion.
- Real-time audio thread: MMCSS "Pro Audio", zero heap allocation in the sample loop.
- Automated tests cover pure logic only (clamps, curves, limiter, ramp generation). Display/audio behaviour is verified manually per `docs/test-plan.md` — hardware paths are not unit-testable in CI.

## Success criteria (v0.1.0)

- [ ] All FR-1…FR-13 demonstrable on the dev machine (Win11, SDR + HDR modes).
- [ ] No pitch-black lockout path exists: floor, panic hotkey, Drop restore all tested.
- [ ] No feedback/crackle at 200% on test audio (quiet dialogue + loud peaks).
- [ ] `cargo fmt/clippy/test/build --release` green locally and in CI.
- [ ] GitHub Release `v0.1.0` publishes `DimmerSound.exe` that runs standalone.
