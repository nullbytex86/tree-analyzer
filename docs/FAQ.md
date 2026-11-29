# FAQ

**Is it safe to run?** Scanning is read-only. Cleanup moves files to the trash (or deletes them for good if you enable that in Settings) after you select and confirm them. See [Safety](SAFETY.md).

**Does it send any data anywhere?** No telemetry. The only network request is an anonymous GET of the latest GitHub release at startup (turn it off in Settings with `U`); nothing about you or your files is sent. The scan index stays on your machine (it contains your scanned paths, so treat it as private).

**Why does the cleanup list not include my big old files?** Large old files are only shown as REVIEW REQUIRED, and personal folders such as Documents or Pictures are never suggested.

**Windows says the app is unrecognised.** Binaries are not code-signed yet. Verify the SHA-256 checksum (the installer does it for you) or build from source.

**Where is my data stored?** In your per-user local data folder (`%LOCALAPPDATA%\tree-analyzer` on Windows). Set `TREE_ANALYZER_HOME` to use a sandbox folder.

**Does it work on macOS?** Not officially yet.

**How does it compare to ncdu, gdu, dua or WinDirStat?** We have not benchmarked other tools and make no speed claims. Tree Analyzer is one native terminal program for Windows and Linux with a persistent snapshot history, content-verified duplicates and a risk-explaining, trash-only cleanup flow. If another tool fits you better, use it.

**Roadmap?** Verified Linux packaging, package-manager distribution (WinGet, Scoop, Homebrew, AUR, crates.io), macOS support and more cleanup rules.
