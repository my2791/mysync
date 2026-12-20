#!/bin/sh
# Runs the provider's portable Swift transaction code against the real core.
set -eu
cd "$(dirname "$0")/.."
: "${MYSYNC_TEST_SERVER:?Set MYSYNC_TEST_SERVER to a disposable server with object storage}"
export MACOSX_DEPLOYMENT_TARGET=13.0
work=target/file-provider-tests
mkdir -p "$work"
cargo build -p mysync-native
cargo run -q -p mysync-native --features bindgen --bin uniffi-bindgen -- \
    generate --library target/debug/libmysync_native.a --language swift --out-dir "$work"
cp "$work/mysync_nativeFFI.modulemap" "$work/module.modulemap"
swiftc -module-cache-path "$work/modules" -I "$work" -emit-module -emit-library -static -module-name MysyncCore \
    "$work/mysync_native.swift" apple/MysyncCore/Sources/MysyncCore/Transport.swift -o "$work/libMysyncCore.a"
set --
if [ "$(uname)" = Darwin ]; then set -- -framework Security; fi
swiftc -module-cache-path "$work/modules" -I "$work" -L "$work" -L target/debug -lMysyncCore -lmysync_native "$@" \
    apple/Mysync/FileLibrary/LibraryItem.swift apple/Mysync/FileLibrary/FileTransfer.swift \
    apple/Mysync/FileProvider/FileTree.swift apple/Mysync/FileProvider/Transaction.swift \
    apple/Mysync/FileProvider/UploadJournal.swift \
    apple/Mysync/FileProvider/ListingHistory.swift apple/Tests/FileProviderTests.swift -o "$work/test"
"$work/test"
