//! End-to-end CLI tests, including commands issued from another terminal.
mod support;

use std::{fs, path::Path};
use support::Fixture;

const ABC_SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

#[test]
fn quiet_shorthand_and_plain_list_leave_unrelated_queued_work_alone() {
    let f = Fixture::new();
    let rows = f.run(&["download", "--queue-only", &f.url("later.txt")]);
    let id = rows[0]["id"].as_str().unwrap();
    let out = f
        .start_plain(&["--quiet", &f.url("now.txt?token=private-query")])
        .finish();
    assert!(
        out.status.success() && out.stdout.is_empty() && out.stderr.is_empty(),
        "{out:?}"
    );
    assert_eq!(fs::read(f.root.path().join("now.txt")).unwrap(), b"abc");
    assert!(!f.root.path().join("later.txt").exists());
    assert_eq!(f.run(&["--quiet", "status", id])[0]["state"], "queued");
    let out = f.start_plain(&["list"]).finish();
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("now.txt") && text.contains("later.txt") && text.contains(&id[..8]),
        "{text}"
    );
    assert!(!f.root.path().join("unused state").exists());
}

#[test]
fn redirects_and_file_categories_preserve_existing_files_and_hide_signed_urls() {
    let f = Fixture::new();
    let directory = f.root.path().join("New files/Documents");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("redirect.pdf"), b"original").unwrap();
    let pdf = f.url("redirect.pdf?token=private-query");
    let zip = f.url("package.zip");
    let rows = f.run(&[
        "download",
        &pdf,
        &zip,
        "-d",
        "New files",
        "--organize",
        "--parallel",
        "2",
    ]);
    assert_eq!(rows.len(), 2);
    for row in &rows {
        assert_eq!(row["state"], "completed");
        assert_eq!(row["bytesWritten"], 3);
        assert_eq!(row["totalBytes"], 3);
        assert!(row.get("url").is_none());
        let path = Path::new(row["path"].as_str().unwrap());
        assert!(path.is_absolute());
        assert_eq!(fs::read(path).unwrap(), b"abc");
    }
    assert_eq!(
        fs::read(directory.join("redirect.pdf")).unwrap(),
        b"original"
    );
    assert_eq!(
        fs::read(directory.join("redirect (1).pdf")).unwrap(),
        b"abc"
    );
    assert_eq!(
        fs::read(f.root.path().join("New files/Compressed/package.zip")).unwrap(),
        b"abc"
    );
    assert_eq!(f.run(&["list"]).len(), 2);
}

#[test]
fn queue_controls_persist_and_run_skips_paused_and_canceled_files() {
    let f = Fixture::new();
    let rows = f.run(&[
        "download",
        "--queue-only",
        &f.url("a.txt"),
        &f.url("b.txt"),
        &f.url("c.txt"),
    ]);
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| r["state"] == "queued"));
    let id = |name: &str| {
        rows.iter().find(|row| row["fileName"] == name).unwrap()["id"]
            .as_str()
            .unwrap()
    };
    let a = id("a.txt");
    let b = id("b.txt");
    assert_eq!(f.run(&["pause", a])[0]["state"], "paused");
    assert_eq!(f.run(&["cancel", b])[0]["state"], "canceled");
    assert_eq!(f.requests(), 0, "queue-only must work offline");
    let done = f.run(&["run", "--parallel", "1"]);
    assert_eq!(done.len(), 1);
    assert_eq!(done[0]["fileName"], "c.txt");
    assert_eq!(done[0]["state"], "completed");
    assert!(!f.root.path().join("a.txt").exists());
    assert!(!f.root.path().join("b.txt").exists());
    assert_eq!(f.run(&["resume", a])[0]["state"], "completed");
    assert_eq!(fs::read(f.root.path().join("a.txt")).unwrap(), b"abc");
    assert_eq!(f.run(&["status", b])[0]["state"], "canceled");
    f.reject(&["resume", b]);
}

#[cfg(unix)]
#[test]
fn saved_organized_downloads_reject_a_redirected_category_before_connecting() {
    let f = Fixture::new();
    f.run(&[
        "download",
        "--queue-only",
        "--organize",
        &f.url("manual.pdf"),
    ]);
    let category = f.root.path().join("Documents");
    let target = f.root.path().join("elsewhere");
    fs::rename(&category, &target).unwrap();
    std::os::unix::fs::symlink(&target, &category).unwrap();

    let rows = f.start(&["run"]).rows(1);
    assert_eq!(rows[0]["state"], "failed");
    assert_eq!(f.requests(), 0);
    assert!(fs::read_dir(target).unwrap().next().is_none());
}

