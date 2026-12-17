#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
target="${1:-aarch64-apple-ios-sim}"
case "$target" in
    aarch64-apple-ios-sim|aarch64-apple-ios|x86_64-apple-ios) ;;
    *) echo "Expected a Rust iOS target" >&2; exit 1 ;;
esac
export IPHONEOS_DEPLOYMENT_TARGET=15.0
cargo build --locked --bin bododownload-slint --target "$target"
dir="${CARGO_TARGET_DIR:-target}/$target/debug"
bundle="$dir/BodoDownload.app"
mkdir -p "$bundle"
cp "$dir/bododownload-slint" "$bundle/BodoDownload"
cp mobile/ios/Info.plist "$bundle/"
sdk=iphonesimulator
if [[ "$target" == aarch64-apple-ios ]]; then sdk=iphoneos; fi
icons="$dir/icon-info.plist"
xcrun actool ../../src-tauri/gen/apple/Assets.xcassets \
    --compile "$bundle" --platform "$sdk" --app-icon AppIcon \
    --target-device iphone --target-device ipad \
    --minimum-deployment-target "$IPHONEOS_DEPLOYMENT_TARGET" \
    --output-partial-info-plist "$icons"
/usr/libexec/PlistBuddy -c "Merge '$icons'" "$bundle/Info.plist"
if [[ "$target" != aarch64-apple-ios ]]; then
    codesign --force --sign - "$bundle"
fi
echo "$bundle"
