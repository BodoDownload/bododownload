use bododownload_engine::{file_folder, suggested_filename, AddRequest, Engine, Error};
use std::{fs, path::Path};

#[tokio::test]
async fn admission_rechecks_identity_and_persists_groups_and_destinations() {
    let root = tempfile::tempdir().unwrap();
    let downloads = root.path().canonicalize().unwrap();
    let manual = downloads.join("manual");
    fs::create_dir_all(&manual).unwrap();
    let open = || Engine::open_organized(downloads.join("state"), &downloads, false, None).unwrap();
    let engine = open();
    engine.set_queue_held(true).unwrap();
    let req = |name: &str| AddRequest {
        url: format!("https://example.org/{name}"),
        directory: downloads.to_string_lossy().into(),
        file_name: None,
        connections: None,
    };
    let (a, b) = tokio::join!(
        engine.import(req("first.pdf#A"), None, Some("test-group"), false),
        engine.import(req("first.pdf#B"), None, Some("test-group"), false),
    );
    let first = match (a, b) {
        (Ok(d), Err(Error::Duplicate)) | (Err(Error::Duplicate), Ok(d)) => d,
        other => panic!("unexpected admission {other:?}"),
    };
    assert_eq!(Path::new(&first.directory), downloads.join("Documents"));
    let second = engine
        .import(req("second.pdf"), None, Some("test-group"), false)
        .await
        .unwrap();
    let copy = engine
        .import(req("first.pdf"), None, None, true)
        .await
        .unwrap();
    assert_ne!(copy.file_name, first.file_name);
    let mut explicit = req("explicit.pdf");
    explicit.directory = manual.to_string_lossy().into();
    assert_eq!(
        Path::new(&engine.add(explicit).await.unwrap().directory),
        manual
    );
    let chosen_root = engine
        .import_to_directory(req("chosen.zip"), None, None, false)
        .await
        .unwrap();
    assert_eq!(Path::new(&chosen_root.directory), downloads);
    assert!(!downloads.join("Compressed").exists());
    assert!(matches!(
        engine
            .import_to_directory(req("chosen.zip"), None, None, false)
            .await,
        Err(Error::Duplicate)
    ));
    drop(engine);
    let engine = open();
    assert_eq!(
        engine.download(&chosen_root.id).unwrap().directory,
        chosen_root.directory
    );
    assert_eq!(
        engine.batch_members(&first.id),
        vec![first.id.clone(), second.id]
    );
    assert_eq!(
        engine.download(&first.id).unwrap().directory,
        first.directory
    );
    assert_eq!(
        engine
            .existing("https://EXAMPLE.ORG/first.pdf#another")
            .unwrap()
            .id,
        copy.id
    );
    assert_eq!(
        Path::new(&engine.add(req("new.pdf")).await.unwrap().directory),
        downloads.join("Documents")
    );
}

#[tokio::test]
async fn relocated_mobile_container_keeps_older_folders_and_organizes_new_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let downloads = root.join("Downloads");
    fs::create_dir(&downloads).unwrap();
    let state = root.join("state");
    let engine = Engine::open_organized(state.clone(), &downloads, true, None).unwrap();
    engine.set_queue_held(true).unwrap();
    let request = |directory: &Path, name: &str| AddRequest {
        url: format!("https://example.org/{name}"),
        directory: directory.to_string_lossy().into_owned(),
        file_name: None,
        connections: None,
    };
    let history = [
        ("notes.pdf", "Research"),
        ("report.zip", "Archives"),
        ("movie.mp4", "Videos"),
        ("firmware.iso", "Disk images"),
        ("app.apk", "Apps"),
        ("model.bin", "Data"),
        ("README", "Other"),
    ];
    let mut ids = Vec::new();
    for (name, _) in history {
        ids.push(engine.add(request(&downloads, name)).await.unwrap().id);
    }
    assert!(matches!(
        engine
            .import_to_directory(request(&root, "invalid.pdf"), None, None, false)
            .await,
        Err(Error::InvalidDirectory)
    ));
    drop(engine);

    // Model the paths persisted by older apps before the OS moved the container.
    let journal = state.join("queue.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
    for (index, (_, old)) in history.iter().enumerate() {
        saved["downloads"][index]["download"]["directory"] = serde_json::json!(downloads.join(old));
    }
    fs::write(&journal, serde_json::to_vec(&saved).unwrap()).unwrap();
    let moved = root.join("new-downloads");
    fs::rename(&downloads, &moved).unwrap();
    let engine = Engine::open_organized(state.clone(), &moved, true, None).unwrap();
    for (id, (_, old)) in ids.iter().zip(history) {
        assert_eq!(
            Path::new(&engine.download(id).unwrap().directory),
            moved.join(old)
        );
        assert!(!moved.join(old).exists());
    }
    let entry = engine.add(request(&moved, "new.zip")).await.unwrap();
    assert_eq!(Path::new(&entry.directory), moved.join("Compressed"));
    drop(engine);
    let engine = Engine::open_organized(state, &moved, true, None).unwrap();
    assert_eq!(
        engine.download(&entry.id).unwrap().directory,
        entry.directory
    );
}

