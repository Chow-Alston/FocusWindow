#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
test -n "$version"
build=macos/dist
app="$build/FocusWindow.app"
rm -rf "$build"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
xcrun swiftc -target x86_64-apple-macos14.0 macos/Policy.swift macos/PolicyTests.swift -o "$build/policy-tests"
"$build/policy-tests"
rm "$build/policy-tests"
xcrun swiftc -swift-version 5 -O -target x86_64-apple-macos14.0 -framework AppKit -framework ApplicationServices -framework Security macos/Policy.swift macos/main.swift -o "$app/Contents/MacOS/FocusWindow"
cp macos/Info.plist "$app/Contents/Info.plist"
cp LICENSE "$app/Contents/Resources/LICENSE"
cp macos/README.md "$app/Contents/Resources/README.md"
plutil -lint "$app/Contents/Info.plist"
test "$(lipo -archs "$app/Contents/MacOS/FocusWindow")" = x86_64
codesign --force --sign - "$app"
codesign --verify --strict --verbose=2 "$app"
name="FocusWindow-Workspace-v${version}-macos-x64.zip"
ditto -c -k --sequesterRsrc --keepParent "$app" "$build/$name"
(cd "$build"; shasum -a 256 "$name" > "$name.sha256")
