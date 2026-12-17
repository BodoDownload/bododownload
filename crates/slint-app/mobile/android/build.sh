#!/usr/bin/env bash
# Build an isolated ARM64 development APK with the existing Android SDK and NDK.
set -euo pipefail
cd "$(dirname "$0")/../.."
: "${ANDROID_HOME:?Set ANDROID_HOME to the SDK directory}"
: "${ANDROID_NDK_HOME:?Set ANDROID_NDK_HOME to an NDK r30 or newer installation}"
: "${JAVA_HOME:?Set JAVA_HOME to your JDK}"
export ANDROID_PLATFORM=android-36
tools="$ANDROID_HOME/build-tools/${BUILD_TOOLS_VERSION:-36.0.0}"
jar="$ANDROID_HOME/platforms/$ANDROID_PLATFORM/android.jar"
case "$(uname -s)" in
    Darwin) host=darwin-x86_64 ;;
    Linux) host=linux-x86_64 ;;
    *) echo "Use macOS or Linux to build the development APK." >&2; exit 1 ;;
esac
bin="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/$host/bin"
export CC_aarch64_linux_android="$bin/aarch64-linux-android26-clang"
export AR_aarch64_linux_android="$bin/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-Clink-arg=-Wl,-z,max-page-size=16384 -Clink-arg=-Wl,--no-undefined -Clink-arg=-lc++_static -Clink-arg=-lc++abi"
cargo build --locked --lib --target aarch64-linux-android
target="${CARGO_TARGET_DIR:-target}/aarch64-linux-android/debug"
out=$(mktemp -d "$target/package.XXXXXX")
trap 'rm -rf "$out"' EXIT
mkdir -p "$out"/{res,classes,lib/arm64-v8a}
cp "$target/libbododownload_slint.so" "$out/lib/arm64-v8a/"
for source in ../../src-tauri/gen/android/app/src/main/res/mipmap-*/ic_launcher.png; do
    bucket=$(basename "$(dirname "$source")")
    mkdir -p "$out/res/$bucket"
    cp "$source" "$out/res/$bucket/"
done
"$tools/aapt2" compile --dir "$out/res" -o "$out/icons.zip"
"$tools/aapt2" link -I "$jar" --manifest mobile/android/AndroidManifest.xml -o "$out/app.apk" "$out/icons.zip"
"$JAVA_HOME/bin/javac" --release 8 -classpath "$jar" -d "$out/classes" mobile/android/*.java
"$tools/d8" --lib "$jar" --min-api 26 --output "$out" "$out"/classes/com/bododownload/client/slint/*.class
(cd "$out" && zip -q -0 app.apk classes.dex lib/arm64-v8a/libbododownload_slint.so)
"$tools/zipalign" -P 16 -f 4 "$out/app.apk" "$out/aligned.apk"
# Use a disposable local key. Never use production credentials for this build.
"$JAVA_HOME/bin/keytool" -genkeypair -keyalg RSA -keystore "$out/debug.p12" -storepass android \
    -alias development -dname "CN=BodoDownload Development" -validity 30 >/dev/null
apk="$target/BodoDownload.apk"
"$tools/apksigner" sign --ks "$out/debug.p12" --ks-pass pass:android --out "$apk" "$out/aligned.apk"
"$tools/apksigner" verify "$apk"
echo "$apk"
