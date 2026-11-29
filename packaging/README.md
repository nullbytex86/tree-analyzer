# Packaging templates

These manifests are **templates only. Tree Analyzer is not yet published to WinGet, Scoop, Homebrew, AUR or crates.io.** Do not rely on those channels until a release note says otherwise.

Each manifest contains `REPLACE_SHA256` placeholders. After a GitHub Release is published, copy the hash from `SHA256SUMS.txt` into the manifest, test it locally, then submit it to the respective repository.

| Channel | File | Status |
|---|---|---|
| Scoop (own bucket) | `scoop/tree-analyzer.json` | template |
| WinGet | `winget/*.yaml` | template |
| Homebrew (Linux, own tap) | `homebrew/tree-analyzer.rb` | template |
| AUR | `aur/PKGBUILD` | template |
| crates.io | `cargo publish --dry-run` | metadata prepared in `Cargo.toml`, not published |