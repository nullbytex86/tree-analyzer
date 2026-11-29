<p align="center">
  <img src="docs/assets/banner.svg" alt="Tree Analyzer - Know your storage. Reclaim your space." width="100%">
</p>

<p align="center">
  <a href="https://github.com/icekid-code/tree-analyzer/actions/workflows/ci.yml"><img src="https://github.com/icekid-code/tree-analyzer/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/icekid-code/tree-analyzer/releases/latest"><img src="https://img.shields.io/github/v/release/icekid-code/tree-analyzer?include_prereleases" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux-lightgrey" alt="Platforms">
  <img src="https://img.shields.io/badge/built%20with-Rust-orange" alt="Built with Rust">
</p>

<p align="center">
  <b>A fast, beautiful and safety-focused terminal disk analyzer and cleaner for Windows and Linux.</b>
</p>

<p align="center">
  <img src="docs/assets/03-browse-tree.gif" alt="Browsing a directory tree in Tree Analyzer" width="900">
</p>

> All screenshots and recordings on this page were captured from the real application scanning a **synthetic demo folder**. No personal data is shown.

## Why Tree Analyzer?

Disks fill up and it is rarely obvious why. Tree Analyzer answers three questions, quickly and from your terminal:

1. **Where did my space go?** An interactive tree with size bars, a top-20 panel and a persistent scan history.
2. **What can I safely get back?** A local, deterministic *Smart Cleanup* engine that explains every recommendation.
3. **Am I wasting space on copies?** Duplicates verified by content (BLAKE3), not just by name or size.

And it is built around one rule: **it never deletes anything on its own.**

## Features

- **Interactive TUI** - keyboard and mouse, drive picker, folder picker, search, sorting, paginated browsing of huge trees.
- **Fast parallel scanner** - results stored in a local SQLite snapshot you can reopen later.
- **Smart Cleanup** - SAFE / LOW RISK / REVIEW REQUIRED classes, each with a *reason* and a *consequence*.
- **Duplicate finder** - size, then sample, then full BLAKE3 verification; hard-link-aware reclaim estimates.
- **Accurate sizes** - logical *and* on-disk size, aware of hard links, sparse and compressed files.
- **Reports** - export a snapshot as JSON, CSV or HTML.
- **Private by design** - no network access, no telemetry, no cloud, no AI at runtime.

## Demo

| | |
|---|---|
| **Launch and pick a drive**<br><img src="docs/assets/01-launch-and-pick-drive.gif" alt="Launching and choosing what to scan"> | **Scanning**<br><img src="docs/assets/02-scanning.gif" alt="Scanning a folder"> |
| **Smart Cleanup and risk classes**<br>(the *recoverable* column is the reclaimable-space preview)<br><img src="docs/assets/04-smart-cleanup.gif" alt="Smart Cleanup recommendations"> | **Duplicates**<br><img src="docs/assets/05-duplicates.gif" alt="Duplicate detection"> |

## Quick install

