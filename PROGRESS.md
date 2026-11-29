# Progress

## Done
- P0 safety: dry-run default, unchecked items, trash-only, no permanent fallback, pre-action re-validation, protected paths, reparse/symlink refusal.
- P1: parallel scanner -> SQLite snapshots, lazy browsing, duplicates (size -> sample -> BLAKE3), JSON/CSV/HTML reports, history, settings.
- P2: TUI (menu, folder picker, tree browser with bars, top-20 panel, cleanup, duplicates, mouse wheel).
- P3: benchmark tool + script (10k / 100k / 1M files) - see docs/BENCHMARKS.md.
- P4: Windows allocated-size (sparse/compressed aware), `\\?\` prefix hidden in display, Windows + Linux cache roots, CI matrix.
- P5: installers, uninstallers, SHA-256 archives, release workflow, MIT license, README, docs, issue/PR templates.
- Demo tooling: `TREE_ANALYZER_HOME` sandbox, synthetic data generator, VHS tapes and real GIFs.
- Fixed mojibake in TUI/CLI string literals (double-encoded UTF-8 in source).

- P6 (1.1.0): TUI redesign (draw.rs, treemap, cards, per-tab layouts), re-recorded GIFs, one-line installers with SHA-256 + portable, docs/ restructure, new owner links (nullbytex86).

## Remaining
- Verify on real Linux (only CI covers it; no local Linux/WSL run was done in development).
- Package-manager manifests are templates only (not published): WinGet, Scoop, Homebrew, AUR, crates.io.
- Allocated size shows "unknown" for directories on Windows in the TUI side panel.

- 1.2.0: Settings toggle for permanent delete (default trash); opt-out GitHub release check with SHA-256-verified download after Y; benchmark workflow (.github/workflows/benchmark.yml).

## Next step
Tag v1.1.0 after CI is green on Windows and Linux.
- 1.1.4: clickable tabs, wheel scrolls without selecting, cleanup-finished dialog + no rescan, live drive usage, Home benchmark panel, scanner stat/lock/SQLite batching (Windows 20.3s -> 16.1s on 420k entries; Linux unmeasured).
