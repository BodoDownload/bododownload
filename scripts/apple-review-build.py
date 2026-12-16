"""Produce one signed Apple store package in the release job's temporary directory."""
import base64
from datetime import datetime, timezone
import hashlib
from importlib import import_module
import json
import os
from pathlib import Path
import plistlib
import secrets
import shutil
import subprocess
import sys


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def security(action, *args):
    # A CalledProcessError would put password arguments in the job log.
    result = subprocess.run(["security", action, *args], stdout=subprocess.DEVNULL)
    require(result.returncode == 0, f"security {action} failed")


def install_identities(work, keychain, credentials):
    password = secrets.token_hex(24)
    security("create-keychain", "-p", password, keychain)
    security("set-keychain-settings", "-lut", "5400", keychain)
    security("unlock-keychain", "-p", password, keychain)
    cert = work / "AppleWWDRCAG3.cer"
    subprocess.run(["curl", "-fsSL", "--retry", "3", "-o", cert,
                    "https://www.apple.com/certificateauthority/AppleWWDRCAG3.cer"], check=True)
    require(hashlib.sha256(cert.read_bytes()).hexdigest() ==
            "dcf21878c77f4198e4b4614f03d696d89c66c66008d4244e1b99161aac91601f",
            "Unexpected Apple WWDR G3 certificate")
    security("import", cert, "-k", keychain)
    for encoded, passphrase in credentials:
        file = work / "signing.p12"
        try:
            file.write_bytes(base64.b64decode(encoded))
            security("import", file, "-k", keychain, "-P", passphrase,
                     "-T", "/usr/bin/codesign", "-T", "/usr/bin/productbuild")
        finally:
            file.unlink(missing_ok=True)
    security("set-key-partition-list", "-S", "apple-tool:,apple:", "-s", "-k", password, keychain)
    # On GitHub's Macs codesign only finds identities in keychains on the search list. Each
    # hosted job has the machine to itself; montana's runners share one list, so leave it alone.
    if os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted":
        listed = subprocess.run(["security", "list-keychains", "-d", "user"],
                                capture_output=True, text=True, check=True).stdout.split()
        security("list-keychains", "-d", "user", "-s", keychain, *(item.strip('"') for item in listed))


def ios_identity(store, profile):
    data = plistlib.loads(store.capture("security", "cms", "-D", "-i", profile))
    rights = data["Entitlements"]
    require("iOS" in data["Platform"] and store.TEAM in data["TeamIdentifier"]
            and rights["application-identifier"] == f"{store.TEAM}.{store.APP_ID}"
            and rights["com.apple.developer.team-identifier"] == store.TEAM,
            "Unexpected iOS team, platform or bundle ID")
    require(not data.get("ProvisionedDevices") and not data.get("ProvisionsAllDevices")
            and not rights.get("get-task-allow") and rights.get("beta-reports-active"),
            "Use an iOS App Store distribution profile")
    require(data["ExpirationDate"].replace(tzinfo=timezone.utc) > datetime.now(timezone.utc), "Expired iOS profile")
    certificates = {hashlib.sha1(cert).hexdigest().upper() for cert in data["DeveloperCertificates"]}
    return store.identity("Apple Distribution:", certificates)