Download the archive for your system from the [latest release](https://github.com/icekid-code/tree-analyzer/releases/latest), verify its checksum, extract, and run the installer.

**Windows (PowerShell)**

```powershell
Get-FileHash .\tree-analyzer-windows-x86_64.zip -Algorithm SHA256   # compare with SHA256SUMS.txt
Expand-Archive .\tree-analyzer-windows-x86_64.zip -DestinationPath .\tree-analyzer
cd .\tree-analyzer
.\install.ps1
```

**Linux**

```sh
sha256sum -c tree-analyzer-linux-x86_64.tar.gz.sha256
mkdir tree-analyzer && tar -xzf tree-analyzer-linux-x86_64.tar.gz -C tree-analyzer
cd tree-analyzer && ./install.sh
```

Open a new terminal and run `tree-analyzer`. The installers copy one executable to a per-user folder and add it to your user `PATH`; `uninstall.ps1` / `uninstall.sh` remove exactly that (your scan history stays).

**From source** (needs a stable Rust toolchain):

```sh
cargo install --git https://github.com/icekid-code/tree-analyzer
```

> WinGet, Scoop, Homebrew, AUR and crates.io packages are **not available yet**. Templates live in [`packaging/`](packaging/).

## Usage

Run `tree-analyzer` with no arguments to open the TUI.

| Key | Action |
|---|---|
| `Up` / `Down`, mouse wheel | Move |
| `Enter` / `Backspace` | Open / go to parent |
| `S` | Scan the selected folder |
| `P` | Type a path |
| `/` | Search |
| `Space` | Toggle a cleanup item (only SAFE / LOW) |
| `Y` | Confirm a pending action (anything else cancels) |
| `Esc` | Back / quit |

Command line:

```text
tree-analyzer scan <DIR>                         # scan and store a snapshot
tree-analyzer scan <DIR> --format json --output report.json
tree-analyzer cleanup                            # dry run (default)
tree-analyzer cleanup --apply                    # asks for confirmation, moves to trash
tree-analyzer duplicates
tree-analyzer report --format html --output report.html
tree-analyzer history
tree-analyzer settings --ascii                   # ASCII-only drawing
```

## Safety

Cleanup tools are only useful if you can trust them. Tree Analyzer is deliberately conservative:

- **Nothing is deleted automatically.** Every item starts unchecked.
- **Two steps to act:** select items, then confirm explicitly.
- **Trash only.** Files go to the system Recycle Bin / Trash. If that fails, the file is left alone - there is **no permanent-delete fallback**.
- **Re-validated before acting:** file identity, size, modification time and link count are checked again right before the move.
- **Never follows symlinks or reparse points**, and refuses system-protected paths.
- **Dry run by default** on the command line.
- **REVIEW REQUIRED items** (old installers, crash reports, build folders, very large old files) are shown for information and cannot be applied by the tool.

Details and known limits: [docs/SAFETY.md](docs/SAFETY.md) - [SECURITY.md](SECURITY.md).

## Benchmarks

Synthetic flat directory of 128-byte files, Windows 10, 16 logical CPUs, 31.5 GiB RAM, SSD, single run:

| Files | Scan time | Peak memory |
|---:|---:|---:|
| 10,000 | 0.14 s | 18 MiB |
| 100,000 | 1.6 s | 116 MiB |
| 1,000,000 | 16.3 s | 940 MiB |

Real trees behave differently, and Linux numbers have not been measured yet. Method and caveats: [docs/BENCHMARKS.md](docs/BENCHMARKS.md). Reproduce with `scripts/benchmark.ps1`.

## How it compares

We have **not** benchmarked other tools, so we do not make speed claims against them. What we can say is what Tree Analyzer itself is built for: one native terminal program for both Windows and Linux, a persistent snapshot history, content-verified duplicates, and a cleanup workflow that explains risk and only ever uses the trash. Other good tools in this space include `ncdu`, `gdu`, `dua-cli` and WinDirStat; if one of them fits your workflow better, use it.

## Roadmap

- Verified Linux packaging and a physical-hardware test pass
- WinGet, Scoop, Homebrew, AUR and crates.io distribution
- macOS support
- More cleanup rules (contributions welcome)
- Treemap view

## FAQ

**Is it safe to run?** Scanning is read-only. Cleanup only moves files to the trash after you select and confirm them. See [Safety](#safety).

**Does it send any data anywhere?** No. There is no network code at runtime and no telemetry. The scan index stays on your machine (it does contain your scanned paths, so treat it as private).

**Why does the cleanup list not include my big old files?** Large old files are only shown as REVIEW REQUIRED, and personal folders such as Documents or Pictures are never suggested.

**Windows says the app is unrecognised.** Binaries are not code-signed yet. Verify the SHA-256 checksum and, if you prefer, build from source.

**Where is my data stored?** In your per-user local data folder (`%LOCALAPPDATA%\tree-analyzer` on Windows). Set `TREE_ANALYZER_HOME` to use a sandbox folder instead.

**Does it work on macOS?** Not officially yet.

## Contributing

New here? Welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) - small fixes, new cleanup rules, docs and bug reports are all appreciated. Please follow the [Code of Conduct](CODE_OF_CONDUCT.md). Architecture overview: [ARCHITECTURE.md](ARCHITECTURE.md).

## License

[MIT](LICENSE) (c) 2026 Tree Analyzer contributors.
