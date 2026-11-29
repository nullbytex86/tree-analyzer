# Contributing

Thanks for your interest! Tree Analyzer is MIT-licensed and welcomes issues and pull requests.

## Ground rules

- Keep changes focused; preserve existing CLI/TUI behaviour unless the change says otherwise.
- **Safety first.** Nothing may delete data automatically; items start unchecked; files go to the system trash only; a failed trash operation must never fall back to permanent deletion; identity/size/mtime/link count are re-validated right before acting.
- **Never test deletion against real user data.** Use `tempfile` fixtures with synthetic content only.
- Add regression tests when touching path validation, symlinks/reparse points, hard links, sparse files or cleanup recommendations.
- No telemetry or external AI at runtime. The only network access is the opt-out update check (`src/update.rs`).
- Do not commit private paths, usernames, scan databases or machine-specific logs.

## Local checks

```text
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

Linux-specific behaviour is verified by the Linux CI job; Windows-only results are not sufficient evidence for Linux.

## Demo recordings

Demo GIFs are recorded with [VHS](https://github.com/charmbracelet/vhs) against synthetic data only:

```powershell
.\scripts\make-demo-data.ps1 -Root C:\demo      # synthetic profile; refuses to overwrite
cargo build --release
$env:TA_REPO = (Get-Location).Path              # repo root, used by the tapes
vhs scripts/demo/03-browse-tree.tape            # run from the repo root
```

The tapes expect the demo profile at `C:\demo` (see `scripts/demo/env.ps1`).

`TREE_ANALYZER_HOME` redirects all per-user locations (home, cache, config, index) into a sandbox folder.

## Benchmarks

`scripts/benchmark.ps1` creates disposable synthetic trees (10k / 100k / 1M files) in a temp directory. Check free disk space first. Never benchmark by scanning personal data.

## Commit style

Short imperative subject line, optional body explaining *why*. Be kind in review.