# Changelog

All notable changes are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/) and the project uses [Semantic Versioning](https://semver.org/).

## [1.0.0]

### Added
- Interactive terminal UI (ratatui): drive/folder picker, tree browser with size bars and top-20 panel, Smart Cleanup, duplicates, history, settings, mouse-wheel scrolling.
- CLI: `scan`, `cleanup` (dry run by default), `duplicates`, `report` (JSON/CSV/HTML), `history`, `settings`.
- Parallel scanner with SQLite snapshots, lazy paginated browsing, hard-link- and sparse-file-aware size accounting.
- Windows allocated-size reporting for sparse and compressed files.
- Smart Cleanup Engine: deterministic SAFE / LOW RISK / REVIEW REQUIRED classification with reason and consequence for every item; recognised Windows and Linux temp/cache locations.
- Duplicate detection: size, then sample, then full BLAKE3 verification.
- Safety engine: nothing selected by default, trash-only, no permanent-delete fallback, identity/size/mtime/link-count re-validation immediately before acting.
- `TREE_ANALYZER_HOME` sandbox override for demos and tests.
- User-level installers, SHA-256 checksums, CI on Windows and Linux, MIT license.

### Fixed
- Garbled characters (`Â·`, `â€º`) in TUI and CLI output caused by double-encoded UTF-8 string literals.
- Windows extended-path prefix (`\\?\`) no longer shown to users.