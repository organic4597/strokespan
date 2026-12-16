#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
export MACOSX_DEPLOYMENT_TARGET=13.0
version=$(awk -F'"' '/^version = / {print $2; exit}' Cargo.toml)
short_version=$(printf "%s" "$version" | cut -d- -f1)
out=target/macos
mkdir -p "$out"
stage=$(mktemp -d "$out/build.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT
app="$stage/StrokeSpan.app"
bin="$app/Contents/MacOS"
resources="$app/Contents/Resources"
mkdir -p "$bin" "$resources"

cargo build --locked --release -p pencil-display --bin pencil-display
cargo rustc --locked --release -p pencil-display --lib --crate-type staticlib
cp target/release/pencil-display "$bin/pencil-display"
cp assets/StrokeSpan.icns macos/Devices.png "$resources/"
swiftc -O -parse-as-library -target arm64-apple-macosx13.0 \
    -import-objc-header macos/Bridge.h macos/App.swift macos/Host.swift macos/Updates.swift \
    macos/ConnectionView.swift macos/SettingsView.swift macos/Overlay.swift target/release/libpencil_display.a \
    -framework Security -framework CoreMedia -framework CoreVideo -framework VideoToolbox \
    -framework ScreenCaptureKit -liconv -Xlinker -dead_strip -o "$bin/StrokeSpan"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>online.pyochang.strokespan.macos</string>
  <key>CFBundleName</key><string>StrokeSpan</string>
  <key>CFBundleDisplayName</key><string>StrokeSpan</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleExecutable</key><string>StrokeSpan</string>
  <key>CFBundleIconFile</key><string>StrokeSpan</string>
  <key>StrokeSpanVersion</key><string>$version</string>
  <key>CFBundleShortVersionString</key><string>$short_version</string>
  <key>CFBundleVersion</key><string>$short_version</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>같은 네트워크의 iPad와 선택한 화면을 공유합니다.</string>
  <key>NSPrincipalClass</key><string>NSApplication</string>
</dict></plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - "$bin/pencil-display"
codesign --force --sign - "$app"
codesign --verify --strict --deep "$app"
"$bin/StrokeSpan" --help >/dev/null

if [[ ${1:-} == --check ]]; then
    swiftc -parse-as-library -target arm64-apple-macosx13.0 -import-objc-header macos/Bridge.h \
        macos/Host.swift macos/Updates.swift macos/Overlay.swift macos/tests/HostChecks.swift target/release/libpencil_display.a \
        -framework Security -framework CoreMedia -framework CoreVideo -framework VideoToolbox \
        -framework ScreenCaptureKit -liconv -Xlinker -dead_strip -o "$out/host-checks"
    "$out/host-checks"
fi
if [[ -e "$out/StrokeSpan.app" ]]; then mv "$out/StrokeSpan.app" "$stage/previous.app"; fi
mv "$app" "$out/StrokeSpan.app"
echo "Built $out/StrokeSpan.app"
