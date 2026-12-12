#!/bin/sh
# run cargo build --release first
set -e
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="$(cat "$ROOT/VERSION")"
ARCH="$(dpkg --print-architecture)"
BIN="${BIN:-$ROOT/target/release/drzreplay}"
[ -x "$BIN" ] || { echo "no $BIN: run cargo build --release first" >&2; exit 1; }
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
P="$ROOT/packaging"
D="$P/debian"
F="$P/files"

install -d "$STAGE/DEBIAN" "$STAGE/usr/bin" \
    "$STAGE/usr/share/drzreplay/assets/icons" "$STAGE/usr/share/drzreplay/assets/sounds" \
    "$STAGE/usr/share/applications" "$STAGE/usr/share/icons/hicolor/scalable/apps" \
    "$STAGE/usr/share/doc/drzreplay" "$STAGE/etc/xdg/autostart"

install -m 755 "$BIN" "$STAGE/usr/bin/drzreplay"
install -m 644 "$ROOT"/assets/icons/*.svg "$STAGE/usr/share/drzreplay/assets/icons/"
install -m 644 "$ROOT/assets/sounds/click.wav" "$STAGE/usr/share/drzreplay/assets/sounds/"
install -m 644 "$ROOT/assets/icons/drzreplay.svg" "$STAGE/usr/share/icons/hicolor/scalable/apps/drzreplay.svg"
install -m 644 "$F/drzreplay.desktop" "$STAGE/usr/share/applications/com.drz.DrzReplay.desktop"
install -m 644 "$F/drzreplay-autostart.desktop" "$STAGE/etc/xdg/autostart/drzreplay.desktop"
{
    echo "DrzReplay $VERSION"
    echo
    echo "Program code: MIT License."
    echo
    cat "$ROOT/assets/CREDITS.txt"
} > "$STAGE/usr/share/doc/drzreplay/copyright"
chmod 644 "$STAGE/usr/share/doc/drzreplay/copyright"
printf '%s\n' /etc/xdg/autostart/drzreplay.desktop > "$STAGE/DEBIAN/conffiles"
for s in postinst prerm postrm; do install -m 755 "$D/$s" "$STAGE/DEBIAN/$s"; done
SIZE="$(du -sk --exclude=DEBIAN "$STAGE" | cut -f1)"
sed -e "s/@VERSION@/$VERSION/" -e "s/@ARCH@/$ARCH/" -e "s/@SIZE@/$SIZE/" "$D/control.in" > "$STAGE/DEBIAN/control"

find "$STAGE" -type d -exec chmod 755 {} +
mkdir -p "$ROOT/dist"
OUT="$ROOT/dist/drzreplay_${VERSION}_${ARCH}.deb"
dpkg-deb --root-owner-group -Zxz --build "$STAGE" "$OUT" >/dev/null
echo "$OUT"
