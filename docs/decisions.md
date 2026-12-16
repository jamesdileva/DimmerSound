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

- **Status:** Accepted, provisional on Sprint 3 spike (Sprint 0)
- **Context:** `architecture.md` supports both modes. Process Loopback (Win10 2004+/Win11) captures all audio except our PID tree — **no VB-Cable install needed**, preserving the zero-installer single-exe goal (NFR-1). VB-Cable is simpler/more robust per-session but requires a separate driver install plus manual default-device switching, which breaks the portable-exe promise as the *only* path.
- **Decision:** Process Loopback is primary (Sprints 3–4); VB-Audio Cable is fallback (Sprint 5). Sprint 3 is a time-boxed go/no-go spike: if loopback proves unreliable on the test machine, swap the order and amend this ADR + roadmap.
- **Consequences:** Minimum OS Win10 2004+ for the primary path (NFR-7).

## ADR-004 — Pure Win32 (`windows-rs`), no GUI framework

- **Status:** Accepted (Sprint 0, from architecture.md)
- **Decision:** Tray/OSD/hotkeys via raw Win32 + `windows` crate; no egui/iced/etc. Keeps size, startup, and dependency surface minimal for a tray utility.
- **Consequences:** More manual HWND/message-loop code; accepted trade-off. Revisit only if OSD/tray scope grows.

## ADR-005 — Release profile: `panic = "abort"` is an open question, not a given

- **Status:** Open — decide in Sprint 1
- **Context:** `architecture.md` §6.1 sets `panic = "abort"` for size. But abort does **not** unwind, so `GammaDimmer::drop` (gamma restoration, NFR-4) will not run on the panic path — this undermines a core safety valve.
- **Options:** (a) keep unwind (default) so Drop restore works on panic, accept larger exe; (b) `panic="abort"` + avoid panics in dimmer paths + explicit restore-on-error; (c) measure both, choose by actual size/safety evidence.
- **Decision:** Sprint 0 scaffold builds with default unwind. Sprint 1 measures and records the choice here before any exit-safety claim is made.

## ADR-006 — Brightness floor 15%, exponential curve `powf(1.6)`

- **Status:** Accepted (Sprint 0, resolving blueprint inconsistencies)
- **Context:** `architecture.md` §1 says dimming to 10%, §3.1/§6.2 enforce 15%; §5 suggests `powf(1.8)` while §6.2 code uses `powf(1.6)`.
- **Decision:** Hard floor **15%** (code-enforced clamp, FR-1), curve exponent **1.6** initially, tuned manually in Sprint 1/6.
