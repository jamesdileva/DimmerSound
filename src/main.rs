//! DimmerSound — Sprint 0 scaffold stub.
//!
//! Intentionally behaviour-free: proves the single-`.exe` build pipeline
//! (local + CI) before any Win32 code lands in Sprint 1.
//! Real dimmer/audio logic arrives per `docs/sprint-roadmap.md`.

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--version") | Some("-V") => {
            println!("DimmerSound {}", env!("CARGO_PKG_VERSION"));
        }
        Some("--help") | Some("-h") => {
            println!(
                "DimmerSound {} (Sprint 0 scaffold)",
                env!("CARGO_PKG_VERSION")
            );
            println!("Sub-zero dimming + 200% volume boost — features land in Sprint 1+.");
            println!("See docs/sprint-roadmap.md");
        }
        _ => {
            println!(
                "DimmerSound {} — scaffold stub (no features yet, Sprint 1+)",
                env!("CARGO_PKG_VERSION")
            );
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_reported() {
        assert!(!env!("CARGO_PKG_VERSION").is_empty());
    }
}
