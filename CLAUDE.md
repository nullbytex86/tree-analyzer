# Tree Analyzer — working rules

Rust 2024 CLI/TUI disk analyzer. Modules (src/): `scanner` (parallel walk -> SQLite via `store`), `cleanup` (deterministic SAFE/LOW/REVIEW/PROTECTED advice), `duplicates` (size -> sample -> full BLAKE3), `platform` (paths, links, reparse points, identity), `tui` (ratatui), `cli` (clap), `report` (JSON/CSV/HTML).

## Rules
- Safety first: never delete automatically, items start unchecked, files go to the system trash by default (permanent delete only via the explicit Settings toggle `delete_permanently`), and a failure never falls back to the other mode. Re-validate identity/size/mtime/link count immediately before acting.
- Test deletion only against `tempfile` fixtures. Never touch real user data.
- No telemetry or external AI at runtime. The only network call is the opt-out (`check_updates`) GitHub release check in `update`; downloads need a Y and SHA-256 verification.
- No Co-Authored-By lines in commits; do not rewrite git history; do not push without asking.
- Toolchain: `$env:PATH="$env:USERPROFILE\.cargo\bin;$env:PATH"` in PowerShell.
- Checks: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release`.
- Code lookup: Graphify (`graphify query`, `graphify update . --no-cluster`, no LLM). Do not commit `graphify-out/`. Read functions, not whole files.
- Progress is tracked in PROGRESS.md.
