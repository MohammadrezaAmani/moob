#!/bin/sh
# moob installer: downloads the latest static binary from GitHub Releases.
#   curl -Ls https://raw.githubusercontent.com/mohammadrezaamani/moob/main/scripts/install.sh | sh
set -eu

REPO="mohammadrezaamani/moob"
DEST="${DEST:-$HOME/.local/bin}"

fail() { echo "moob install: $*" >&2; exit 1; }

case "$(uname -s)-$(uname -m)" in
    Linux-x86_64)  ARTIFACT="moob-x86_64-unknown-linux-musl.tar.gz";;
    Linux-aarch64) ARTIFACT="moob-aarch64-unknown-linux-musl.tar.gz";;
    Darwin-*)      ARTIFACT="moob-universal-apple-darwin.tar.gz";;
    *) fail "unsupported platform: $(uname -s)-$(uname -m) (on Windows download the .zip from Releases)";;
esac

URL="https://github.com/$REPO/releases/latest/download/$ARTIFACT"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

echo "⬇  downloading $URL"
curl -fL "$URL" -o "$TMP/moob.tar.gz"

tar xzf "$TMP/moob.tar.gz" -C "$TMP"
mkdir -p "$DEST"
BIN="moob"
[ -f "$TMP/moob" ] || BIN="moob-universal"
mv "$TMP/$BIN" "$DEST/moob"
chmod +x "$DEST/moob"

case ":$PATH:" in
    *":$DEST:"*) ;;
    *) echo "note: $DEST is not in PATH; add it with: export PATH=\"$DEST:\$PATH\"" >&2;;
esac

echo "✓ installed: $DEST/moob"
"$DEST/moob" --version
