#!/bin/bash
# Build the macOS app bundle with its dedicated 1024px icon.
# Использование: tools/make_app.sh [--debug] [--yaamp [--winamp-icon]] (по умолчанию release).
set -euo pipefail
cd "$(dirname "$0")/.."

PROFILE=release
if [ "${1:-}" = "--debug" ]; then
  PROFILE=debug
  shift
fi

BUILD_ARGS=(--locked)
if [ "$PROFILE" = release ]; then BUILD_ARGS+=(--release); fi

# Сборка бинарника. Три режима:
#  - MACOS_UNIVERSAL=1 — обе арки (arm64 + x86_64) и lipo в universal (CI: раннер macOS);
#  - MACOS_TARGET=<triple> — одна кросс-арка;
#  - иначе — нативно под хост (локальная сборка на Apple Silicon).
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
# Имя задаётся один раз в build.rs (APP_NAME): здесь только читаем, чтобы не дублировать.
NAME=$(sed -n 's/^const APP_NAME: &str = "\(.*\)";/\1/p' build.rs)
EXE=yamusic-rs
IDENTIFIER=ru.spolzermod.yamusic-rs
if [ "${1:-}" = "--yaamp" ]; then
  NAME=$(sed -n 's/^const MINI_NAME: &str = "\(.*\)";/\1/p' build.rs)
  EXE="$NAME"
  IDENTIFIER="$IDENTIFIER.yaamp"
fi
APP="target/$PROFILE/$NAME.app"

if [ "${MACOS_UNIVERSAL:-}" = "1" ]; then
  # Кросс-сборка x86_64 нужна только здесь: без std под цель rustc падает на
  # «can't find crate for core», поэтому проверяем заранее и подсказываем лечение.
  LIBDIR=$(rustc --print target-libdir --target x86_64-apple-darwin 2>/dev/null || true)
  if [ -z "$LIBDIR" ] || [ ! -d "$LIBDIR" ]; then
    echo "Нет std под x86_64-apple-darwin: rustup target add x86_64-apple-darwin" >&2
    echo "Если rustc из Homebrew, он цели не видит: поставьте rustup-тулчейн первым в PATH." >&2
    exit 1
  fi
  cargo build "${BUILD_ARGS[@]}" --target aarch64-apple-darwin
  cargo build "${BUILD_ARGS[@]}" --target x86_64-apple-darwin
  BIN="target/$PROFILE/yamusic-rs-universal"
  lipo -create \
    "target/aarch64-apple-darwin/$PROFILE/yamusic-rs" \
    "target/x86_64-apple-darwin/$PROFILE/yamusic-rs" \
    -output "$BIN"
elif [ -n "${MACOS_TARGET:-}" ]; then
  cargo build "${BUILD_ARGS[@]}" --target "$MACOS_TARGET"
  BIN="target/$MACOS_TARGET/$PROFILE/yamusic-rs"
else
  cargo build "${BUILD_ARGS[@]}"
  BIN="target/$PROFILE/yamusic-rs"
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/$EXE"

# Generate the iconset from the macOS artwork.
ICONSET="$APP/Contents/Resources/AppIcon.iconset"
TMP=$(mktemp -d)
trap 'rm -rf "$TMP" "$ICONSET"' EXIT
mkdir -p "$ICONSET"
if [ "${1:-}" = "--yaamp" ]; then
  ICON="$HOME/Library/Application Support/yamusic-rs/YaAmp/icon.png"
  if [ "${2:-}" = "--winamp-icon" ]; then
    ICON=icons/winamp_84127.png
  elif [ ! -f "$ICON" ]; then
    ICON=icons/yaamp.png
  fi
  if cmp -s "$ICON" icons/winamp_84127.png; then
    cp icons/winamp_84127.txt "$APP/Contents/Resources/Winamp-Icon.txt"
  fi
  cp "$ICON" "$TMP/base.png"
else
  cp packaging/macos/icon.png "$TMP/base.png"
fi
for n in 16 32 64 128 256 512 1024; do
  sips -z "$n" "$n" "$TMP/base.png" --out "$TMP/$n.png" >/dev/null
done
cp "$TMP/16.png"   "$ICONSET/icon_16x16.png"
cp "$TMP/32.png"   "$ICONSET/icon_16x16@2x.png"
cp "$TMP/32.png"   "$ICONSET/icon_32x32.png"
cp "$TMP/64.png"   "$ICONSET/icon_32x32@2x.png"
cp "$TMP/128.png"  "$ICONSET/icon_128x128.png"
cp "$TMP/256.png"  "$ICONSET/icon_128x128@2x.png"
cp "$TMP/256.png"  "$ICONSET/icon_256x256.png"
cp "$TMP/512.png"  "$ICONSET/icon_256x256@2x.png"
cp "$TMP/512.png"  "$ICONSET/icon_512x512.png"
cp "$TMP/1024.png" "$ICONSET/icon_512x512@2x.png"
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"
# Набор PNG — временный: удаляем до подписи, иначе codesign запечатает эти файлы,
# trap уберёт их после подписи, и печать бандла станет недействительной.
rm -rf "$ICONSET"

cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleName</key><string>$NAME</string>
	<key>CFBundleDisplayName</key><string>$NAME</string>
	<key>CFBundleExecutable</key><string>$EXE</string>
	<key>CFBundleIdentifier</key><string>$IDENTIFIER</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>CFBundleShortVersionString</key><string>$VERSION</string>
	<key>CFBundleVersion</key><string>$VERSION</string>
	<key>CFBundleIconFile</key><string>AppIcon</string>
	<key>LSMinimumSystemVersion</key><string>12.0</string>
	<key>NSHighResolutionCapable</key><true/>
	<key>LSApplicationCategoryType</key><string>public.app-category.music</string>
</dict>
</plist>
EOF

# Ad-hoc подпись: без неё передача бандла на другой мак упрётся в Gatekeeper.
codesign --force --sign - "$APP" >/dev/null 2>&1 || echo "codesign не сработал — локально запустится и так"

echo "Готово: $APP"
echo "Запуск: open \"$APP\""
