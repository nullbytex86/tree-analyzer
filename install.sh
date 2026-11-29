#!/usr/bin/env sh
# Install Tree Analyzer (latest release, SHA-256 verified).
#   curl -fsSL https://raw.githubusercontent.com/nullbytex86/tree-analyzer/main/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/nullbytex86/tree-analyzer/main/install.sh | sh -s -- --portable
# Options: --portable  --version vX.Y.Z  --dir PATH  --binary FILE
set -eu

repo="nullbytex86/tree-analyzer"
asset="tree-analyzer-linux-x86_64.tar.gz"
portable=0
version="latest"
dir=""
binary=""

while [ $# -gt 0 ]; do
    case "$1" in
        --portable) portable=1 ;;
        --version) shift; version="${1:?--version needs a value}" ;;
        --dir) shift; dir="${1:?--dir needs a value}" ;;
        --binary) shift; binary="${1:?--binary needs a value}" ;;
        *) if [ -f "$1" ]; then binary="$1"; else printf 'Unknown option: %s\n' "$1" >&2; exit 2; fi ;;
    esac
    shift
done

if [ "$portable" -eq 1 ]; then
    target=${dir:-"$PWD/tree-analyzer-portable"}
else
    target=${dir:-"$HOME/.local/bin"}
fi

# When run from an extracted release archive, install the bundled binary.
script_dir=""
case "$0" in
    */*) script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" 2>/dev/null && pwd) || script_dir="" ;;
esac
if [ -z "$binary" ] && [ -n "$script_dir" ] && [ -f "$script_dir/tree-analyzer" ]; then
    binary="$script_dir/tree-analyzer"
fi

if [ -n "$binary" ]; then
    [ -f "$binary" ] || { printf 'Executable not found: %s\n' "$binary" >&2; exit 1; }
    mkdir -p "$target"
    install -m 755 "$binary" "$target/tree-analyzer"
else
    case "$(uname -s)-$(uname -m)" in
        Linux-x86_64|Linux-amd64) ;;
        *)
            printf 'No prebuilt binary for %s-%s. Build from source: cargo install --git https://github.com/%s\n' "$(uname -s)" "$(uname -m)" "$repo" >&2
            exit 1
            ;;
    esac
    if [ "$version" = "latest" ]; then
        base="https://github.com/$repo/releases/latest/download"
    else
        base="https://github.com/$repo/releases/download/$version"
    fi
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT INT TERM
    printf 'Downloading Tree Analyzer (%s)...\n' "$version"
    curl -fsSL "$base/$asset" -o "$work/$asset"
    curl -fsSL "$base/SHA256SUMS.txt" -o "$work/SHA256SUMS.txt"
    expected=$(grep -F "$asset" "$work/SHA256SUMS.txt" | head -n1 | awk '{print $1}')
    [ -n "$expected" ] || { printf 'No checksum for %s\n' "$asset" >&2; exit 1; }
    if command -v sha256sum >/dev/null 2>&1; then
        actual=$(sha256sum "$work/$asset" | awk '{print $1}')
    else
        actual=$(shasum -a 256 "$work/$asset" | awk '{print $1}')
    fi
    if [ "$expected" != "$actual" ]; then
        printf 'Checksum mismatch (expected %s, got %s). Nothing was installed.\n' "$expected" "$actual" >&2
        exit 1
    fi
    printf 'SHA-256 verified.\n'
    mkdir -p "$work/x" "$target"
    tar -xzf "$work/$asset" -C "$work/x"
    install -m 755 "$work/x/tree-analyzer" "$target/tree-analyzer"
fi

if [ "$portable" -eq 1 ]; then
    printf 'Portable copy ready: %s/tree-analyzer\n' "$target"
    exit 0
fi

for startup_file in "$HOME/.profile" "$HOME/.bashrc" "$HOME/.zshrc"; do
    if [ "$startup_file" != "$HOME/.profile" ] && [ ! -f "$startup_file" ]; then
        continue
    fi
    touch "$startup_file"
    if ! grep -Fq '# >>> tree-analyzer PATH >>>' "$startup_file"; then
        cat >>"$startup_file" <<EOF
# >>> tree-analyzer PATH >>>
case ":\$PATH:" in
    *":$target:"*) ;;
    *) PATH="$target:\$PATH" ;;
esac
export PATH
# <<< tree-analyzer PATH <<<
EOF
    fi
done

printf 'Installed: %s/tree-analyzer\n' "$target"
printf 'Run: tree-analyzer   (open a new terminal, or: export PATH="%s:$PATH")\n' "$target"
