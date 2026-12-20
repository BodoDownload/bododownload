#!/usr/bin/env bash
# The same Rust archive is linked into the simulator and App Store targets.
set -euo pipefail
cd "$(dirname "$0")/../.."
case "$PLATFORM_NAME" in
    iphoneos) target=aarch64-apple-ios ;;
    iphonesimulator) target=aarch64-apple-ios-sim ;;
    *) exit 2 ;;
esac
profile=debug
args=()
# The simulator package uses the development bundle ID and debug signing.
# Match the optimized native renderer used in the Android tester package.
if [[ $CONFIGURATION = release || $CONFIGURATION = Release ||
      ( $PLATFORM_NAME = iphonesimulator && $PRODUCT_BUNDLE_IDENTIFIER = com.bododownload.client.dev ) ]]; then
    profile=release
    args+=(--release)
fi
# Xcode passes custom build settings to this phase. Keep the updater's
# number in sync with the Info.plist that simctl and the Mac companion read.
if [[ $PLATFORM_NAME = iphonesimulator && $PRODUCT_BUNDLE_IDENTIFIER = com.bododownload.client.dev ]]; then
    [[ "$CURRENT_PROJECT_VERSION" =~ ^[1-9][0-9]*$ ]]
    export BODO_DEV_BUILD="$CURRENT_PROJECT_VERSION"
else
    unset BODO_DEV_BUILD
fi
export TAURI_CONFIG="{\"version\":\"$MARKETING_VERSION\",\"identifier\":\"$PRODUCT_BUNDLE_IDENTIFIER\"}"
unset SDKROOT CFLAGS CXXFLAGS LDFLAGS
cargo rustc --locked --features production --lib --crate-type staticlib --target "$target" ${args[@]+"${args[@]}"}
output="$SRCROOT/Externals/arm64/$CONFIGURATION"
mkdir -p "$output"
cp "${CARGO_TARGET_DIR:-target}/$target/$profile/libbododownload_slint.a" "$output/libapp.a"
