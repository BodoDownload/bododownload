#!/usr/bin/env python3
"""Build a sandboxed Mac App Store package locally. Never upload or submit."""
import argparse
import datetime
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
TEAM = "J4S8Q93R7C"
APP_ID = "com.bododownload.client"
TARGET = "aarch64-apple-darwin"
CONFIG = "src-tauri/tauri.macos-store.conf.json"
KEYCHAIN = os.environ.get("KEYCHAIN_PATH")


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def capture(*command):
    return subprocess.check_output(command, cwd=ROOT)


def identity(pattern, certificates=None):
    identities = capture("security", "find-identity", "-v", *([KEYCHAIN] if KEYCHAIN else []))
    matches = re.findall(r'([A-F0-9]{40}) "([^"]+)"', identities.decode())
    for digest, name in matches:
        if name.startswith(pattern) and name.endswith(f"({TEAM})") and (certificates is None or digest in certificates):
            print(f"Found {name}", flush=True)
            return digest
    raise SystemExit(f"Missing usable {pattern} identity for team {TEAM}")


def signing(profile):
    require(profile and Path(profile).is_file(), "Set MAC_APP_STORE_PROFILE to the Mac App Store Connect .provisionprofile")
    profile = Path(profile).resolve()
    data = plistlib.loads(capture("security", "cms", "-D", "-i", profile))
    entitlements = data["Entitlements"]
    require("OSX" in data["Platform"] and TEAM in data["TeamIdentifier"], "Wrong platform or team")
    require(entitlements.get("com.apple.application-identifier") == f"{TEAM}.{APP_ID}", "Wrong App ID")
    require(not data.get("ProvisionedDevices") and not data.get("ProvisionsAllDevices")
            and not entitlements.get("com.apple.security.get-task-allow"), "Use a Mac App Store distribution profile")
    require(data["ExpirationDate"].replace(tzinfo=datetime.timezone.utc) > datetime.datetime.now(datetime.timezone.utc),
            "Provisioning profile expired")
    fingerprints = {hashlib.sha1(cert).hexdigest().upper() for cert in data["DeveloperCertificates"]}
    signer = identity("Apple Distribution:", fingerprints)
    installer = identity(("3rd Party Mac Developer Installer:", "Mac Installer Distribution:"))
    return profile, signer, installer


