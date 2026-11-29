#!/usr/bin/env sh
set -eu

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
binary_path=${1:-"$script_dir/tree-analyzer"}
install_dir="$HOME/.local/bin"

if [ ! -f "$binary_path" ]; then
    printf 'Executable not found: %s\n' "$binary_path" >&2
    exit 1
fi

mkdir -p "$install_dir"
install -m 755 "$binary_path" "$install_dir/tree-analyzer"

for startup_file in "$HOME/.profile" "$HOME/.bashrc" "$HOME/.zshrc"; do
    touch "$startup_file"
    if ! grep -Fq '# >>> tree-analyzer PATH >>>' "$startup_file"; then
        cat >>"$startup_file" <<'EOF'
# >>> tree-analyzer PATH >>>
case ":$PATH:" in
    *":$HOME/.local/bin:"*) ;;
    *) PATH="$HOME/.local/bin:$PATH" ;;
esac
export PATH
# <<< tree-analyzer PATH <<<
EOF
    fi
done

printf 'Installed tree-analyzer to %s\n' "$install_dir"
printf 'Open a new terminal, or add %s to PATH in this shell.\n' "$install_dir"
