#!/usr/bin/env bash
# No distribution credentials. This is the Slint Xcode target for Apple Silicon simulators.
set -euo pipefail
apple=src-tauri/gen/apple
: "${RUNNER_TEMP:?}"
if [[ "${GITHUB_ACTIONS:-}" == true ]]; then
  : "${GITHUB_RUN_NUMBER:?Missing development build number}"
fi
run="${GITHUB_RUN_NUMBER:-1}"
if [[ ! "$run" =~ ^[1-9][0-9]*$ ]]; then
  echo "Expected a positive integer GITHUB_RUN_NUMBER." >&2
  exit 1
fi
build="$RUNNER_TEMP/bodo-ios"
mkdir -p "$apple/assets" "$apple/Externals" "$RUNNER_TEMP/package"
xcodebuild -project "$apple/bododownload.xcodeproj" -scheme bododownload_iOS \
  -configuration debug -destination 'generic/platform=iOS Simulator' \
  -derivedDataPath "$build" CODE_SIGNING_ALLOWED=NO \
  PRODUCT_BUNDLE_IDENTIFIER=com.bododownload.client.dev \
  MARKETING_VERSION="$(node -p 'require("./src-tauri/tauri.conf.json").version')" \
  CURRENT_PROJECT_VERSION="$run" BODO_DEV_BUILD="$run" build
app="$build/Build/Products/debug-iphonesimulator/BodoDownload.app"
test -x "$app/BodoDownload"
test "$(plutil -extract CFBundleIdentifier raw "$app/Info.plist")" = com.bododownload.client.dev
test "$(plutil -extract CFBundleVersion raw "$app/Info.plist")" = "$run"
test "$(plutil -extract DTPlatformName raw "$app/Info.plist")" = iphonesimulator
codesign --force --sign - "$app"
codesign --verify --strict "$app"
ditto -c -k --keepParent "$app" "$RUNNER_TEMP/package/BodoDownload-Dev-Simulator.zip"
