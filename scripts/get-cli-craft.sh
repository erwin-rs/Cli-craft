#!/bin/sh
# Zero-install Linux/macOS bootstrapper for Cli-craft (uses only built-in curl and tar).
# Downloads precompiled cli-craft + cli-craft-runtime from GitHub Releases and verifies SHA-256.
# Set CLI_CRAFT_INSTALL_DIR for a custom, project-local, or temporary installation directory.
set -eu

REPO="erwin-rs/Cli-craft"
OS=$(uname -s)
ARCH=$(uname -m)

case "$OS" in
    Linux)  os_slug="linux" ;;
    Darwin) os_slug="macos" ;;
    *) echo "Unsupported OS: $OS (use scripts/get-cli-craft.ps1 on Windows)" >&2; exit 1 ;;
esac

case "$ARCH" in
    x86_64|amd64) arch_slug="x86_64" ;;
    arm64|aarch64) arch_slug="arm64" ;;
    *) echo "Unsupported architecture: $ARCH" >&2; exit 1 ;;
esac

VERSION="${CLI_CRAFT_VERSION:-latest}"
if [ "$VERSION" = "latest" ]; then
    API_URL="https://api.github.com/repos/$REPO/releases/latest"
else
    case "$VERSION" in v*) ;; *) VERSION="v$VERSION" ;; esac
    API_URL="https://api.github.com/repos/$REPO/releases/tags/$VERSION"
fi

JSON=$(curl -fsSL -H "User-Agent: cli-craft-bootstrap" "$API_URL")
ASSET_URL=$(printf '%s\n' "$JSON" | grep -oE '"browser_download_url":[[:space:]]*"[^"]+'"${os_slug}-${arch_slug}"'\.tar\.gz"' | head -n 1 | sed 's/.*"browser_download_url":[[:space:]]*"\([^"]*\)".*/\1/')
SUMS_URL=$(printf '%s\n' "$JSON" | grep -oE '"browser_download_url":[[:space:]]*"[^"]+/SHA256SUMS"' | head -n 1 | sed 's/.*"browser_download_url":[[:space:]]*"\([^"]*\)".*/\1/')

if [ -z "$ASSET_URL" ]; then
    echo "No prebuilt archive found for ${os_slug}-${arch_slug} in $REPO ($VERSION)." >&2
    exit 1
fi

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
ARCHIVE="$WORK/$(basename "$ASSET_URL")"
curl -fsSL "$ASSET_URL" -o "$ARCHIVE"

# Never install an archive that cannot be verified.
if [ -z "$SUMS_URL" ]; then
    echo "Release $VERSION has no SHA256SUMS, so the archive cannot be verified. Nothing was installed." >&2
    exit 1
fi
curl -fsSL "$SUMS_URL" -o "$WORK/SHA256SUMS"
NAME=$(basename "$ARCHIVE")
EXPECTED=$(awk -v name="$NAME" '{ file=$2; sub(/^\*/, "", file); if (file == name) print $1 }' "$WORK/SHA256SUMS")
if ! printf '%s' "$EXPECTED" | grep -Eq '^[0-9a-fA-F]{64}$'; then
    echo "Expected exactly one checksum for $NAME in SHA256SUMS. Nothing was installed." >&2
    exit 1
fi
if command -v sha256sum >/dev/null 2>&1; then
    ACTUAL=$(sha256sum "$ARCHIVE" | awk '{print $1}')
else
    ACTUAL=$(shasum -a 256 "$ARCHIVE" | awk '{print $1}')
fi
if [ "$ACTUAL" != "$EXPECTED" ]; then
    echo "SHA-256 mismatch for $NAME: expected $EXPECTED, got $ACTUAL" >&2
    exit 1
fi

mkdir -p "$WORK/extracted"
tar -xzf "$ARCHIVE" -C "$WORK/extracted"

INSTALLER=$(find "$WORK/extracted" -name "install-local.sh" | head -n 1)
DEST="${CLI_CRAFT_INSTALL_DIR:-$HOME/.local/bin}"
if [ -z "$INSTALLER" ]; then
    echo "The archive has no installer. Nothing was installed." >&2
    exit 1
fi
sh "$INSTALLER" "$DEST"
