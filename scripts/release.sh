#!/usr/bin/env bash
# Dispatch one reviewed production operation. No branch or tag writes here.
set -euo pipefail
usage() {
  echo "Usage: scripts/release.sh release vX.Y.Z [--force] | stores {all,apple,play,chrome,microsoft} [--force]" >&2
  exit 2
}
[[ $# == 2 || ( $# == 3 && $3 == --force ) ]] || usage
force=false
if [[ $# == 3 ]]; then force=true; fi
case $1 in
  release)
    [[ $2 =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || usage
    args=(-f "tag=$2" -f dry_run=false -f platforms=all)
    ;;
  stores)
    [[ $2 =~ ^(all|apple|play|chrome|microsoft)$ ]] || usage
    args=(-f "only=$2")
    ;;
  *) usage ;;
esac
gh workflow run "$1.yml" --repo BodoDownload/bododownload --ref main "${args[@]}" -f "force=$force"
# Only a push starts the store work by itself.
if [[ $1 == release ]]; then
  echo "Once $2 is published, send it to the stores with: scripts/release.sh stores all"
fi
