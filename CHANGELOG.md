# Changelog

All notable changes are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/) and the project uses [Semantic Versioning](https://semver.org/).

## [1.2.0]

### Added
- Settings `D` ("Delete for good"): deletes cleanup and duplicate files permanently instead of moving them to the trash. Off by default; items still start unchecked and every action is re-validated and confirmed. There is no fallback between the two modes.
- Update check: at startup one anonymous request asks GitHub for the latest release. If a newer one exists, Home shows a banner; press `Y` to download it. The archive is verified against its SHA-256 before it is unpacked to the data directory (`updates/<tag>`); the running program is not replaced. Turn it off in Settings with `U`.

### Changed
- The "no network" statement now reads "no telemetry"; the update check is the only network access.

## [1.1.5]

### Fixed
- Linux build error in 1.1.4 (the 1.1.4 release was never published). 1.1.5 contains everything from 1.1.4.

## [1.1.4]

### Added
- The top tabs are clickable. Smart Cleanup and Duplicates reopen their earlier result instead of rescanning; `R` in Cleanup rescans on purpose.
- A "Cleanup finished" dialog after moving items to the trash, with the count and the space freed. Nothing is rescanned.
- The Storage panel refreshes every ~2 s and shows used and free space per drive.
- A Benchmark panel on Home. Each scan of 2,000+ entries stores its speed locally (SQLite, no network). After an update, rescan the same folder and the panel shows the change versus the previous version.
- In Explorer and Drives, the first click selects a row and a second click on it opens it.

### Changed
- The mouse wheel scrolls the list without moving the selection. A key press brings the view back to the selection.
- Faster scanner: one `stat` per entry instead of three or four, fewer lock operations, and per-folder totals written once per batch instead of once per file. Measured on Windows (`C:\Program Files`, about 420k entries, same machine): 20.3 s to 16.1 s, about 21% faster. Linux gets the same savings, but they were not measured there.
## [1.1.3]

### Added
- Scrollbars on the Explorer, Cleanup and Duplicates lists, plus a `position/total` counter in Cleanup, so you can see how far down the list you are.
- Cleanup sorting: `S` cycles largest, smallest, risk and path. The default is largest first. Checked items and the highlight follow their item.
- `PgUp` / `PgDn` (Â±10), `Home` and `End` in Cleanup.

## [1.1.2]

### Fixed
- Keyboard shortcuts are case-insensitive, so they work with Caps Lock or Shift (for example `A` in Cleanup). Path and search typing keep their case.
- Cleanup and Duplicates lists now drop items that were just moved to the trash instead of listing them again.

## [1.1.1]

### Fixed
- Cleanup: the `A` key only ever deselected; it now selects all SAFE and LOW RISK items, and a second press clears them. REVIEW items are still never selectable.

## [1.1.0]

### Added
- Redesigned TUI in the style of btop and lazygit: truecolor palette, gradient usage bars, stat cards, readable tables and a distinct layout for every tab.
- Squarified-style **treemap** in the Explorer, live files/s sparkline and animated progress while scanning, risk chips and reclaimable bars in Cleanup.
- Mouse support across tabs, menu, drives, folders and cleanup items.
- One-line installers that fetch the latest release, verify SHA-256 against `SHA256SUMS.txt` and add the program to `PATH`; `-Portable` / `--portable` for a no-install copy, `-Version` / `--version` to pin a release.
- `docs/` index with Install, Usage, FAQ guides.

### Changed
- README rewritten: large hero GIF, shorter text, discreet "Demo data" caption, one-command install.
- ARCHITECTURE moved to `docs/` and updated for the new TUI.
- Demo GIFs re-recorded from the redesigned application.
- Repository moved to `github.com/nullbytex86/tree-analyzer`; all links, packaging templates and the winget manifest (now `Nullbytex86.TreeAnalyzer`) updated.

### Safety
- No change: nothing is deleted automatically, items start unchecked, trash only with no permanent-delete fallback, and identity/size/mtime/link count are re-validated before acting.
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
- Garbled characters (`Ă‚Â·`, `Ă˘â‚¬Âş`) in TUI and CLI output caused by double-encoded UTF-8 string literals.
- Windows extended-path prefix (`\\?\`) no longer shown to users.