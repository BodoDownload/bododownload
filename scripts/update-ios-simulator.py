#!/usr/bin/env python3
"""Update existing BodoDownload Dev installs on booted iOS simulators only."""

import argparse
import base64
import fcntl
import hashlib
import io
import json
import plistlib
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import time
import urllib.request
import zipfile
from http.client import HTTPException
from pathlib import Path
from urllib.parse import urlsplit
from uuid import UUID

BUNDLE = "com.bododownload.client.dev"
REPO = "BodoDownload/bododownload"
REPO_ID = 1494130157
API = f"https://api.github.com/repos/{REPO}/actions"
RUNS = f"{API}/workflows/package.yml/runs?branch=development&event=push&status=success&per_page=5"
ARTIFACT = "bododownload-ios-simulator-arm64"
PACKAGE = "BodoDownload-Dev-Simulator.zip"
APP = "BodoDownload.app"
MAX_ZIP = 128 * 1024 * 1024
MANIFEST = "bododownload-dev-manifest"
MANIFEST_LIMIT = 32 * 1024
PIN = Path(__file__).resolve().parents[1] / "crates/slint-app/src/updates/dev-public.der"


def require(condition, message):
    if not condition:
        raise ValueError(message)


class PublicRedirect(urllib.request.HTTPRedirectHandler):
    """Do not follow redirects from the API or leave the public artifact hosts."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        url = urlsplit(newurl)
        require(
            req.host != "api.github.com"
            and url.scheme == "https"
            and (url.netloc in ("nightly.link", "release-assets.githubusercontent.com")
                 or re.fullmatch(r"productionresults[a-z0-9]+\.blob\.core\.windows\.net", url.netloc)),
            "Unexpected update redirect",
        )
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def fetch(url, limit):
    with urllib.request.build_opener(PublicRedirect()).open(url, timeout=30) as response:
        require(response.status == 200, "Incomplete HTTP response")
        body = response.read(limit + 1)
        require(len(body) <= limit, "Oversized download")
        return body


def metadata(url):
    return json.loads(fetch(url, 2 * 1024 * 1024))


def positive(value):
    return type(value) is int and value > 0


def latest_run():
    eligible = [
        run for run in metadata(RUNS)["workflow_runs"]
        if run["path"] == ".github/workflows/package.yml"
        and run["event"] == "push" and run["head_branch"] == "development"
        and run["status"] == "completed" and run["conclusion"] == "success"
        and run["repository"]["id"] == REPO_ID and run["head_repository"]["id"] == REPO_ID
        and positive(run["id"]) and positive(run["run_number"])
        and re.fullmatch("[a-f0-9]{40}", run["head_sha"])
    ]
    require(eligible, "No successful development package run")
    return max(eligible, key=lambda item: item["run_number"])


def select(run, listing, name, limit):
    items = [item for item in listing["artifacts"] if item["name"] == name]
    require(len(items) == 1, f"Missing or ambiguous {name} artifact")
    item = items[0]
    source = item["workflow_run"]
    require(
        source["id"] == run["id"] and source["head_sha"] == run["head_sha"]
        and source["repository_id"] == source["head_repository_id"] == REPO_ID
        and source["head_branch"] == "development" and item["expired"] is False
        and positive(item["id"]) and positive(item["size_in_bytes"])
        and item["size_in_bytes"] <= limit
        and re.fullmatch(r"sha256:[a-f0-9]{64}", item["digest"] or ""),
        f"Invalid or expired {name} artifact",
    )
    return item


def verified_zip(item):
    # The mirror is untrusted. Check the exact outer bytes before parsing
    # either ZIP. GitHub's digest covers the outer Actions artifact.
    url = f"https://nightly.link/{REPO}/actions/artifacts/{item['id']}.zip"
    data = fetch(url, item["size_in_bytes"])
    require(len(data) == item["size_in_bytes"]
            and "sha256:" + hashlib.sha256(data).hexdigest() == item["digest"],
            "Artifact failed size or SHA-256 verification")
    return data


def download(item, path):
    path.write_bytes(verified_zip(item))


def verify_signature(message, signature):
    pin = PIN.read_bytes()
    # SubjectPublicKeyInfo with the Ed25519 OID and a 32-byte public key.
    require(len(pin) == 44 and pin.startswith(bytes.fromhex("302a300506032b6570032100")),
            "Invalid Dev public key")
    require(len(signature) == 64 and message, "Invalid Dev manifest signature")
    with tempfile.TemporaryDirectory(prefix="bododownload-verify-") as temp:
        root = Path(temp)
        key, data, sig = root / "key.der", root / "message", root / "signature"
        key.write_bytes(pin)
        data.write_bytes(message)
        sig.write_bytes(signature)
        try:
            if sys.platform == "darwin":
                # Xcode includes CryptoKit even when /usr/bin/openssl is LibreSSL.
                verifier = root / "verify.swift"
                verifier.write_text("""
