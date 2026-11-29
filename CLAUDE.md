# Tree Analyzer — working rules

Rust 2024 CLI/TUI disk analyzer. Modules (src/): `scanner` (parallel walk -> SQLite via `store`), `cleanup` (deterministic SAFE/LOW/REVIEW/PROTECTED advice), `duplicates` (size -> sample -> full BLAKE3), `platform` (paths, links, reparse points, identity), `tui` (ratatui), `cli` (clap), `report` (JSON/CSV/HTML).

## Rules
- Safety first: never delete automatically, items start unchecked, files go to the system trash only, and a trash failure never falls back to permanent deletion. Re-validate identity/size/mtime/link count immediately before acting.
- Test deletion only against `tempfile` fixtures. Never touch real user data.
- No network, telemetry or external AI at runtime.
- No Co-Authored-By lines in commits; do not rewrite git history; do not push without asking.
- Toolchain: `$env:PATH="$env:USERPROFILE\.cargo\bin;$env:PATH"` in PowerShell.
- Checks: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release`.
- Code lookup: Graphify (`graphify query`, `graphify update . --no-cluster`, no LLM). Do not commit `graphify-out/`. Read functions, not whole files.
- Progress is tracked in PROGRESS.md.