#[tokio::test]
async fn legacy_folder_file_is_ignored_and_left_untouched_even_if_corrupt() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().canonicalize().unwrap();
    let state = dir.join("state");
    fs::create_dir(&state).unwrap();
    let legacy = state.join("folder-rules.json");
    for data in [
        r#"[{"by":"extension","pattern":"pdf","folder":"Reading"}]"#,
        "{",
    ] {
        fs::write(&legacy, data).unwrap();
        let engine = Engine::open_organized(state.clone(), &dir, false, None).unwrap();
        engine.set_queue_held(true).unwrap();
        let entry = engine
            .add(AddRequest {
                url: "https://example.org/site.zip".into(),
                directory: dir.to_string_lossy().into_owned(),
                file_name: Some("Report.PDF".into()),
                connections: None,
            })
            .await
            .unwrap();
        assert_eq!(Path::new(&entry.directory), dir.join("Documents"));
        assert!(!dir.join("Reading").exists());
        assert_eq!(fs::read_to_string(&legacy).unwrap(), data);
    }
}

#[tokio::test]
async fn duplicate_archives_keep_their_full_extension_and_do_not_overwrite_existing_parts() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().canonicalize().unwrap();
    let engine = Engine::open_organized(dir.join("state"), &dir, false, None).unwrap();
    engine.set_queue_held(true).unwrap();
    let folder = dir.join("Compressed");
    fs::create_dir(&folder).unwrap();
    for suffix in ["7z.001", "part02.rar", "tar.gz"] {
        let name = format!("data.{suffix}");
        let path = folder.join(&name);
        fs::write(&path, b"original").unwrap();
        for index in 1..=2 {
            let entry = engine
                .add(AddRequest {
                    url: "https://example.org/download".into(),
                    directory: dir.to_string_lossy().into_owned(),
                    file_name: Some(name.clone()),
                    connections: None,
                })
                .await
                .unwrap();
            assert_eq!(entry.file_name, format!("data ({index}).{suffix}"));
            assert_eq!(file_folder(&entry.file_name), "Compressed");
            assert_eq!(Path::new(&entry.directory), folder);
        }
        assert_eq!(fs::read(&path).unwrap(), b"original");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_copies_keep_valid_names_even_near_the_filename_limit() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().canonicalize().unwrap();
    let engine = Engine::open_organized(dir.join("state"), &dir, false, None).unwrap();
    engine.set_queue_held(true).unwrap();
    let mut copies = tokio::task::JoinSet::new();
    for _ in 0..24 {
        let engine = engine.clone();
        let request = AddRequest {
            url: "https://example.org/file".into(),
            directory: dir.to_string_lossy().into_owned(),
            file_name: Some(format!("{}.pdf", "数".repeat(72))),
            connections: None,
        };
        copies.spawn(async move { engine.import(request, None, None, true).await.unwrap() });
    }
    let mut names = std::collections::HashSet::new();
    while let Some(copy) = copies.join_next().await {
        let copy = copy.unwrap();
        assert!(
            bododownload_engine::valid_file_name(&copy.file_name),
            "{}",
            copy.file_name
        );
        assert!(copy.file_name.ends_with(".pdf"));
        assert!(names.insert(copy.file_name));
    }
    assert_eq!(names.len(), 24);
}

