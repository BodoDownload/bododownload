#!/usr/bin/env bash
# Build the terminal program independently of the desktop installer and its updater.
set -euo pipefail
platform=${1:?expected platform}
out=${2:?expected output directory}
base=${3:?expected archive prefix}
target_dir=${CARGO_TARGET_DIR:-target}
if [[ "$platform" == windows-x64 ]]; then
  out=$(cygpath -u "$out")
  target_dir=$(cygpath -u "$target_dir")
fi
mkdir -p "$out"
out=$(cd "$out" && pwd)
stage=$(mktemp -d "$out/.cli.XXXXXXXX")
trap 'rm -r -- "$stage"' EXIT
program=bododownload-cli
build() {
  cargo build --locked --release -p bododownload-cli --target "$1"
}

case "$platform" in
  linux-arm64|linux-x64|windows-x64)
    case "$platform" in
      linux-arm64) target=aarch64-unknown-linux-gnu ;;
      linux-x64) target=x86_64-unknown-linux-gnu ;;
      windows-x64) target=x86_64-pc-windows-msvc; program+=.exe ;;
    esac
    build "$target"
    cp "$target_dir/$target/release/$program" "$stage/"
    if [[ "$platform" == windows-x64 && "${SIGNED:-}" == 1 ]]; then
      pwsh -NoProfile -File scripts/sign-windows.ps1 -Path "$(cygpath -w "$stage/$program")"
    fi
    ;;
  macos-universal)
    build aarch64-apple-darwin
    build x86_64-apple-darwin
    lipo -create "$target_dir/"{aarch64,x86_64}"-apple-darwin/release/$program" -output "$stage/$program"
    archs=$(lipo -archs "$stage/$program")
    [[ " $archs " == *" arm64 "* && " $archs " == *" x86_64 "* ]]
    if [[ "${SIGNED:-}" == 1 ]]; then
      codesign --force --timestamp --options runtime --sign "$APPLE_SIGNING_IDENTITY" \
        --keychain "$KEYCHAIN_PATH" "$stage/$program"
      ditto -c -k --keepParent "$stage/$program" "$stage/notary.zip"
      xcrun notarytool submit "$stage/notary.zip" --key "$APPLE_API_KEY_PATH" \
        --key-id "$APPLE_API_KEY" --issuer "$APPLE_API_ISSUER" --wait --timeout 20m \
        --output-format json > "$stage/notary.json"
      jq -e '.status == "Accepted"' "$stage/notary.json" || { cat "$stage/notary.json"; exit 1; }
    else
      codesign --force --sign - "$stage/$program"
    fi
    codesign --verify --strict --all-architectures "$stage/$program"
    ;;
  *) echo "Unsupported CLI platform $platform" >&2; exit 1 ;;
esac

# Smoke-test the executable that goes into the archive using a disposable queue.
version=$("$stage/$program" --version)
echo "$version"
[[ "$version" == "bododownload-cli $BODO_CLI_VERSION" ]]
[[ "$("$stage/$program" --state-dir "$stage/state" --json list)" == '[]' ]]
cp docs/cli.md "$stage/README.md"
cp LICENSE.md "$stage/"
archive="$out/$base-$platform"
if [[ "$platform" == windows-x64 ]]; then
  (cd "$stage" && python -m zipfile -c "$(cygpath -w "$archive.zip")" "$program" README.md LICENSE.md)
else
  COPYFILE_DISABLE=1 tar -czf "$archive.tar.gz" -C "$stage" "$program" README.md LICENSE.md
fi
