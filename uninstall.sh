#!/usr/bin/env sh
set -eu

install_dir="$HOME/.local/bin"
binary_path="$install_dir/tree-analyzer"

if [ -f "$binary_path" ]; then
    rm -- "$binary_path"
fi

for startup_file in "$HOME/.profile" "$HOME/.bashrc" "$HOME/.zshrc"; do
    [ -f "$startup_file" ] || continue
    temporary_file=$(mktemp)
    awk '
        /# >>> tree-analyzer PATH >>>/ { skip = 1; next }
        /# <<< tree-analyzer PATH <<</ { skip = 0; next }
        !skip { print }
    ' "$startup_file" >"$temporary_file"
    cat "$temporary_file" >"$startup_file"
    rm -- "$temporary_file"
done

printf 'Uninstalled tree-analyzer. Scan history and settings were kept.\n'
