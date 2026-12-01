#!/bin/bash
# Builds "Toucan Studio.app" and puts it in ~/Applications. Run this on a Mac (the first time, and again to update).
#
#   studio/app/packaging/build-macos-app.sh
#
# Environment:
#   CARGO_TARGET_DIR  where cargo builds (default: ~/Library/Caches/toucan-studio-app; never a shared folder)
#   DEST_DIR          where the app is placed (default: ~/Applications)
set -euo pipefail

die() { echo "error: $*" >&2; exit 1; }

[ "$(uname -s)" = "Darwin" ] || die "このスクリプトは Mac 上で実行してください"
command -v cargo >/dev/null 2>&1 || die "cargo が見つかりません（Rust をインストールしてください）"
command -v codesign >/dev/null 2>&1 || die "codesign が見つかりません（Xcode Command Line Tools が必要です）"

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
app_dir="$(cd "$here/.." && pwd)"
version="$(sed -n 's/^version *= *"\(.*\)"/\1/p' "$app_dir/Cargo.toml" | head -n 1)"
[ -n "$version" ] || die "Cargo.toml からバージョンを読めません"

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/Library/Caches/toucan-studio-app}"
dest_dir="${DEST_DIR:-$HOME/Applications}"
dest="$dest_dir/Toucan Studio.app"

echo "==> build (release, $(uname -m)) -> $CARGO_TARGET_DIR"
cargo build --release --locked --manifest-path "$app_dir/Cargo.toml"
binary="$CARGO_TARGET_DIR/release/toucan-studio"
[ -x "$binary" ] || die "ビルド結果が見つかりません: $binary"

echo "==> assemble the bundle (version $version)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
bundle="$work/Toucan Studio.app"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
cp "$binary" "$bundle/Contents/MacOS/toucan-studio"
sed "s/@VERSION@/$version/g" "$here/Info.plist" > "$bundle/Contents/Info.plist"
printf 'APPL????' > "$bundle/Contents/PkgInfo"
if ! "$here/make-icon.sh" "$bundle/Contents/Resources/AppIcon.icns"; then
    echo "warning: アイコンを作れませんでした（アイコンなしで続けます）" >&2
fi

echo "==> ad-hoc signature"
codesign --force --deep -s - "$bundle"
codesign --verify --deep --strict "$bundle"

echo "==> install -> $dest"
mkdir -p "$dest_dir"
if pgrep -x toucan-studio >/dev/null 2>&1; then
    echo "note: Toucan Studio が起動中です。置き換えたあと、いったん終了して開き直してください"
fi
if [ -e "$dest" ]; then
    rm -rf "$dest.bak"
    mv "$dest" "$dest.bak"
    echo "    前のアプリを $dest.bak に退避しました"
fi
mv "$bundle" "$dest"

echo "done: $dest"
echo "初回は Finder で「Toucan Studio」をダブルクリックします。開けない場合は右クリック →「開く」。"
