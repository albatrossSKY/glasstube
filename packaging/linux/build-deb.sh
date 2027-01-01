#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:-0.1.0}"
ARCH="${2:-amd64}"
BIN_PATH="${3:-target/release/glasstube}"
OUT_DIR="dist"
STAGE="target/deb-stage"

rm -rf "$STAGE"
mkdir -p "$STAGE/DEBIAN" "$STAGE/usr/bin" "$STAGE/usr/share/applications" "$STAGE/usr/share/pixmaps" "$OUT_DIR"

cp "$BIN_PATH" "$STAGE/usr/bin/glasstube"
chmod 755 "$STAGE/usr/bin/glasstube"
cp packaging/linux/glasstube.desktop "$STAGE/usr/share/applications/glasstube.desktop"
cp packaging/icons/glasstube-256.png "$STAGE/usr/share/pixmaps/glasstube.png"
for sz in 32 48 64 128 256 512; do
  mkdir -p "$STAGE/usr/share/icons/hicolor/${sz}x${sz}/apps"
  cp "packaging/icons/glasstube-${sz}.png" "$STAGE/usr/share/icons/hicolor/${sz}x${sz}/apps/glasstube.png"
done

cat > "$STAGE/DEBIAN/control" <<EOF
Package: glasstube
Version: ${VERSION}
Section: sound
Priority: optional
Architecture: ${ARCH}
Maintainer: GlassTube Contributors
Depends: libasound2, libwebkit2gtk-4.1-0, libgtk-3-0, libvulkan1
Description: GlassTube — Pure-Rust native desktop client for YouTube Music
 Optical Liquid Glass UI, Studio Sound Lab DSP, Bit-Perfect output,
 synced karaoke lyrics, Hi-Res local FLAC matching, and offline cache.
EOF

dpkg-deb --build "$STAGE" "$OUT_DIR/glasstube_${VERSION}_${ARCH}.deb"
echo "Built $OUT_DIR/glasstube_${VERSION}_${ARCH}.deb"
