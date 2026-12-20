"""Offline tests. No simulator, network or installation is used."""

import hashlib
import importlib
import io
import json
import plistlib
import stat
import subprocess
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import call, patch
from uuid import uuid4

dev = importlib.import_module("update-ios-simulator")
RUN = {
    "repository": {"id": dev.REPO_ID}, "head_repository": {"id": dev.REPO_ID},
    "id": 100, "run_number": 10, "event": "push", "head_branch": "development",
    "head_sha": "a" * 40, "status": "completed", "conclusion": "success",
    "path": ".github/workflows/package.yml",
}
ITEM = {
    "id": 101, "name": dev.ARTIFACT, "size_in_bytes": 3, "expired": False,
    "digest": "sha256:" + hashlib.sha256(b"abc").hexdigest(),
    "workflow_run": {
        "id": RUN["id"], "repository_id": dev.REPO_ID, "head_repository_id": dev.REPO_ID,
        "head_sha": RUN["head_sha"], "head_branch": RUN["head_branch"],
    },
}


class SimulatorUpdate(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def test_only_successful_development_pushes_from_this_repository(self):
        rejected = [
            {"event": "pull_request"}, {"path": ".github/workflows/stores.yml"},
            {"head_branch": "main"}, {"head_repository": {"id": 0}},
            {"status": "in_progress"}, {"conclusion": "cancelled"}, {"repository": {"id": 12}},
        ]
        runs = [dict(RUN, run_number=14, **change) for change in rejected]
        runs += [dict(RUN, run_number=2), RUN]
        with patch.object(dev, "metadata", return_value={"workflow_runs": runs}):
            self.assertEqual(dev.latest_run(), RUN)

    def test_artifact_must_match_exact_run_and_commit(self):
        wrong = dict(ITEM["workflow_run"], head_sha="b" * 40)
        for items in ([ITEM, ITEM], [dict(ITEM, expired=True)], [dict(ITEM, digest=None)],
                      [dict(ITEM, workflow_run=wrong)], [dict(ITEM, name="bododownload-macos-arm64")]):
            with patch.object(dev, "metadata", return_value={"artifacts": items, "total_count": len(items)}):
                with self.assertRaises(ValueError):
                    dev.artifact(RUN)

    def test_mirror_cannot_change_downloaded_bytes(self):
        for data in (b"ab", b"xyz", b"abcd"):
            with patch.object(dev, "fetch", return_value=data), self.assertRaises(ValueError):
                dev.download(ITEM, self.root / "artifact.zip")
            self.assertFalse((self.root / "artifact.zip").exists())

    def test_reject_links_and_path_escapes(self):
        symlink = zipfile.ZipInfo(dev.APP + "/link")
        symlink.external_attr = (stat.S_IFLNK | 0o777) << 16
        for name in (dev.APP + "/../escape", symlink):
            data = io.BytesIO()
            with zipfile.ZipFile(data, "w") as bundle:
                bundle.writestr(name, b"unexpected")
            with zipfile.ZipFile(self.root / "outer.zip", "w") as outer:
                outer.writestr(dev.PACKAGE, data.getvalue())
            with self.assertRaises(ValueError):
                dev.unpack(self.root / "outer.zip")
            (self.root / dev.PACKAGE).unlink()
            self.assertFalse((self.root / "escape").exists())

    def test_only_numbered_simulator_dev_apps(self):
        info = dict(CFBundleVersion="10", DTPlatformName="iphonesimulator",
                    CFBundleExecutable="BodoDownload", CFBundleIdentifier=dev.BUNDLE)
        for invalid in (dict(CFBundleIdentifier="com.bododownload.client"),
                        dict(DTPlatformName="iphoneos"), dict(CFBundleVersion="10.1")):
            (self.root / "Info.plist").write_bytes(plistlib.dumps({**info, **invalid}))
            with self.assertRaises(ValueError):
                dev.revision(self.root)

    def test_refuses_cross_origin_api_and_untrusted_mirror_redirects(self):
        redirect = dev.PublicRedirect()
        for origin, target in [
            (dev.RUNS, "https://nightly.link/redirected"),
            ("https://nightly.link/", "http://nightly.link/unsafe"),
            ("https://nightly.link/", "https://example.org/archive.zip"),
        ]:
            with self.assertRaises(ValueError):
                redirect.redirect_request(dev.urllib.request.Request(origin), None, 302, "", {}, target)

    def test_private_data_cannot_redirect_file_access(self):
        app = self.root / dev.APP
        app.mkdir()
        (app / "Info.plist").symlink_to(self.root / "outside")
        with self.assertRaises(ValueError):
            dev.revision(app)

    @patch.object(dev, "command")
    @patch.object(dev, "revision", return_value=10)
    @patch.object(dev, "unpack", return_value=Path(dev.APP))
    @patch.object(dev, "download")
    @patch.object(dev, "artifact", return_value=ITEM)
    def test_signature_platform_and_revision_must_match(self, artifact, download, unpack, revision, command):
        command.side_effect = subprocess.CalledProcessError(1, ["codesign"])
        with self.assertRaises(subprocess.CalledProcessError):
            dev.verified_app(self.root, RUN)
        command.side_effect = ["", "platform IOS"]
        with self.assertRaises(ValueError):
            dev.verified_app(self.root, RUN)
        command.side_effect = None
        revision.return_value = 11
        with self.assertRaises(ValueError):
            dev.verified_app(self.root, RUN)

    @patch.object(dev, "simctl")
    def test_targets_only_requested_booted_ios(self, simctl):
        target = uuid4()
        entry = {"udid": str(target), "isAvailable": True, "state": "Booted"}
        simctl.return_value = json.dumps({"devices": {
            "com.apple.CoreSimulator.SimRuntime.iOS-27": [
                entry, dict(entry, udid=str(uuid4())), dict(entry, state="Shutdown"),
            ],
            "com.apple.CoreSimulator.SimRuntime.tvOS-27": [entry],
        }})
        self.assertEqual(dev.booted(target), [str(target)])

    @patch.object(dev, "simctl")
    def test_suspended_and_os_owned_downloads_defer_update(self, simctl):
        jobs = "PID Status Label\n"
        simctl.return_value = jobs + f"123 0 UIKitApplication:{dev.BUNDLE}[test]"
        self.assertTrue(dev.active("A"))
        queue = self.root / "Library/Application Support" / dev.BUNDLE / "queue.json"
        queue.parent.mkdir(parents=True)
        for state, resume, expected in (("downloading", False, True), ("paused", True, True),
                                        ("queued", False, False), ("paused", False, False)):
            simctl.side_effect = [jobs, str(self.root)]
            record = {"download": {"state": state}, "resume_on_open": resume}
            queue.write_text(json.dumps({"downloads": [record]}))
            self.assertEqual(dev.active("A"), expected)

    @patch.object(dev.sys, "argv", ["update-ios-simulator.py", "--watch"])
    @patch.object(dev.time, "sleep", side_effect=KeyboardInterrupt)
    @patch.object(dev, "update")
    def test_watch_is_opt_in_and_stops_on_error(self, update, sleep):
        dev.main()
        update.assert_called_once_with(None)
        sleep.assert_called_once_with(900)
        update.side_effect = ValueError("invalid artifact")
        with self.assertRaisesRegex(SystemExit, "invalid artifact"):
            dev.main()
        sleep.assert_called_once()

    @patch.object(dev, "booted", return_value=["absent", "busy", "equal", "newer", "opened", "idle"])
    @patch.object(dev, "latest_run", return_value=RUN)
    @patch.object(dev, "verified_app", return_value="verified")
    @patch.object(dev, "installed", side_effect=[None, 9, 10, 11, 9, 9, 9, 9, 10])
    @patch.object(dev, "active", side_effect=[True, False, False, False, False, True, False])
    @patch.object(dev, "simctl")
    def test_rechecks_before_install_and_never_uninstalls(self, simctl, active, installed, app, run, devices):
        dev.update(None)
        app.assert_called_once()
        self.assertEqual(simctl.mock_calls, [call("install", "idle", "verified")])


if __name__ == "__main__":
    unittest.main()
