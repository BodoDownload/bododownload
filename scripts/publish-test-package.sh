#!/usr/bin/env bash
# Publish a verified package to the shared R2 CI bucket for temporary tester access.
set +x
set -euo pipefail

fail() {
  printf '::error::%s\n' "$1" >&2
  exit 1
}

if [[ -z ${R2_CI_FILES_ACCESS_KEY_ID:-} || -z ${R2_CI_FILES_SECRET_ACCESS_KEY:-} ]]; then
  fail 'Package publishing needs the R2_CI_FILES_ACCESS_KEY_ID Actions variable and R2_CI_FILES_SECRET_ACCESS_KEY Actions secret.'
fi
: "${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is required}"
: "${GITHUB_RUN_ID:?GITHUB_RUN_ID is required}"
: "${GITHUB_RUN_ATTEMPT:?GITHUB_RUN_ATTEMPT is required}"
: "${GITHUB_STEP_SUMMARY:?GITHUB_STEP_SUMMARY is required}"

platform=${1:-}
case "$platform" in
  windows-x64) label='Windows x64 unsigned NSIS installer'; extension=exe ;;
  android-arm64) label='Android ARM64 debug APK'; extension=apk ;;
  *) fail 'Choose windows-x64 or android-arm64.' ;;
esac
shift
(( $# > 0 )) || fail "No verified $label was found."
for package in "$@"; do
  name=${package##*/}
  if [[ ! -f $package || ! -s $package || $name != *."$extension" || ! $name =~ ^[a-zA-Z0-9._-]+$ ]]; then
    fail "The verified $label is missing or has an unexpected name."
  fi
done

version=v1.75.2
exe=rclone
case "$(uname -s):$(uname -m)" in
  Linux:x86_64)
    os=linux
    rclone_sha256=349ac8fba6ff65d6247043f1750cdcb518ec5d500ef91463a10d37c0ccdf3702
    ;;
  MINGW*:x86_64 | MSYS*:x86_64)
    os=windows
    exe=rclone.exe
    rclone_sha256=8a9db2bad1dc79a65b3348fd857069598e2aab7cf4d118b77b1df23055aff818
    ;;
  *) fail 'Package publishing needs an x64 Linux or Windows runner.' ;;
esac

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
archive="$tmp/rclone.zip"
curl --fail --silent --show-error --location --retry 3 -o "$archive" \
  "https://github.com/rclone/rclone/releases/download/$version/rclone-$version-$os-amd64.zip"
printf '%s  %s\n' "$rclone_sha256" "$archive" | sha256sum --check --status ||
  fail 'The downloaded rclone archive does not match its pinned SHA-256.'
if command -v unzip >/dev/null; then
  unzip -qj "$archive" "*/$exe" -d "$tmp"
elif [[ $os == windows ]]; then
  "$SYSTEMROOT/System32/tar.exe" -xf "$archive" -C "$tmp" --strip-components=1
else
  fail 'Unzip is required to extract rclone.'
fi

bucket=bodovpn-ci-files
endpoint=https://f4f233278f801770abb08294ca9cbf1f.r2.cloudflarestorage.com
prefix=":s3:$bucket/$GITHUB_REPOSITORY/$GITHUB_RUN_ID/$GITHUB_RUN_ATTEMPT/$platform"

s3() {
  AWS_ACCESS_KEY_ID="$R2_CI_FILES_ACCESS_KEY_ID" AWS_SECRET_ACCESS_KEY="$R2_CI_FILES_SECRET_ACCESS_KEY" \
    MSYS_NO_PATHCONV=1 "$tmp/$exe" --s3-provider Cloudflare --s3-env-auth \
    --s3-endpoint "$endpoint" --s3-no-check-bucket --s3-upload-concurrency 16 "$@"
}

copy_to_r2() {
  local path="$1"
  if [[ $os == windows ]]; then
    path="$(cygpath -w "$path")"
  fi
  s3 copyto "$path" "$2" >/dev/null 2>&1 || fail "Could not upload the $label and checksum to R2."
}

sign_link() {
  local url
  url="$(s3 link --expire 12h "$1" 2>/dev/null)" || fail "Could not create a download link for the $label."
  [[ $url == https://* && ! $url =~ [[:space:]] ]] ||
    fail "R2 did not return a valid download link for the $label."
  printf '%s' "$url"
}

summary="$tmp/summary.md"
printf '\n### %s\n\nDownload links expire after 12 hours.\n\n' "$label" > "$summary"
for package in "$@"; do
  name=${package##*/}
  if [[ $platform == android-arm64 ]]; then
    name=BodoDownload-Android-ARM64-debug.apk
  fi
  checksum="$(sha256sum "$package")"
  checksum=${checksum%% *}
  printf '%s  %s\n' "$checksum" "$name" > "$tmp/package.sha256"
  object="$prefix/$name"
  copy_to_r2 "$package" "$object"
  copy_to_r2 "$tmp/package.sha256" "$object.sha256"
  package_link="$(sign_link "$object")"
  checksum_link="$(sign_link "$object.sha256")"
  printf -- '- [%s](<%s>) · [SHA-256](<%s>)\n' "$name" "$package_link" "$checksum_link" >> "$summary"
done
cat "$summary" >> "$GITHUB_STEP_SUMMARY"
