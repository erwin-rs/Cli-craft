#!/bin/sh
# Run inside an extracted Cli-craft release directory with a trusted SHA256SUMS.
# Installs cli-craft and cli-craft-runtime. Running it again updates an earlier Cli-craft.
# Usage: sh install-local.sh [target/bin/dir]
set -eu
dest=${1:-"$HOME/.local/bin"}
case $dest in
    /*) ;;
    *) dest="$PWD/$dest" ;;
esac
cd "$(dirname "$0")"
if command -v sha256sum >/dev/null 2>&1; then
    sha256sum -c SHA256SUMS
else
    shasum -a 256 -c SHA256SUMS
fi
mkdir -p "$dest"

# Look at both names before changing anything.
for name in cli-craft cli-craft-runtime; do
    if [ ! -f "$name" ]; then
        echo "Missing $name in this release directory." >&2
        exit 1
    fi
    if [ -L "$dest/$name" ]; then
        echo "$dest/$name is a link. Install into the directory of the real file, or remove the link." >&2
        exit 1
    fi
    if [ -e "$dest/$name" ]; then
        case $("$dest/$name" --version </dev/null 2>/dev/null || true) in
            "cli-craft "*|*'"cli-craft-runtime"'*) ;;
            *)
                echo "$dest/$name is another program. Choose a different directory." >&2
                exit 1
                ;;
        esac
    fi
done

for name in cli-craft-runtime cli-craft; do
    tmp=$(mktemp "$dest/.${name}.XXXXXX")
    trap 'rm -f "$tmp"' EXIT
    cp "$name" "$tmp"
    chmod 755 "$tmp"
    "$tmp" --version </dev/null >/dev/null
    mv -f "$tmp" "$dest/$name"
    trap - EXIT
done
"$dest/cli-craft" --version
echo "Installed Cli-craft to $dest"
case ":$PATH:" in
    *":$dest:"*) ;;
    *) echo "Add it to PATH: export PATH=\"$dest:\$PATH\"" ;;
esac