def build(args):
    require(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", args.version), "Use a numeric X.Y.Z version")
    require(re.fullmatch(r"[1-9][0-9]{0,3}(?:\.[0-9]{1,2}){0,2}", args.build), "Use a valid CFBundleVersion")
    output = Path(args.output).resolve()
    suffix = ".app" if args.sandbox_test else ".pkg"
    require(output.suffix == suffix and not output.exists(), f"Choose an unused {suffix} output path")
    env = dict(os.environ)
    env["MACOSX_DEPLOYMENT_TARGET"] = "12.0"
    keychain = ["--keychain", KEYCHAIN] if KEYCHAIN and not args.sandbox_test else []
    identifier = APP_ID + ".sandboxtest" if args.sandbox_test else APP_ID
    entitlements = plistlib.loads((ROOT / "src-tauri/MacAppStore.entitlements").read_bytes())
    if args.sandbox_test:
        signer = "-"
    else:
        profile, signer, installer = signing(env.get("MAC_APP_STORE_PROFILE"))
        require(re.fullmatch(r"[1-9][0-9]*", env.get("MAC_APP_STORE_ID", "")), "Set the numeric MAC_APP_STORE_ID")
        require(env.get("TAURI_UPDATER_PUBLIC_KEY"), "Set TAURI_UPDATER_PUBLIC_KEY for signed minimum versions")
        entitlements["com.apple.application-identifier"] = f"{TEAM}.{APP_ID}"
        entitlements["com.apple.developer.team-identifier"] = TEAM

    # Keep the store channel independent of any credentials for direct releases.
    for name in list(env):
        if name.startswith(("APPLE_", "TAURI_SIGNING_")) or name in {"TAURI_CONFIG", "BODODOWNLOAD_STORE_URL"}:
            del env[name]
    features = ["--no-default-features", "--features", "mac-app-store"]
    dependencies = capture("cargo", "tree", "-p", "bododownload", "--target", TARGET,
                           "--locked", "--edges", "normal", "--prefix", "none", *features)
    require(not any(line.startswith((b"tauri v", b"tauri-plugin-updater v")) for line in dependencies.splitlines()),
            "Store build includes the desktop installer runtime")
    config = json.dumps({"identifier": identifier, "version": args.version,
                         "bundle": {"macOS": {"bundleVersion": args.build}}})
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="bododownload-store-") as temporary:
        work = Path(temporary)
        env.setdefault("CARGO_TARGET_DIR", str(work / "target"))
        base = Path(env["CARGO_TARGET_DIR"]).resolve()
        env["CARGO_TARGET_DIR"] = str(base)
        # The Tauri build command enables its webview protocol. The store app
        # only needs Slint, so compile it directly and use Tauri for bundling.
        compile_app = ["cargo", "build", "-p", "bododownload", "--locked", "--target", TARGET, *features]
        bundle = ["pnpm", "exec", "tauri", "bundle", "--ci", "--no-sign", "--no-binary-patching",
                  "--target", TARGET, "--bundles", "app", "--config", CONFIG, "--config", config,
                  "--features", "mac-app-store"]
        if args.sandbox_test:
            bundle.append("--debug")
        else:
            compile_app.append("--release")
        subprocess.run(compile_app, cwd=ROOT, env={**env, "TAURI_CONFIG": config}, check=True)
        subprocess.run(bundle, cwd=ROOT, env=env, check=True)
        variant = "debug" if args.sandbox_test else "release"
        app = base / TARGET / variant / "bundle/macos/BodoDownload.app"
        info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
        require(info["CFBundleIdentifier"] == identifier and info["CFBundleVersion"] == args.build
                and info["CFBundleShortVersionString"] == args.version
                and info.get("LSMinimumSystemVersion") == "12.0"
                and info.get("NSLocalNetworkUsageDescription"), "Unexpected bundled app metadata")
        # App Review rejects a binary that so much as names a private window server call.
        executable = app / "Contents/MacOS" / info["CFBundleExecutable"]
        subprocess.run(["xcrun", "strip", executable], check=True)
        private = re.findall(rb"\b_?(?:CGS|SLS)[A-Z]\w+|MainConnectionID|WindowBackgroundBlurRadius",
                             executable.read_bytes())
        require(not private, f"Private API in the store build: {sorted(set(private))}")
        if not args.sandbox_test:
            shutil.copyfile(profile, app / "Contents/embedded.provisionprofile")
        rights = work / "sign.entitlements"
        rights.write_bytes(plistlib.dumps(entitlements))
        subprocess.run(["codesign", "--force", "--options", "runtime", "--sign", signer, *keychain,
                        "--entitlements", rights, app], check=True, timeout=60)
        subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
        actual = plistlib.loads(capture("codesign", "-d", "--entitlements", "-", "--xml", app))
        require(actual == entitlements, "Unexpected signed entitlements")
        if args.sandbox_test:
            shutil.copytree(app, output, symlinks=True)
        else:
            package = work / "BodoDownload.pkg"
            subprocess.run(["xcrun", "productbuild", "--component", app, "/Applications", *keychain, "--sign",
                            installer, package], check=True, timeout=120)
            subprocess.run(["pkgutil", "--check-signature", package], check=True)
            shutil.copyfile(package, output)
    print(f"Verified {output}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True)
    parser.add_argument("--build", required=True)
    parser.add_argument("--output", required=True)
    parser.add_argument("--sandbox-test", action="store_true",
                        help="Local ad hoc test app with a separate identifier, unsuitable for upload")
    build(parser.parse_args())
