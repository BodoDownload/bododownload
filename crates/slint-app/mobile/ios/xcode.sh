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
if [[ $CONFIGURATION = release || $CONFIGURATION = Release ]]; then
    profile=release
    args+=(--release)
fi
export TAURI_CONFIG="{\"version\":\"$MARKETING_VERSION\",\"identifier\":\"$PRODUCT_BUNDLE_IDENTIFIER\"}"
unset SDKROOT CFLAGS CXXFLAGS LDFLAGS
cargo rustc --locked --features production --lib --crate-type staticlib --target "$target" ${args[@]+"${args[@]}"}
output="$SRCROOT/Externals/arm64/$CONFIGURATION"
mkdir -p "$output"
cp "${CARGO_TARGET_DIR:-target}/$target/$profile/libbododownload_slint.a" "$output/libapp.a"
