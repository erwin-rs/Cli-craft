#!/bin/sh
# Run inside an extracted release directory with a trusted SHA256SUMS.
set -eu
cd "$(dirname "$0")"
if command -v sha256sum >/dev/null; then
    sha256sum -c SHA256SUMS
else
    shasum -a 256 -c SHA256SUMS
fi
dest=${1:-"$HOME/.local/bin"}
case $dest in /*) ;; *) echo 'Choose an absolute installation directory.' >&2; exit 2 ;; esac
mkdir -p "$dest"
tmp=$(mktemp "$dest/.cli-craft.XXXXXX")
trap 'rm -f "$tmp"' EXIT
cp cli-craft "$tmp"
chmod 755 "$tmp"
"$tmp" --version
if [ -e "$dest/cli-craft" ] || [ -L "$dest/cli-craft" ]; then
    echo 'Destination exists. Use another directory to test this SDK.' >&2
    exit 1
fi
ln "$tmp" "$dest/cli-craft"
