#!/bin/bash
# Makes AppIcon.icns: a keyboard (two key clusters) with a round trackpad between them.
# Run on a Mac (needs qlmanage or rsvg-convert, sips, iconutil). Usage: make-icon.sh <output.icns>
# build-macos-app.sh calls this; the generated .icns is not committed.
set -euo pipefail

out="${1:?usage: make-icon.sh <output.icns>}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# Plain shapes only. Every outline is a full border (no single-sided accent lines).
cat > "$work/icon.svg" <<'SVG'
<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">
  <rect x="64" y="64" width="896" height="896" rx="200" fill="#1d3557"/>
  <g fill="#f1faee">
    <!-- left half: 3 x 3 keys -->
    <rect x="112" y="250" width="110" height="110" rx="26"/>
    <rect x="112" y="380" width="110" height="110" rx="26"/>
    <rect x="112" y="510" width="110" height="110" rx="26"/>
    <rect x="242" y="200" width="110" height="110" rx="26"/>
    <rect x="242" y="330" width="110" height="110" rx="26"/>
    <rect x="242" y="460" width="110" height="110" rx="26"/>
    <rect x="372" y="230" width="110" height="110" rx="26"/>
    <rect x="372" y="360" width="110" height="110" rx="26"/>
    <rect x="372" y="490" width="110" height="110" rx="26"/>
    <!-- right half: 3 x 3 keys -->
    <rect x="802" y="250" width="110" height="110" rx="26"/>
    <rect x="802" y="380" width="110" height="110" rx="26"/>
    <rect x="802" y="510" width="110" height="110" rx="26"/>
    <rect x="672" y="200" width="110" height="110" rx="26"/>
    <rect x="672" y="330" width="110" height="110" rx="26"/>
    <rect x="672" y="460" width="110" height="110" rx="26"/>
    <rect x="542" y="230" width="110" height="110" rx="26"/>
    <rect x="542" y="360" width="110" height="110" rx="26"/>
    <rect x="542" y="490" width="110" height="110" rx="26"/>
  </g>
  <!-- trackpad: a round pad with a full outline and a small touch point -->
  <circle cx="512" cy="795" r="115" fill="#457b9d" stroke="#f1faee" stroke-width="22"/>
  <circle cx="512" cy="795" r="28" fill="#f1faee"/>
</svg>
SVG

base="$work/base.png"
if command -v rsvg-convert >/dev/null 2>&1; then
    rsvg-convert -w 1024 -h 1024 "$work/icon.svg" -o "$base"
else
    # Quick Look renders SVG on every Mac: it writes <file>.png next to the output directory.
    qlmanage -t -s 1024 -o "$work" "$work/icon.svg" >/dev/null 2>&1
    mv "$work/icon.svg.png" "$base"
fi

iconset="$work/AppIcon.iconset"
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$base" --out "$iconset/icon_${size}x${size}.png" >/dev/null
    sips -z "$((size * 2))" "$((size * 2))" "$base" --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$out"
echo "wrote $out"
