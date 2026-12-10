#!/bin/sh
# Builds dist/Meetlog.app so macOS permissions attach to the app, not the shell.
set -e
cd "$(dirname "$0")/.."

cargo build --release

APP=dist/Meetlog.app
rm -rf dist
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Meetlog</string>
    <key>CFBundleDisplayName</key><string>Meetlog</string>
    <key>CFBundleIdentifier</key><string>dev.marmanvii.meetlog</string>
    <key>CFBundleExecutable</key><string>meetlog</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>0.1.0</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSMicrophoneUsageDescription</key>
    <string>Meetlog records your microphone to transcribe meetings.</string>
</dict>
</plist>
PLIST

cp target/release/meetlog "$APP/Contents/MacOS/meetlog"
codesign --force --sign - "$APP" >/dev/null 2>&1
echo "built $APP"