#[test]
fn a_rejected_link_leaves_none_of_its_batch_in_the_queue() {
    let f = Fixture::new();
    fs::write(f.root.path().join("Compressed"), b"a file, not a folder").unwrap();
    let error = f.reject(&[
        "download",
        "--organize",
        &f.url("manual.pdf"),
        &f.url("package.zip"),
    ]);
    assert!(error.contains("folder"), "{error}");
    assert!(f.run(&["list"]).is_empty());
    assert_eq!(f.requests(), 0);
}

#[test]
fn an_expected_digest_survives_reopening_and_is_checked_before_publication() {
    let f = Fixture::new();
    let url = f.url("source.txt");
    f.run(&[
        "download",
        &url,
        "--queue-only",
        "-o",
        "wrong.txt",
        "--sha256",
        &"0".repeat(64),
    ]);
    let failed = f.start(&["run"]).rows(1);
    assert_eq!(failed[0]["state"], "failed");
    assert!(!f.root.path().join("wrong.txt").exists());
    let good = f.run(&[
        "download",
        &f.url("ok"),
        "-o",
        "my file.txt",
        "--sha256",
        ABC_SHA256,
    ]);
    assert_eq!(good[0]["fileName"], "my file.txt");
    assert_eq!(fs::read(f.root.path().join("my file.txt")).unwrap(), b"abc");
}

#[test]
fn invalid_input_does_not_start_downloads_or_overwrite_explicit_paths() {
    let f = Fixture::new();
    let url = f.url("file.txt");
    let file = f.root.path().join("keep.txt");
    fs::write(&file, b"keep").unwrap();
    f.reject(&["download", &url, "-o", "keep.txt"]);
    f.reject(&["download", &url, "-o", "a", "-d", "b"]);
    f.reject(&["download", &url, "--connections", "0"]);
    f.reject(&["download", &url, "--sha256", "not-a-hash"]);
    f.reject(&["download", &url, "file:///not-an-http-url"]);
    assert_eq!(fs::read(file).unwrap(), b"keep");
    assert!(f.run(&["list"]).is_empty());
    assert_eq!(f.requests(), 0);
}

