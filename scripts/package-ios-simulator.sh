#!/usr/bin/env bash
# No distribution credentials. This is the Slint Xcode target for Apple Silicon simulators.
set -euo pipefail
apple=src-tauri/gen/apple
: "${RUNNER_TEMP:?}"
build="$RUNNER_TEMP/bodo-ios"
mkdir -p "$apple/assets" "$apple/Externals" "$RUNNER_TEMP/package"
xcodebuild -project "$apple/bododownload.xcodeproj" -scheme bododownload_iOS \
  -configuration debug -destination 'generic/platform=iOS Simulator' \
  -derivedDataPath "$build" CODE_SIGNING_ALLOWED=NO \
  PRODUCT_BUNDLE_IDENTIFIER=com.bododownload.client.dev \
  MARKETING_VERSION="$(node -p 'require("./src-tauri/tauri.conf.json").version')" \
  CURRENT_PROJECT_VERSION="${GITHUB_RUN_NUMBER:-1}" build
app="$build/Build/Products/debug-iphonesimulator/BodoDownload.app"
test -x "$app/BodoDownload"
test "$(plutil -extract CFBundleIdentifier raw "$app/Info.plist")" = com.bododownload.client.dev
codesign --force --sign - "$app"
ditto -c -k --keepParent "$app" "$RUNNER_TEMP/package/BodoDownload-Dev-Simulator.zip"