def ios_package(store, version, build, profile, output):
    project = store.ROOT / "src-tauri/gen/apple"
    for folder in ("assets", "Externals"):
        (project / folder).mkdir(exist_ok=True)
    signer = ios_identity(store, profile)
    # Tauri forwards PATH and CARGO_* into Xcode's Rust phase, but omits RUSTUP_*.
    # Resolve the job's pinned toolchain while rustup still knows where it lives.
    sysroot = Path(store.capture("rustc", "--print", "sysroot").decode().strip())
    tools = sysroot / "bin"
    require(sysroot.is_absolute() and all((tools / name).is_file() for name in ("cargo", "rustc"))
            and (sysroot / "lib/rustlib/aarch64-apple-ios/lib").is_dir(), "Missing iOS Rust toolchain")
    env = {**os.environ, "PATH": str(tools) + os.pathsep + os.environ["PATH"]}
    config = json.dumps({"version": version, "bundle": {"iOS": {"bundleVersion": build}}})
    subprocess.run(["pnpm", "exec", "tauri", "ios", "build", "--target", "aarch64", "--ci",
                    "--no-sign", "--archive-only", "--config", config, "--", "--locked"], env=env, check=True)

    # This app has a single target and no extensions. Keep the profile and
    # signing identity local to this job, outside the shared Xcode profile store.
    apps = list((project / "build").glob("**/*.xcarchive/Products/Applications/*.app"))
    require(len(apps) == 1, "Expected exactly one archived iOS app")
    payload = output.parent / "Payload"
    payload.mkdir()
    app = payload / apps[0].name
    shutil.move(apps[0], app)
    info = plistlib.loads((app / "Info.plist").read_bytes())
    require(info["CFBundleIdentifier"] == store.APP_ID and info["CFBundleVersion"] == build
            and info["CFBundleShortVersionString"] == version and set(info["UIDeviceFamily"]) == {1, 2}
            and info["CFBundleSupportedPlatforms"] == ["iPhoneOS"], "Unexpected iPhone/iPad app metadata")
    require(plistlib.loads((app / "PrivacyInfo.xcprivacy").read_bytes()), "Missing privacy manifest")
    rights = plistlib.loads((project / "bododownload_iOS/bododownload_iOS.entitlements").read_bytes())
    require(not rights and not (app / "PlugIns").exists(), "Review new iOS capabilities before signing")
    rights.update({"application-identifier": f"{store.TEAM}.{store.APP_ID}",
                   "com.apple.developer.team-identifier": store.TEAM,
                   "get-task-allow": False, "beta-reports-active": True})
    entitlements = output.parent / "ios.entitlements"
    entitlements.write_bytes(plistlib.dumps(rights))
    shutil.copyfile(profile, app / "embedded.mobileprovision")
    sign = ["codesign", "--force", "--sign", signer, "--keychain", store.KEYCHAIN]
    for item in (app / "Frameworks").glob("*"):
        require(item.suffix in {".framework", ".dylib"}, f"Unexpected framework {item.name}")
        subprocess.run([*sign, item], check=True, timeout=60)
    subprocess.run([*sign, "--entitlements", entitlements, app], check=True, timeout=60)
    subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
    actual = plistlib.loads(store.capture("codesign", "-d", "--entitlements", "-", "--xml", app))
    require(actual == rights, "Unexpected signed iOS entitlements")
    subprocess.run(["ditto", "-c", "-k", "--keepParent", payload, output], check=True)


def main(platform, version, build, filename):
    output = Path(filename).resolve()
    work = output.parent
    require(platform in ("ios", "macos") and work == Path(os.environ["RUNNER_TEMP"]).resolve() / "apple-review"
            and not output.exists(), "Expected an unused Apple release job output")
    require(os.environ.get("TAURI_UPDATER_PUBLIC_KEY"), "Set TAURI_UPDATER_PUBLIC_KEY")
    mask = os.umask(0o077)
    keychain = work / "signing.keychain-db"
    os.environ["KEYCHAIN_PATH"] = str(keychain)
    store = import_module("build-mac-app-store")
    profile = work / ("app.mobileprovision" if platform == "ios" else "app.provisionprofile")
    names = ["APPLE_DISTRIBUTION"] + (["MAC_INSTALLER"] if platform == "macos" else [])
    credentials = [(os.environ.pop(name + "_P12_BASE64", ""), os.environ.pop(name + "_P12_PASSWORD", "")) for name in names]
    encoded = os.environ.pop("APPLE_PROFILE_BASE64", "")
    require(encoded and all(key and password for key, password in credentials),
            "Missing store signing profile, certificate or password (docs/apple-review.md)")
    for name in list(os.environ):
        if name.startswith(("APPLE_", "IOS_", "MAC_INSTALLER_", "TAURI_SIGNING_")) or name == "TAURI_CONFIG":
            del os.environ[name]
    try:
        profile.write_bytes(base64.b64decode(encoded))
        install_identities(work, keychain, credentials)
        # Keep standard file modes for resources installed into /Applications.
        os.umask(mask)
        if platform == "ios":
            ios_package(store, version, build, profile, output)
        else:
            os.environ["MAC_APP_STORE_PROFILE"] = str(profile)
            subprocess.run([sys.executable, "scripts/build-mac-app-store.py", "--version", version,
                            "--build", build, "--output", output], check=True)
    finally:
        profile.unlink(missing_ok=True)
        if keychain.exists():
            security("delete-keychain", keychain)


if __name__ == "__main__":
    main(*sys.argv[1:])
