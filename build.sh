#!/bin/bash
# Builds Encore.app (ad-hoc signed): the Rust engine (engine/) as a static library, linked into the Swift app.
# Usage: ./build.sh
set -euo pipefail
cd "$(dirname "$0")"
APP=Encore.app
STAGE=build/$APP
rm -rf "$STAGE"
mkdir -p "$STAGE/Contents/MacOS" "$STAGE/Contents/Resources"

# Rust engine. .cargo/config.toml pins Apple's clang and the macOS 26 deployment target.
cargo build --release --manifest-path engine/Cargo.toml --target aarch64-apple-darwin
ENGINE_LIB=engine/target/aarch64-apple-darwin/release

# The engine's native dependencies, from `cargo rustc --release --lib --crate-type staticlib -- --print native-static-libs`.
ENGINE_LINK=(-framework AppKit -framework CoreAudio -framework CoreFoundation -framework CoreGraphics
  -framework Foundation -framework Security -liconv -lobjc)

swiftc -O -parse-as-library -target arm64-apple-macos26.0 Sources/*.swift \
  -import-objc-header engine/include/encore.h \
  -L "$ENGINE_LIB" -lencore "${ENGINE_LINK[@]}" \
  -framework AppKit -framework SwiftUI -framework AVFoundation -framework CoreImage -framework ImageIO \
  -o "$STAGE/Contents/MacOS/Encore"

cat > "$STAGE/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>io.github.mzc6101.encore</string>
<key>CFBundleName</key><string>Encore</string>
<key>CFBundleDisplayName</key><string>Encore</string>
<key>CFBundleExecutable</key><string>Encore</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>0.1</string>
<key>CFBundleVersion</key><string>1</string>
<key>LSUIElement</key><true/>
<key>LSMinimumSystemVersion</key><string>26.0</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSAudioCaptureUsageDescription</key><string>Encore reads the level of the music playing to animate its waveform. Audio is never recorded or stored.</string>
<key>NSAppleEventsUsageDescription</key><string>Encore reads and controls what is playing in Music, Spotify, and YouTube Music in Safari or Chrome.</string>
</dict></plist>
PLIST

if [ ! -d vendor/out ] && [ -x vendor/build-adapter.sh ]; then ./vendor/build-adapter.sh; fi
if [ -d vendor/out ]; then
  ADAPTER="$STAGE/Contents/Resources/mediaremote-adapter"
  mkdir -p "$ADAPTER"
  cp -R vendor/out/MediaRemoteAdapter.framework "$ADAPTER/"
  cp vendor/out/mediaremote-adapter.pl "$ADAPTER/"
  [ -f vendor/out/LICENSE ] && cp vendor/out/LICENSE "$ADAPTER/LICENSE"
fi

codesign --force --deep -s - "$STAGE"
# Replace the previous build only once this one is complete.
rm -rf "$APP"
mv "$STAGE" "$APP"
echo "Built $APP"
