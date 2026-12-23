#!/bin/sh
# Run inside an extracted Cli-craft release directory with a trusted SHA256SUMS.
# Installs both cli-craft and cli-craft-runtime (for zero-compiler native CLI packing).
# Usage: sh install-local.sh [/absolute/target/bin/dir]
set -eu
cd "$(dirname "$0")"
if command -v sha256sum >/dev/null 2>&1; then
    sha256sum -c SHA256SUMS
else
    shasum -a 256 -c SHA256SUMS
fi

dest=${1:-"$HOME/.local/bin"}
case $dest in
    /*) ;;
    *) echo 'Choose an absolute installation directory.' >&2; exit 2 ;;
esac
mkdir -p "$dest"

install_one() {
    name="$1"
    if [ ! -f "$name" ]; then
        return 0
    fi
    if [ -e "$dest/$name" ] || [ -L "$dest/$name" ]; then
        echo "Destination exists: $dest/$name. Choose another directory for side-by-side testing." >&2
        exit 1
    fi
    tmp=$(mktemp "$dest/.${name}.XXXXXX")
    cp "$name" "$tmp"
    chmod 755 "$tmp"
    if [ "$name" = "cli-craft" ]; then
        "$tmp" --version
    fi
    if ln "$tmp" "$dest/$name" 2>/dev/null; then
        rm -f "$tmp"
    else
        mv -n "$tmp" "$dest/$name"
    fi
}

install_one "cli-craft"
install_one "cli-craft-runtime"
echo "Installed Cli-craft to $dest"
