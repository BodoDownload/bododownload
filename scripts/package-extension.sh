#!/usr/bin/env bash
# Zips the browser extension for Chrome, Edge, Brave, Opera and Vivaldi.
#   scripts/package-extension.sh <version> <output.zip> [--web-store]
# The bundled extension keeps its own ID. Google supplies the Store item's key.
set -euo pipefail
version="$1" out="$2" mode="${3:-}"
if [[ $# -gt 3 || ( -n "$mode" && "$mode" != --web-store ) ]]; then
  echo "Expected <version> <output.zip> [--web-store]" >&2
  exit 1
fi
root="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cp -R "$root/browser/chrome" "$work/extension"
rm -rf "$work/extension/test"
node -e '
  const fs = require("fs"); const path = process.argv[1];
  const manifest = JSON.parse(fs.readFileSync(path, "utf8"));
  if (!manifest.key) throw new Error("Missing bundled extension key");
  if (process.argv[3] === "--web-store") delete manifest.key;
  manifest.version = process.argv[2];
  fs.writeFileSync(path, JSON.stringify(manifest, null, 2) + "\n");
' "$work/extension/manifest.json" "$version" "$mode"
mkdir -p "$(dirname "$out")"
out="$(cd "$(dirname "$out")" && pwd)/$(basename "$out")"
rm -f "$out"
python3 - "$work/extension" "$out" <<'PY'
import os, sys, zipfile
source, out = sys.argv[1:]
with zipfile.ZipFile(out, 'w', zipfile.ZIP_DEFLATED) as archive:
    for folder, _, names in sorted(os.walk(source)):
        for name in sorted(names):
            path = os.path.join(folder, name)
            archive.write(path, os.path.relpath(path, source))
    for entry in archive.infolist():
        print(f"{entry.file_size:>8}  {entry.filename}")
PY
