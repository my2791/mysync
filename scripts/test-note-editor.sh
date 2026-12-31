#!/bin/sh
# Runs apple/Tests/NoteEditorTests.swift: the notes app's own editor in a
# simulator, made for this and removed again. Run it on a Mac after
# scripts/build-apple.sh.
#
#   sh scripts/test-note-editor.sh           an iPhone, then an iPad
#   sh scripts/test-note-editor.sh iPhone    only that one; or iPad
set -eu
cd "$(dirname "$0")/.."
: "${MYSYNC_TEST_SERVER:?Set MYSYNC_TEST_SERVER to a disposable server that takes new accounts}"
families=${1:-iPhone iPad}
case $families in
    iPhone | iPad | 'iPhone iPad') ;;
    *) echo "Not a device this knows: $families" >&2; exit 2 ;;
esac
core=apple/MysyncCore
ffi=$core/MysyncCoreFFI.xcframework/ios-arm64-simulator
work=target/note-editor-tests
app=$work/NoteEditor.app
bundle=xyz.matasci.mynotes.editor-tests
rm -rf "$work"
mkdir -p "$app"

build() {
    xcrun --sdk iphonesimulator swiftc -target arm64-apple-ios16.0-simulator -swift-version 5 \
        -module-cache-path "$work/modules" -I "$ffi/Headers" -I "$work" -parse-as-library "$@"
}
build -emit-module -emit-module-path "$work/MysyncCore.swiftmodule" -emit-library -static -module-name MysyncCore \
    "$core"/Sources/MysyncCore/*.swift -o "$work/libMysyncCore.a"
set --
for file in apple/Mysync/Notes/*.swift apple/Mysync/Shared/*.swift apple/Mysync/Store/*.swift; do
    # Where the app starts: the test starts by itself.
    [ "$file" = apple/Mysync/Notes/MysyncApp.swift ] || set -- "$@" "$file"
done
build -module-name NoteEditorTests -L "$work" -L "$ffi" -lMysyncCore -lmysync_native -lsqlite3 -framework Security \
    "$@" apple/Tests/NoteEditorTests.swift -o "$app/NoteEditor"
cat > "$app/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleIdentifier</key><string>$bundle</string>
	<key>CFBundleExecutable</key><string>NoteEditor</string>
	<key>CFBundleName</key><string>NoteEditor</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>CFBundleShortVersionString</key><string>1.0</string>
	<key>CFBundleVersion</key><string>1</string>
	<key>MinimumOSVersion</key><string>16.0</string>
	<key>UIDeviceFamily</key><array><integer>1</integer><integer>2</integer></array>
	<key>UILaunchScreen</key><dict/>
	<key>NSAppTransportSecurity</key><dict><key>NSAllowsLocalNetworking</key><true/></dict>
</dict>
</plist>
PLIST
codesign --force --sign - "$app"

device=''
clean() {
    [ -n "$device" ] || return 0
    xcrun simctl shutdown "$device" 2> /dev/null || true
    xcrun simctl delete "$device" || true
    device=''
}
trap clean EXIT
trap 'exit 1' INT TERM

# One after the other: two that start for the first time are too much for a
# small Mac. What the test prints ends with PASSED or FAILED.
result=0
for family in $families; do
    case $family in
        iPhone) model='iPhone 17' ;;
        iPad) model='iPad Air 11-inch (M4)' ;;
    esac
    echo "== $family"
    device=$(xcrun simctl create "mysync editor test, $family" "$model")
    xcrun simctl bootstatus "$device" -b > /dev/null
    xcrun simctl install "$device" "$app"
    log=$work/$family.log
    SIMCTL_CHILD_MYSYNC_TEST_SERVER=$MYSYNC_TEST_SERVER xcrun simctl launch --console-pty "$device" "$bundle" > "$log" 2>&1 &
    test=$!
    for _ in $(seq 180); do
        kill -0 "$test" 2> /dev/null || break
        sleep 1
    done
    kill "$test" 2> /dev/null || true
    cat "$log"
    grep -q '^PASSED' "$log" || { echo "The test did not pass on the $family."; result=1; }
    clean
done
exit "$result"
