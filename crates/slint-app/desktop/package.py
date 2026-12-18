"""Build a local Slint desktop client without changing the production installer."""
import argparse
import json
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT.parents[1] / "src-tauri" / "icons"
IDENTIFIER = "com.bododownload.client.slint"


def build(target, release):
    args = ["cargo", "build", "--locked", "--bin", "bododownload-slint",
            "--message-format=json-render-diagnostics"]
    if target:
        args.extend(["--target", target])
    if release:
        args.append("--release")
    output = subprocess.check_output(args, cwd=ROOT, text=True)
    for event in map(json.loads, output.splitlines()):
        if event.get("executable") and event["target"]["name"] == "bododownload-slint":
            return Path(event["executable"])
    raise RuntimeError("No desktop executable in Cargo output")


def macos(binary, version):
    bundle = binary.parent / "BodoDownload.app"
    contents = bundle / "Contents"
    resources = contents / "Resources"
    resources.mkdir(parents=True, exist_ok=True)
    (contents / "MacOS").mkdir(exist_ok=True)
    shutil.copy2(binary, contents / "MacOS" / "BodoDownload")
    shutil.copy2(ASSETS / "icon.icns", resources)
    info = {"CFBundleName": "BodoDownload", "CFBundleExecutable": "BodoDownload",
            "CFBundleIdentifier": IDENTIFIER, "CFBundleIconFile": "icon.icns",
            "CFBundlePackageType": "APPL", "CFBundleVersion": version,
            "CFBundleShortVersionString": version, "NSHighResolutionCapable": True,
            "NSLocalNetworkUsageDescription": "Pair with devices and send downloads on your local network."}
    (contents / "Info.plist").write_bytes(plistlib.dumps(info))
    subprocess.run(["codesign", "--force", "--sign", "-", bundle], check=True)
    subprocess.run(["codesign", "--verify", bundle], check=True)
    return bundle


def linux(binary, version, arch):
    architecture = {"aarch64": "arm64", "x86_64": "amd64"}[arch]
    output = binary.parent / f"bododownload-slint_{version}_{architecture}.deb"
    with tempfile.TemporaryDirectory(dir=binary.parent) as directory:
        root = Path(directory)
        programs = root / "usr/bin"
        launchers = root / "usr/share/applications"
        icons = root / "usr/share/icons/hicolor/512x512/apps"
        control = root / "DEBIAN"
        for path in [programs, launchers, icons, control]:
            path.mkdir(parents=True)
        root.chmod(0o755)
        shutil.copy2(binary, programs)
        shutil.copy2(ASSETS / "icon.png", icons / f"{IDENTIFIER}.png")
        (launchers / f"{IDENTIFIER}.desktop").write_text(
            "[Desktop Entry]\nType=Application\nName=BodoDownload\n"
            f"Exec=bododownload-slint\nIcon={IDENTIFIER}\nTerminal=false\nCategories=Network;FileTransfer;\n")
        (control / "control").write_text(
            f"Package: bododownload-slint\nVersion: {version}\nArchitecture: {architecture}\n"
            "Maintainer: BodoDownload\nDescription: BodoDownload Slint development client\n"
            "Depends: libc6, libfontconfig1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libx11-6, "
            "libxcb1, libegl1, libgl1, libglib2.0-0, libgdk-pixbuf-2.0-0, xdg-utils\nRecommends: xdg-desktop-portal\n")
        subprocess.run(["dpkg-deb", "--build", "--root-owner-group", root, output], check=True)
    return output


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", help="Rust target triple, defaults to the host")
    parser.add_argument("--release", action="store_true")
    args = parser.parse_args()
    host = subprocess.check_output(["rustc", "-vV"], text=True).split("host: ")[1].splitlines()[0]
    triple = args.target or os.environ.get("CARGO_BUILD_TARGET", host)
    if not any(platform in triple for platform in ["windows", "linux-gnu", "apple-darwin"]):
        parser.error("Choose a desktop Rust target")
    metadata = subprocess.check_output(["cargo", "metadata", "--no-deps", "--locked", "--format-version=1"],
                                       cwd=ROOT, text=True)
    version = json.loads(metadata)["packages"][0]["version"]
    binary = build(args.target, args.release)
    if "apple-darwin" in triple:
        output = macos(binary, version)
    elif "windows" in triple:
        output = binary.with_name("BodoDownload.exe")
        shutil.copy2(binary, output)
    else:
        output = linux(binary, version, triple.split("-")[0])
    print(output)
