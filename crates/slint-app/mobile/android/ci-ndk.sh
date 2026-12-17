#!/usr/bin/env bash
# Android packaging runs on macOS. Use a runner-local SDK when available,
# otherwise unpack the pinned NDK into this job's disposable directory.
set -euo pipefail
ndk="$ANDROID_HOME/ndk/$ANDROID_NDK_VERSION"
if [[ ! -f "$ndk/source.properties" ]]; then
    work=$(mktemp -d "${RUNNER_TEMP:?}/slint-ndk.XXXXXX")
    archive=android-ndk-r30-darwin.zip
    url="https://dl.google.com/android/repository/$archive"
    if command -v aria2c >/dev/null; then
        aria2c -x16 -s16 -k4M --file-allocation=none -d "$work" -o "$archive" "$url" >&2
    else
        curl -fsSL --retry 3 "$url" -o "$work/$archive"
    fi
    echo "d125634de97b26deb1e1bb1a562f9d839aa5803d1784a1e414485f5ccbe6739f  $work/$archive" | shasum -a 256 -c - >&2
    unzip -q "$work/$archive" -d "$work"
    rm "$work/$archive"
    ndk="$work/android-ndk-r30"
fi
grep -Fqx "Pkg.Revision = $ANDROID_NDK_VERSION" "$ndk/source.properties"
echo "$ndk"
