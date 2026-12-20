#!/usr/bin/env bash
# Build the same NativeActivity for the signed APK and the Play bundle.
set -euo pipefail
cd "$(dirname "$0")/../../../.."
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-${NDK_HOME:?Set ANDROID_NDK_HOME}}"
case "$(uname -s)" in
    Darwin) host=darwin-x86_64 ;;
    Linux) host=linux-x86_64 ;;
    *) echo "Build Android on macOS or Linux." >&2; exit 1 ;;
esac
bin="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/$host/bin"
export CC_aarch64_linux_android="$bin/aarch64-linux-android24-clang"
export AR_aarch64_linux_android="$bin/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-Clink-arg=-Wl,-z,max-page-size=16384 -Clink-arg=-Wl,--no-undefined -Clink-arg=-lc++_static -Clink-arg=-lc++abi"
mode=${1:-debug}
profile=$mode
case "$mode" in
    debug)
        tasks=(:app:assembleUniversalDebug)
        # The tester APK keeps its debug signing key and application ID, but
        # ships the optimized renderer. Keep Rust off the stable updater too.
        if [[ ${BODO_TESTER:-false} == true ]]; then
            export TAURI_CONFIG="$(cat src-tauri/tauri.dev.conf.json)"
            profile=release
        else
            unset BODO_DEV_BUILD
        fi ;;
    release)
        unset BODO_DEV_BUILD
        [[ ${2:-} =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Expected an X.Y.Z version" >&2; exit 1; }
        export TAURI_CONFIG="{\"version\":\"$2\"}"
        tasks=(:app:assembleUniversalRelease :app:bundleUniversalRelease "-PbodoVersion=$2") ;;
    *) exit 2 ;;
esac
manifest=crates/slint-app/Cargo.toml
args=()
if [[ $profile == release ]]; then args+=(--release); fi
cargo build --locked --target aarch64-linux-android --manifest-path "$manifest" --lib --features production ${args[@]+"${args[@]}"}
native="${CARGO_TARGET_DIR:-crates/slint-app/target}/aarch64-linux-android/$profile/libbododownload_slint.so"
app=src-tauri/gen/android
out="$app/app/build/slint/jniLibs/arm64-v8a"
mkdir -p "$out"
cp "$native" "$out/libbododownload_lib.so"
"$app/gradlew" --project-dir "$app" "${tasks[@]}"