#[tokio::test]
async fn preview_and_admission_share_the_decoded_safe_url_name() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().canonicalize().unwrap();
    let engine = Engine::open_organized(dir.join("state"), &dir, false, None).unwrap();
    engine.set_queue_held(true).unwrap();
    let req = |path: &str| AddRequest {
        url: format!("https://example.org/{path}"),
        directory: dir.to_string_lossy().into_owned(),
        file_name: None,
        connections: None,
    };
    let entry = engine
        .add(req("Annual%20Report%2Epdf?fake=.exe#movie.mkv"))
        .await
        .unwrap();
    assert_eq!(
        suggested_filename(&entry.url),
        Some(entry.file_name.clone())
    );
    assert_eq!(entry.file_name, "Annual Report.pdf");
    assert_eq!(Path::new(&entry.directory), dir.join("Documents"));
    let unsafe_name = engine.add(req("..%2Fescape.zip")).await.unwrap();
    assert_eq!(unsafe_name.file_name, "download");
    assert_eq!(
        suggested_filename(&unsafe_name.url).as_deref(),
        Some("download")
    );
    assert_eq!(Path::new(&unsafe_name.directory), dir.join("General"));
    assert_eq!(suggested_filename("file:///tmp/malicious.txt"), None);
    assert_eq!(
        suggested_filename("https://user:pass@example.org/d.pdf"),
        None
    );
}

#[tokio::test]
async fn retransmitting_a_remote_request_keeps_its_original_custom_folder() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().canonicalize().unwrap();
    let state = dir.join("state");
    let open = || Engine::open_organized(state.clone(), &dir, false, None).unwrap();
    let engine = open();
    engine.set_queue_held(true).unwrap();
    let request = AddRequest {
        url: "https://example.org/notes.txt".into(),
        directory: dir.to_string_lossy().into_owned(),
        file_name: None,
        connections: None,
    };
    let original = engine
        .add_remote(request.clone(), 10, 0, "phone", "one")
        .await
        .unwrap();
    drop(engine);
    let journal = state.join("queue.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
    saved["downloads"][0]["download"]["directory"] = serde_json::json!(dir.join("Reading"));
    fs::write(&journal, serde_json::to_vec(&saved).unwrap()).unwrap();
    fs::remove_dir(dir.join("Documents")).unwrap();
    let engine = open();
    let replay = engine
        .add_remote(request.clone(), 10, 0, "phone", "one")
        .await
        .unwrap();
    assert_eq!(original.id, replay.id);
    assert_eq!(Path::new(&replay.directory), dir.join("Reading"));
    assert!(!dir.join("Reading").exists());
    assert!(!dir.join("Documents").exists());
    let new = engine
        .add_remote(request, 10, 0, "phone", "two")
        .await
        .unwrap();
    assert_eq!(Path::new(&new.directory), dir.join("Documents"));
}

#[tokio::test]
async fn replay_of_a_legacy_remote_link_uses_its_original_encoded_name() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().canonicalize().unwrap();
    let state = dir.join("state");
    let open = || Engine::open_organized(state.clone(), &dir, false, None).unwrap();
    let engine = open();
    engine.set_queue_held(true).unwrap();
    let other = dir.join("Other");
    fs::create_dir(&other).unwrap();
    let request = AddRequest {
        url: "https://example.org/Report%2Epdf".into(),
        directory: dir.to_string_lossy().into_owned(),
        file_name: None,
        connections: None,
    };
    let mut manual = request.clone();
    manual.directory = other.to_string_lossy().into_owned();
    let original = engine
        .add_remote(manual.clone(), 7, 0, "phone", "old")
        .await
        .unwrap();
    engine
        .add_remote(manual, 7, 0, "phone", "manual")
        .await
        .unwrap();
    drop(engine);

    // Earlier queues stored the raw final URL segment under Other and
    // omitted the routing mode. Preserve the second, explicit destination.
    let journal = state.join("queue.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
    let old = &mut saved["downloads"][0];
    old["remote"].as_object_mut().unwrap().remove("organized");
    old["download"]["fileName"] = "Report%2Epdf".into();
    fs::write(&journal, serde_json::to_vec(&saved).unwrap()).unwrap();

    let engine = open();
    let replay = engine
        .add_remote(request.clone(), 7, 0, "phone", "old")
        .await
        .unwrap();
    assert_eq!(replay.id, original.id);
    assert_eq!(replay.directory, original.directory);
    assert_eq!(replay.file_name, "Report%2Epdf");
    assert!(!dir.join("Documents").exists());
    assert!(matches!(
        engine
            .add_remote(request.clone(), 7, 0, "phone", "manual")
            .await,
        Err(Error::RemoteRequestConflict)
    ));
    let new = engine
        .add_remote(request, 7, 0, "phone", "new")
        .await
        .unwrap();
    assert_eq!(new.file_name, "Report.pdf");
    assert_eq!(Path::new(&new.directory), dir.join("Documents"));
}
