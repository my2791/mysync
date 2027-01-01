#!/bin/sh
# Archives the iOS apps as the App Store wants them and, asked to, sends them
# to TestFlight. Run it on a Mac with Xcode, after scripts/build-apple.sh.
#
#   MYSYNC_TEAM=XXXXXXXXXX sh scripts/testflight.sh                  archive all nine; nothing leaves this Mac
#   MYSYNC_TEAM=XXXXXXXXXX sh scripts/testflight.sh upload           archive and upload all nine
#   MYSYNC_TEAM=XXXXXXXXXX sh scripts/testflight.sh upload Myvault   only the ones named
#
# MYSYNC_TEAM is the Apple Developer team that signs them (a paid one; the
# ten characters under Membership on developer.apple.com). Each app needs
# its record in App Store Connect before its first upload.
#
# Xcode signs in to Apple as the account in Xcode → Settings → Accounts, or,
# when all three of these are set, with an App Store Connect API key:
#   ASC_KEY_PATH (the .p8 file), ASC_KEY_ID, ASC_ISSUER_ID
#
# The build number is the minute this ran (UTC), so a later run always has a
# higher one, as Apple asks; MYSYNC_BUILD sets another. The version (0.1) is
# MARKETING_VERSION in the project.
set -eu
cd "$(dirname "$0")/.."

: "${MYSYNC_TEAM:?set MYSYNC_TEAM to your Apple Developer team}"
BUILD=${MYSYNC_BUILD:-$(date -u +%Y%m%d%H%M)}
PROJECT=apple/Mysync/Mysync.xcodeproj
OUT=target/testflight

UPLOAD=no
if [ "${1:-}" = upload ]; then
  UPLOAD=yes
  shift
fi
[ $# -gt 0 ] || set -- Mynotes Myvault Mytasks Mycontacts Myrepos Myfiles Mybooks Myrecipes Myfinance

if [ ! -d apple/MysyncCore/MysyncCoreFFI.xcframework ]; then
  echo "run scripts/build-apple.sh first" >&2
  exit 1
fi

# Lets Xcode make the certificate and the profiles it needs; with a key, as
# that key.
set_sign() {
  if [ -n "${ASC_KEY_PATH:-}" ] && [ -n "${ASC_KEY_ID:-}" ] && [ -n "${ASC_ISSUER_ID:-}" ]; then
    SIGN="-allowProvisioningUpdates -authenticationKeyPath $ASC_KEY_PATH -authenticationKeyID $ASC_KEY_ID -authenticationKeyIssuerID $ASC_ISSUER_ID"
  else
    SIGN=-allowProvisioningUpdates
  fi
}
set_sign

mkdir -p "$OUT"
cat > "$OUT/ExportOptions.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>method</key>
	<string>app-store-connect</string>
	<key>destination</key>
	<string>upload</string>
	<key>teamID</key>
	<string>$MYSYNC_TEAM</string>
	<key>signingStyle</key>
	<string>automatic</string>
	<key>manageAppVersionAndBuildNumber</key>
	<false/>
</dict>
</plist>
EOF

for app in "$@"; do
  rm -rf "$OUT/$app.xcarchive"
  # shellcheck disable=SC2086
  xcodebuild archive -project "$PROJECT" -scheme "$app" -configuration Release \
    -destination 'generic/platform=iOS' -archivePath "$OUT/$app.xcarchive" \
    DEVELOPMENT_TEAM="$MYSYNC_TEAM" CURRENT_PROJECT_VERSION="$BUILD" $SIGN
done

if [ "$UPLOAD" = no ]; then
  echo "Archived build $BUILD in $OUT: $*. Nothing was uploaded."
  exit 0
fi

# The uploads run side by side: each one mostly waits for Apple, two or three
# minutes an app. Each writes to a log of its own, shown when it has ended,
# so that the lines of one do not land among another's.
for app in "$@"; do
  # shellcheck disable=SC2086
  xcodebuild -exportArchive -archivePath "$OUT/$app.xcarchive" \
    -exportOptionsPlist "$OUT/ExportOptions.plist" -exportPath "$OUT/$app" $SIGN \
    > "$OUT/$app.upload.log" 2>&1 &
  eval "pid_$app=$!"
done
failed=
for app in "$@"; do
  eval "pid=\$pid_$app"
  if wait "$pid"; then result=uploaded; else result=FAILED; failed="$failed $app"; fi
  echo "== $app: $result"
  cat "$OUT/$app.upload.log"
done
if [ -n "$failed" ]; then
  echo "Build $BUILD: the upload failed for$failed (the others went through)." >&2
  exit 1
fi
echo "Uploaded build $BUILD: $*. It shows in TestFlight when Apple has processed it."
