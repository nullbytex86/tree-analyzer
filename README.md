<h1 align="center">Tree Analyzer</h1>

<p align="center">
  <b>See where your disk space went - and get it back safely.</b><br>
  A fast terminal disk analyzer and cleaner for Windows and Linux.
</p>

<p align="center">
  <a href="https://github.com/nullbytex86/tree-analyzer/actions/workflows/ci.yml"><img src="https://github.com/nullbytex86/tree-analyzer/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/nullbytex86/tree-analyzer/releases/latest"><img src="https://img.shields.io/github/v/release/nullbytex86/tree-analyzer?include_prereleases" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux-lightgrey" alt="Platforms">
  <img src="https://img.shields.io/badge/built%20with-Rust-orange" alt="Built with Rust">
</p>

<p align="center">
  <img src="docs/assets/hero.gif" alt="Tree Analyzer: scanning, treemap, smart cleanup and duplicates" width="100%"><br>
  <sub>Demo data</sub>
</p>

## Quick install

**Windows** (PowerShell)

```powershell
irm https://raw.githubusercontent.com/nullbytex86/tree-analyzer/main/install.ps1 | iex
```

**Linux**

```sh
curl -fsSL https://raw.githubusercontent.com/nullbytex86/tree-analyzer/main/install.sh | sh
```

Downloads the latest release, **verifies its SHA-256**, installs for your user and adds it to `PATH`. Then run `tree-analyzer`.

**Portable** (no PATH changes): add `-Portable` on Windows or `sh -s -- --portable` on Linux, or grab the archive from [Releases](https://github.com/nullbytex86/tree-analyzer/releases/latest). All options: [docs/INSTALL.md](docs/INSTALL.md).

## What you get

| | |
|---|---|
| **Explorer** | Interactive tree with size bars, a treemap, top-20 and details |
| **Smart Cleanup** | SAFE / LOW / REVIEW advice, every item with a reason |
| **Duplicates** | Verified by content (BLAKE3), hard-link aware |
| **Fast** | Parallel scanner, SQLite snapshots you can reopen |
| **Accurate** | Logical and on-disk size; hard links, sparse and compressed files |
| **Reports** | Export JSON, CSV or HTML |
| **Private** | No telemetry, no AI. One opt-out GitHub release check (Settings `U`) |

## Take a look

<table>
  <tr>
    <td width="50%"><img src="docs/assets/02-scanning.gif" alt="Live scan with stat cards and throughput"><br><sub><b>Live scan</b> - cards, speed graph, current path</sub></td>
    <td width="50%"><img src="docs/assets/03-browse-tree.gif" alt="Explorer with table and treemap"><br><sub><b>Explorer</b> - table + treemap</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/assets/04-smart-cleanup.gif" alt="Smart Cleanup with risk classes"><br><sub><b>Smart Cleanup</b> - risk classes and reasons</sub></td>
    <td width="50%"><img src="docs/assets/05-duplicates.gif" alt="Duplicate groups"><br><sub><b>Duplicates</b> - groups and reclaimable space</sub></td>
  </tr>
</table>

<p align="center"><sub>Demo data</sub></p>

## Safety first

**It never deletes anything on its own.**

- Every item starts **unchecked**; you select, then confirm.
- Files go to the system **Recycle Bin / Trash** by default - no permanent-delete fallback. Settings `D` switches to permanent delete (still re-validated and confirmed).
- Identity, size, modification time and link count are **re-checked right before acting**.
- Symlinks and reparse points are never followed; system paths are refused.
- Command-line cleanup is a **dry run** unless you pass `--apply`.

Details and limits: [docs/SAFETY.md](docs/SAFETY.md).

## Usage

```text
tree-analyzer                          # open the TUI
tree-analyzer scan <DIR>               # scan and store a snapshot
tree-analyzer cleanup                  # dry run; add --apply to move to trash
tree-analyzer duplicates
tree-analyzer report --format html --output report.html
```

Keys, mouse and every command: [docs/USAGE.md](docs/USAGE.md).

## Performance

1,000,000 small files scanned in 16.3 s (Windows 10, 16 threads, SSD, synthetic data; single run). Linux has not been measured. Method: [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

## Docs

[Install](docs/INSTALL.md) - [Usage](docs/USAGE.md) - [Safety](docs/SAFETY.md) - [Architecture](docs/ARCHITECTURE.md) - [Benchmarks](docs/BENCHMARKS.md) - [FAQ](docs/FAQ.md) - [Changelog](CHANGELOG.md)

## Contributing

Issues, cleanup rules, docs and fixes are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) and the [Code of Conduct](CODE_OF_CONDUCT.md).

## License

[MIT](LICENSE) (c) 2026 Tree Analyzer contributors.
