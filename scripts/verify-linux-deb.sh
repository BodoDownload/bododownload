#!/usr/bin/env bash
# Check both the advertised architecture and the executable before publishing the ZIP or DEB.
set -euo pipefail
package="${1:?Expected a .deb}"
case "${2:?Expected a Linux artifact architecture}" in
  arm64) arch=arm64; machine='AArch64' ;;
  x64)   arch=amd64; machine='Advanced Micro Devices X86-64' ;;
  *) echo "::error::Unknown Linux package architecture"; exit 1 ;;
esac
[[ "$(dpkg-deb -f "$package" Architecture)" == "$arch" ]] || {
  echo "::error::Expected package architecture $arch for the $2 artifact"
  exit 1
}
id=bodo-download
name=bododownload
config=./src-tauri/tauri.conf.json
if [[ -n "${BODO_DEV_BUILD:-}" ]]; then
  id=bodo-download-dev
  name=bododownload-dev
  config=./src-tauri/tauri.dev.conf.json
fi
[[ "$(dpkg-deb -f "$package" Package)" == "$id" ]] || {
  echo "::error::Expected package ID $id in $package"
  exit 1
}
installed="$(mktemp -d "$RUNNER_TEMP/installed.XXXXXX")"
trap 'rm -rf "$installed"' EXIT
dpkg-deb -x "$package" "$installed"
product="$(node -p 'require(process.argv[1]).productName' "$config")"
test -s "$installed/usr/lib/$product/BodoDownload Extension/manifest.json"
binary="$installed/usr/bin/$name"
test -x "$binary"
LC_ALL=C readelf -h "$binary" | grep -E "Machine: +$machine$" || {
  echo "::error::Expected executable architecture $arch in $package"
  exit 1
}
