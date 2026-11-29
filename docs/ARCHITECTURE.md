# Architecture

## Runtime shape

`src/main.rs` parses CLI arguments with Clap and starts either a command handler or the Ratatui/Crossterm interface. Both surfaces call the same scanner, SQLite store, cleanup rules, duplicate finder, and report exporters.

The scanner uses `ignore::WalkBuilder` with a bounded worker count and link following disabled. Workers send entries and errors through a bounded channel to a single SQLite writer. Progress uses a separate bounded channel; updates may be coalesced rather than consuming unbounded memory. Cancellation stops traversal and leaves a partial/cancelled snapshot that cleanup and duplicate analysis refuse.

SQLite is the durable index:

- `scans` records generations and completion status.
- `entries` stores native path bytes, entry metadata, file identity, and link count.
- `directory_totals` stores direct and rolled-up totals.
- `operations` stores successful trash operations.
- `state` points to the latest usable snapshot.

Directory browsing is paginated and lazy. The TUI queries a bounded page, can search names in SQLite, and queries the top 20 files/directories separately. A single write connection serializes indexing; the UI continues rendering and polling events while scan work runs in a worker thread.

## Size accounting

Logical size is file length. Allocated size is read from Unix block metadata when available. Unix directory rollups count hard-linked allocations once per scanned generation, choosing one deterministic path per file identity. Duplicate reclaim estimates use allocated size, not logical size, and exclude hard-link aliases. Unknown identity/allocation information produces a zero reclaim estimate. On Windows, allocated bytes equal the file length for ordinary files (cluster rounding is not applied) and come from `GetCompressedFileSizeW` for sparse or compressed files; if that call fails the value is unknown rather than guessed.

Sparse files therefore contribute their reported allocated blocks rather than their logical length to reclaim estimates. Filesystem compression, deduplication, snapshots, quotas, and remote filesystems may still make physical-space accounting platform-dependent.

## Cleanup policy

Cleanup scans a small allowlist of exact temporary/cache roots, rather than entire application directories. Current roots cover temporary directories, selected browser/application caches, shader caches, npm/pip/Cargo/Yarn/pnpm/Go caches, selected game shader caches, crash-report locations, package-manager caches, and Downloads installer candidates.

- A stale `.tmp`/`.temp` file under a recognized temp root can be SAFE only when identity and link count are verifiable.
- Old files under specifically recognized regenerable cache roots are LOW RISK.
- Installers, crash reports, package-manager caches, generated build outputs, and generic large old files are REVIEW ONLY.
- Documents, source/configuration files, saved games, credentials, and known user-content locations are excluded from generic large-file recommendations.
- All recommendations begin unchecked. Only SAFE/LOW items can be selected, and application requires explicit confirmation.
- Applying rechecks path type, reparse/symlink status, scope, size, allocation, modification time, identity, and link count, then invokes the OS trash integration. Trash failure is returned to the user; no permanent deletion fallback exists.

Path-based OS APIs cannot close every race against a hostile process that can replace an ancestor after the last validation and before the OS trash call. The design is conservative, not a security boundary against such a process.

## Duplicate analysis

The duplicate finder narrows candidates by file size, compares samples, then hashes complete contents with BLAKE3. Hashing and metadata are checked before/after reads. Results are bounded. Reclaimable space is calculated from independent file identities and allocated blocks; unknown allocation/identity is not guessed.

## TUI

The TUI lives in `src/tui.rs` (state, input, background jobs) and `src/tui/draw.rs` (all rendering, ratatui 0.29, truecolor with a plain fallback). It runs a single event loop; scan, cleanup discovery and duplicate analysis run off the loop.

Every screen has its own layout rather than a shared template:

- **Home** - menu, storage summary, last scan, safety notes.
- **Drives** - one gradient usage bar per mounted filesystem plus a detail panel.
- **Scanning** - stat cards, an animated bar, a files/s sparkline (sampled every 250 ms) and the path being read. No false percentage.
- **Explorer** - table with size bars, a squarified-style **treemap** (recursive split by cumulative size), top-20 and a details panel on wide terminals; compact terminals keep listing and details.
- **Cleanup** - risk chips, reclaimable bars per class and a "Why this?" explanation.
- **Duplicates**, **History**, **Settings** - cards, group list and copies, past scans, switches.

Mouse hit-testing uses a draw-time cell (top row, rows per item, first index) so clicks map to the right item on every layout. Directory pages are bounded at 1,000 entries. `NO_COLOR` and the ASCII setting are honoured.
## Distribution and verification

`install.ps1` / `install.sh` are one-line installers: they fetch the latest release, verify its SHA-256 against `SHA256SUMS.txt`, install per user and add the folder to `PATH` (or unpack a portable copy). `uninstall.ps1` / `uninstall.sh` reverse exactly that. GitHub Actions verifies Windows and Linux and builds x86_64 release archives with SHA-256 sidecars. Pushing a `v*` tag runs the release workflow, which tests, builds both archives and publishes a GitHub Release with `SHA256SUMS.txt`.

`examples/benchmark.rs` generates synthetic files in an automatically managed temporary directory and scans them into a temporary SQLite index. `scripts/benchmark.ps1` measures elapsed scan time, peak process working set, and progress-update gaps for the requested 10k/100k/1M sizes. The gap is a responsiveness proxy, not a rendered-frame-time measurement.

Linux filesystem, trash, and terminal behavior must be verified on Linux. A Windows result does not certify Linux behavior. Likewise, benchmark numbers are specific to the machine, filesystem, and storage device used for each run.