#[test]
fn http_errors_exit_unsuccessfully_and_still_report_the_failure() {
    let f = Fixture::new();
    let rows = f
        .start(&["download", &f.url("missing?token=private-query")])
        .rows(1);
    assert_eq!(rows[0]["state"], "failed");
    assert!(rows[0]["error"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(!f.root.path().join("missing").exists());
}

#[test]
fn a_second_process_can_control_a_live_owner_without_starting_a_second_writer() {
    let f = Fixture::new();
    let rows = f.run(&["download", "--queue-only", &f.url("held.txt")]);
    let id = rows[0]["id"].as_str().unwrap();
    let owner = f.start(&["run"]);
    let _socket = f.wait_for_request();
    assert_eq!(f.run(&["status", id])[0]["state"], "preparing");
    f.reject(&["run"]);
    f.run(&["pause", id]);
    assert_eq!(owner.rows(1)[0]["state"], "paused");
    assert_eq!(f.run(&["resume", id])[0]["state"], "completed");
    assert_eq!(fs::read(f.root.path().join("held.txt")).unwrap(), b"abc");
}

#[test]
fn pausing_a_file_that_would_start_over_needs_consent() {
    let f = Fixture::new();
    let owner = f.start(&["download", &f.url("partial.bin")]);
    let _socket = f.wait_for_request();
    let id = loop {
        let rows = f.run(&["list"]);
        if rows[0]["bytesWritten"].as_u64().unwrap() > 0 {
            break rows[0]["id"].as_str().unwrap().to_owned();
        }
    };
    let error = f.reject(&["pause", &id]);
    assert!(error.contains("--discard-progress"), "{error}");
    let row = &f.run(&["status", &id])[0];
    assert_eq!(row["state"], "downloading");
    assert!(row["bytesWritten"].as_u64().unwrap() > 0);
    f.run(&["pause", &id, "--discard-progress"]);
    assert_eq!(owner.rows(1)[0]["state"], "paused");
}

#[test]
fn commands_wait_for_each_other_and_ignore_a_marker_left_by_a_killed_owner() {
    let f = Fixture::new();
    f.run(&["list"]);
    let marker = f.root.path().join("queue state/control/owner");
    fs::write(&marker, "0194fdc2-fa2f-7cc0-81d3-ff1207436101").unwrap();
    f.run(&["list"]);
    assert!(!marker.exists());
    let commands: Vec<_> = (0..10)
        .map(|n| f.start(&["download", "--queue-only", &f.url(&format!("{n}.txt"))]))
        .collect();
    for command in commands {
        command.rows(0);
    }
    assert_eq!(f.run(&["list"]).len(), 10);
}

#[test]
fn another_terminal_can_resume_a_paused_file_and_cancel_the_foreground_transfer() {
    let f = Fixture::new();
    let pending = f.run(&[
        "download",
        "--queue-only",
        &f.url("resume.txt"),
        &f.url("later.txt"),
    ]);
    let resume = pending[0]["id"].as_str().unwrap();
    let later = pending[1]["id"].as_str().unwrap();
    f.run(&["pause", resume]);

    let owner = f.start(&["download", &f.url("held.txt"), "--parallel", "2"]);
    let _socket = f.wait_for_request();
    let rows = f.run(&["list"]);
    let held = rows.iter().find(|r| r["fileName"] == "held.txt").unwrap()["id"]
        .as_str()
        .unwrap();
    assert_eq!(f.run(&["resume", resume])[0]["id"], resume);
    assert_eq!(f.run(&["cancel", held])[0]["state"], "canceled");
    owner.rows(1);

    assert_eq!(f.run(&["status", held])[0]["state"], "canceled");
    assert_eq!(f.run(&["status", resume])[0]["state"], "completed");
    assert_eq!(f.run(&["status", later])[0]["state"], "queued");
    assert_eq!(fs::read(f.root.path().join("resume.txt")).unwrap(), b"abc");
    assert!(!f.root.path().join("held.txt").exists());
    assert!(!f.root.path().join("later.txt").exists());
}

#[test]
fn an_interrupted_owner_releases_the_queue_for_recovery() {
    let f = Fixture::new();
    let owner = f.start(&["download", &f.url("held.txt")]);
    let _socket = f.wait_for_request();
    drop(owner);
    let rows = f.run(&["list"]);
    assert_eq!(rows[0]["state"], "paused");
    let id = rows[0]["id"].as_str().unwrap();
    assert_eq!(f.run(&["resume", id])[0]["state"], "completed");
}

#[cfg(unix)]
#[test]
fn ctrl_c_stops_a_running_transfer_without_canceling_the_file() {
    let f = Fixture::new();
    let owner = f.start(&["download", &f.url("held.txt")]);
    let _socket = f.wait_for_request();
    owner.interrupt();
    let out = owner.finish();
    assert_eq!(out.status.code(), Some(130), "{out:?}");
    let rows = f.run(&["list"]);
    assert_eq!(rows[0]["state"], "paused");
    let id = rows[0]["id"].as_str().unwrap();
    assert_eq!(f.run(&["resume", id])[0]["state"], "completed");
}

#[test]
fn a_rejected_batch_keeps_the_download_it_would_have_continued() {
    let f = Fixture::new();
    let url = f.url("missing.pdf");
    fs::write(f.root.path().join("Compressed"), b"a file, not a folder").unwrap();
    let before = f.start(&["download", "--organize", &url]).rows(1);
    f.reject(&["download", "--organize", &url, &f.url("package.zip")]);
    let after = f.run(&["list"]);
    assert_eq!(after.len(), 1);
    assert_eq!(after[0]["id"], before[0]["id"]);
    assert_eq!(after[0]["state"], "paused");
}

#[test]
fn a_failed_or_moved_download_does_not_keep_its_name() {
    let f = Fixture::new();
    for requests in [1, 2] {
        let rows = f
            .start(&["download", &f.url("missing"), "-o", "out.txt"])
            .rows(1);
        assert_eq!(rows[0]["state"], "failed");
        assert_eq!(f.requests(), requests);
        // Running the command again retries the same download.
        assert_eq!(f.run(&["list"]).len(), 1);
    }
    let url = f.url("new.txt");
    for _ in 0..2 {
        assert_eq!(f.run(&[&url])[0]["fileName"], "new.txt");
        fs::remove_file(f.root.path().join("new.txt")).unwrap();
    }
    f.run(&["download", "--queue-only", &url, "-o", "later.txt"]);
    let error = f.reject(&[&url, "-o", "later.txt"]);
    assert!(error.contains("unfinished download"), "{error}");
}

#[test]
fn exact_output_can_be_reused_after_the_original_was_moved() {
    let f = Fixture::new();
    let url = f.url("new.txt");
    f.run(&[&url, "-o", "report.txt"]);
    f.reject(&[&url, "-o", "report.txt"]);
    fs::rename(
        f.root.path().join("report.txt"),
        f.root.path().join("old.txt"),
    )
    .unwrap();
    let rows = f.run(&[&url, "-o", "report.txt"]);
    assert_eq!(rows[0]["fileName"], "report.txt");
    assert_eq!(fs::read(f.root.path().join("report.txt")).unwrap(), b"abc");
    assert_eq!(fs::read(f.root.path().join("old.txt")).unwrap(), b"abc");
}
