# Install

## One command

**Windows (PowerShell)**

```powershell
irm https://raw.githubusercontent.com/nullbytex86/tree-analyzer/main/install.ps1 | iex
```

**Linux**

```sh
curl -fsSL https://raw.githubusercontent.com/nullbytex86/tree-analyzer/main/install.sh | sh
```

Both installers download the **latest release**, check its **SHA-256** against `SHA256SUMS.txt` (nothing is installed on a mismatch), copy one executable to a per-user folder and add it to your user `PATH`. No admin rights needed.

| | Windows | Linux |
|---|---|---|
| Install folder | `%LOCALAPPDATA%\Programs\TreeAnalyzer` | `~/.local/bin` |
| PATH | user `Path` variable | marked block in `~/.profile`, `~/.bashrc`, `~/.zshrc` |

Open a new terminal and run `tree-analyzer`.

## Portable

No PATH changes, one folder you can delete. The copy lands in `./tree-analyzer-portable`.

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/nullbytex86/tree-analyzer/main/install.ps1))) -Portable
```

```sh
curl -fsSL https://raw.githubusercontent.com/nullbytex86/tree-analyzer/main/install.sh | sh -s -- --portable
```

Or download the archive from the [releases page](https://github.com/nullbytex86/tree-analyzer/releases/latest), extract it and run the executable.

## Options

| | PowerShell | sh |
|---|---|---|
| Portable copy | `-Portable` | `--portable` |
| Specific version | `-Version v1.1.0` | `--version v1.1.0` |
| Custom folder | `-Dir <path>` | `--dir <path>` |

## Manual download

Get `tree-analyzer-windows-x86_64.zip` or `tree-analyzer-linux-x86_64.tar.gz` plus `SHA256SUMS.txt` from the [latest release](https://github.com/nullbytex86/tree-analyzer/releases/latest), verify, extract:

```powershell
Get-FileHash .\tree-analyzer-windows-x86_64.zip -Algorithm SHA256   # compare with SHA256SUMS.txt
```

```sh
sha256sum -c tree-analyzer-linux-x86_64.tar.gz.sha256
```

The archive also contains `install.ps1` / `install.sh`, which install the bundled executable without downloading anything.

## From source

Needs a stable Rust toolchain.

```sh
cargo install --git https://github.com/nullbytex86/tree-analyzer
```

## Uninstall

```powershell
irm https://raw.githubusercontent.com/nullbytex86/tree-analyzer/main/uninstall.ps1 | iex
```

```sh
curl -fsSL https://raw.githubusercontent.com/nullbytex86/tree-analyzer/main/uninstall.sh | sh
```

This removes the executable and the PATH entry. Your scan history and settings are kept.

## Package managers

WinGet, Scoop, Homebrew, AUR and crates.io packages are **not published yet**. Templates are in [`packaging/`](../packaging/).

Windows may warn about an unrecognised app because binaries are not code-signed yet.