import Foundation
import CryptoKit
let dir = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
func read(_ name: String) throws -> Data { try Data(contentsOf: dir.appendingPathComponent(name)) }
let key = try Curve25519.Signing.PublicKey(rawRepresentation: read("key.der").suffix(32))
if try !key.isValidSignature(read("signature"), for: read("message")) { exit(1) }
""", encoding="utf-8")
                command("/usr/bin/xcrun", "swift", "-module-cache-path", root / "modules", verifier)
            else:
                # The same offline fixtures run on Ubuntu in Package CI.
                command("/usr/bin/openssl", "pkeyutl", "-verify", "-rawin", "-pubin",
                        "-keyform", "DER", "-inkey", key, "-in", data, "-sigfile", sig)
        except subprocess.CalledProcessError as error:
            raise ValueError("Could not verify Dev manifest signature") from error


def unique_fields(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), "Duplicate Dev manifest field")
    return obj


def verify_manifest(blob, run, item):
    with zipfile.ZipFile(io.BytesIO(blob)) as archive:
        entries = archive.infolist()
        require(len(entries) == 1, "Unexpected Dev manifest archive")
        entry = entries[0]
        require(entry.orig_filename == entry.filename == "dev-update.json"
                and stat.S_IFMT(entry.external_attr >> 16) in (0, stat.S_IFREG)
                and not entry.flag_bits & 1 and entry.file_size <= MANIFEST_LIMIT
                and entry.compress_type in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED),
                "Unexpected Dev manifest entry")
        envelope = json.loads(archive.read(entry), object_pairs_hook=unique_fields)

    message = base64.b64decode(envelope["manifest"], validate=True)
    signature = base64.b64decode(envelope["signature"], validate=True)
    verify_signature(message, signature)
    signed = json.loads(message, object_pairs_hook=unique_fields)
    files = [file for file in signed["artifacts"] if file["name"] == ARTIFACT]
    require(
        signed["repository"] == REPO and signed["branch"] == run["head_branch"] == "development"
        and positive(signed["build"]) and signed["build"] == run["run_number"]
        and positive(signed["run"]) and signed["run"] == run["id"]
        and signed["commit"] == run["head_sha"] and len(files) == 1
        and positive(files[0]["id"]) and files[0]["id"] == item["id"]
        and positive(files[0]["size"]) and files[0]["size"] == item["size_in_bytes"]
        and "sha256:" + files[0]["sha256"] == item["digest"],
        "Dev manifest does not match this simulator build",
    )


def artifact(run):
    listing = metadata(f"{API}/runs/{run['id']}/artifacts")
    require(len(listing["artifacts"]) == listing["total_count"], "Incomplete artifact listing")
    item = select(run, listing, ARTIFACT, MAX_ZIP)
    manifest = select(run, listing, MANIFEST, MANIFEST_LIMIT)
    require(item["id"] != manifest["id"], "Duplicate artifact identifier")
    verify_manifest(verified_zip(manifest), run, item)
    return item


def unpack(archive):
    root = archive.parent
    inner = root / PACKAGE
    with zipfile.ZipFile(archive) as outer:
        require(outer.namelist() == [PACKAGE] and outer.getinfo(PACKAGE).file_size <= MAX_ZIP,
                "Unexpected Actions archive")
        with outer.open(PACKAGE) as src, inner.open("xb") as dst:
            shutil.copyfileobj(src, dst)
    with zipfile.ZipFile(inner) as bundle:
        entries = bundle.infolist()
        require(len(entries) <= 4096 and sum(f.file_size for f in entries) <= 512 * 1024 * 1024,
                "Oversized app bundle")
        for info in entries:
            parts = info.filename.rstrip("/").split("/")
            mode = info.external_attr >> 16
            require(
                info.filename == info.orig_filename and parts[0] == APP and all(part not in ("", ".", "..") for part in parts)
                and "\\" not in info.filename and ":" not in info.filename
                and stat.S_IFMT(mode) in (0, stat.S_IFDIR if info.is_dir() else stat.S_IFREG),
                "Unsafe app archive entry",
            )
            if not info.is_dir():
                target = root.joinpath(*parts)
                target.parent.mkdir(parents=True, exist_ok=True)
                with bundle.open(info) as src, target.open("xb") as dst:
                    shutil.copyfileobj(src, dst)
                if mode & 0o111:
                    target.chmod(0o755)
            else:
                root.joinpath(*parts).mkdir(parents=True, exist_ok=True)
    return root / APP


def command(*args):
    return subprocess.run(args, check=True, text=True, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, timeout=60).stdout.strip()


def private_file(root, relative):
    # Resolve intermediate directories as well as the leaf. A file supplied
    # by a simulator app must never redirect this helper outside its container.
    path = root / relative
    require(root.is_absolute() and not root.is_symlink()
            and path.resolve() == root.resolve() / relative,
            "Unexpected path in simulator container")
    return path


def revision(bundle):
    with private_file(bundle, "Info.plist").open("rb") as file:
        info = plistlib.load(file)
    require(info["CFBundleIdentifier"] == BUNDLE and info["CFBundleExecutable"] == "BodoDownload"
            and info["DTPlatformName"] == "iphonesimulator"
            and re.fullmatch(r"[1-9][0-9]*", info["CFBundleVersion"]),
            "Expected a numbered BodoDownload Dev simulator app")
    return int(info["CFBundleVersion"])


def verified_revision(bundle):
    require(bundle.name == APP, "Unexpected simulator app path")
    number = revision(bundle)
    command("/usr/bin/codesign", "--verify", "--strict", f'-R=identifier "{BUNDLE}"', bundle)
    return number


def verified_app(root, run):
    archive = root / "artifact.zip"
    download(artifact(run), archive)
    app = unpack(archive)
    require(verified_revision(app) == run["run_number"], "Unexpected app build number")
    build = command("/usr/bin/xcrun", "vtool", "-arch", "arm64", "-show-build", app / "BodoDownload")
    require(re.search(r"^\s*platform\s+IOSSIMULATOR\s*$", build, re.MULTILINE),
            "Expected an arm64 iOS simulator binary")
    return app


def simctl(*args):
    return command("/usr/bin/xcrun", "simctl", *args)


def booted(target):
    devices = json.loads(simctl("list", "devices", "booted", "-j"))["devices"]
    return [
        device["udid"] for runtime, entries in devices.items()
        if runtime.startswith("com.apple.CoreSimulator.SimRuntime.iOS-")
        for device in entries
        if device["state"] == "Booted" and device["isAvailable"]
        and str(UUID(device["udid"])).upper() == device["udid"].upper()
        and (target is None or target == UUID(device["udid"]))
    ]


def installed(udid):
    try:
        app = simctl("get_app_container", udid, BUNDLE, "app")
    except subprocess.CalledProcessError as error:
        if error.returncode == 2:  # No such app in this simulator.
            return None
        raise
    return verified_revision(Path(app))


def active(udid):
    # A suspended app still owns the session. Never terminate or relaunch it.
    jobs = simctl("spawn", udid, "launchctl", "list").splitlines()
    require(jobs and jobs[0].split() == ["PID", "Status", "Label"], "Cannot check app activity")
    if any(BUNDLE in job and job.split()[0] != "-" for job in jobs[1:]):
        return True
    # A background URLSession may continue even after iOS evicts the app.
    # Do not interfere with restoration until the app itself has reconciled it.
    data = Path(simctl("get_app_container", udid, BUNDLE, "data"))
    queue = private_file(data, Path("Library/Application Support") / BUNDLE / "queue.json")
    try:
        with queue.open("rb") as file:
            records = json.load(file)["downloads"]
    except FileNotFoundError:
        return False
    require(isinstance(records, list) and all(isinstance(row, dict) for row in records),
            "Unexpected queue format")
    idle = {"queued", "paused", "completed", "failed", "canceled"}
    return any(row.get("resume_on_open") or row["download"]["state"] not in idle for row in records)


def update(target):
    idle = {}
    for udid in booted(target):
        current = installed(udid)
        if current is not None:
            if active(udid):
                print(f"{udid}: Skipped active app or background transfers.")
            else:
                idle[udid] = current
    if not idle:
        print("No idle Dev installations on booted iOS simulators.")
        return
    run = latest_run()
    number = run["run_number"]
    older = [udid for udid, current in idle.items() if current < number]
    if not older:
        print(f"Already running build {number} or later.")
        return
    with tempfile.TemporaryDirectory(prefix="bododownload-ios-") as temp:
        app = verified_app(Path(temp), run)
        for udid in older:
            # The simulator may have changed while the download was in flight.
            if udid not in booted(target) or installed(udid) != idle[udid] or active(udid):
                print(f"{udid}: app or simulator changed, skipping.")
                continue
            simctl("install", udid, app)
            require(installed(udid) == number, f"{udid}: unable to confirm installation")
            print(f"{udid}: updated BodoDownload Dev {idle[udid]} → {number}.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--udid", type=UUID, help="limit to this booted iOS simulator")
    parser.add_argument("--watch", action="store_true", help="check every 15 minutes until interrupted")
    args = parser.parse_args()
    try:
        with open(__file__, "rb") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            while True:
                update(args.udid)
                if not args.watch:
                    return
                time.sleep(900)
    except KeyboardInterrupt:
        return
    except (OSError, HTTPException, ValueError, KeyError, TypeError,
            zipfile.BadZipFile, subprocess.SubprocessError) as error:
        sys.exit(f"Simulator update stopped: {error}")


if __name__ == "__main__":
    main()
