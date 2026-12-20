use bododownload_engine::{AddRequest, Engine, Error, FolderRule, MatchBy};

#[tokio::test]
async fn admission_rechecks_identity_and_persists_groups_and_destinations() {
    let root = tempfile::tempdir().unwrap();
    let downloads = root.path().canonicalize().unwrap();
    let manual = downloads.join("manual");
    std::fs::create_dir_all(&manual).unwrap();
    let open = || Engine::open_organized(downloads.join("state"), &downloads, false, None).unwrap();
    let engine = open();
    engine.set_queue_held(true).unwrap();
    engine
        .set_folder_rules(vec![FolderRule {
            by: MatchBy::Extension,
            pattern: "pdf".into(),
            folder: "Reading".into(),
        }])
        .unwrap();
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
    assert_eq!(
        std::path::Path::new(&first.directory),
        downloads.join("Reading")
    );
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
        std::path::Path::new(&engine.add(explicit).await.unwrap().directory),
        manual
    );
    engine.set_folder_rules(vec![]).unwrap();
    drop(engine);
    let engine = open();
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
        std::path::Path::new(&engine.add(req("new.pdf")).await.unwrap().directory),
        downloads.join("Documents")
    );
}

#[tokio::test]
async fn relocated_container_retains_valid_custom_folders_after_rule_is_deleted() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let downloads = root.join("Downloads");
    std::fs::create_dir(&downloads).unwrap();
    let engine = Engine::open_organized(root.join("state"), &downloads, true, None).unwrap();
    engine.set_queue_held(true).unwrap();
    engine
        .set_folder_rules(vec![FolderRule {
            by: MatchBy::Website,
            pattern: "example.org".into(),
            folder: "Research".into(),
        }])
        .unwrap();
    let d = engine
        .add(AddRequest {
            url: "https://cdn.example.org/report.pdf".into(),
            directory: downloads.to_string_lossy().into(),
            file_name: None,
            connections: None,
        })
        .await
        .unwrap();
    engine.set_folder_rules(vec![]).unwrap();
    drop(engine);
    let moved = root.join("new-downloads");
    std::fs::rename(&downloads, &moved).unwrap();
    let engine = Engine::open_organized(root.join("state"), &moved, true, None).unwrap();
    assert_eq!(
        std::path::Path::new(&engine.download(&d.id).unwrap().directory),
        moved.join("Research")
    );
}

#[tokio::test]
async fn a_rule_cannot_make_the_saved_queue_impossible_to_reopen() {
    let root = tempfile::tempdir().unwrap();
    let engine = Engine::open(root.path().into()).unwrap();
    let extension = |pattern: &str| FolderRule {
        by: MatchBy::Extension,
        pattern: pattern.into(),
        folder: "Archives".into(),
    };
    engine.set_folder_rules(vec![extension(".zip")]).unwrap();
    let result = engine.set_folder_rules(vec![extension(".zip"), extension("..zip")]);
    drop(engine);
    let engine = Engine::open(root.path().into()).unwrap();
    assert!(matches!(result, Err(Error::InvalidFolderRule)));
    assert_eq!(engine.folder_rules(), vec![extension("zip")]);
    drop(engine);
    // An earlier app could save a second, literal leading dot. Reloading
    // must never strip it again and turn these into duplicate rules.
    std::fs::write(
        root.path().join("folder-rules.json"),
        serde_json::to_vec(&[extension("zip"), extension(".zip")]).unwrap(),
    )
    .unwrap();
    let engine = Engine::open(root.path().into()).unwrap();
    let mut saved = engine.folder_rules();
    assert_eq!(saved, vec![extension("zip"), extension(".zip")]);
    saved.push(extension(".pdf"));
    engine.set_folder_rules(saved).unwrap();
    drop(engine);
    let reopened = Engine::open(root.path().into()).unwrap();
    assert_eq!(
        reopened.folder_rules(),
        vec![extension("zip"), extension(".zip"), extension("pdf")]
    );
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
async fn folder_rules_match_the_decoded_safe_name_when_a_link_has_no_preview() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().canonicalize().unwrap();
    let engine = Engine::open_organized(dir.join("state"), &dir, false, None).unwrap();
    engine.set_queue_held(true).unwrap();
    engine
        .set_folder_rules(vec![FolderRule {
            by: MatchBy::FileName,
            pattern: "annual report".into(),
            folder: "Research".into(),
        }])
        .unwrap();
    let req = |path: &str| AddRequest {
        url: format!("https://example.org/{path}"),
        directory: dir.to_string_lossy().into_owned(),
        file_name: None,
        connections: None,
    };
    let entry = engine.add(req("Annual%20Report%2Epdf")).await.unwrap();
    assert_eq!(entry.file_name, "Annual Report.pdf");
    assert_eq!(std::path::Path::new(&entry.directory), dir.join("Research"));
    let unsafe_name = engine.add(req("..%2Fescape.zip")).await.unwrap();
    assert_eq!(unsafe_name.file_name, "download");
}

#[tokio::test]
async fn retransmitting_a_remote_request_keeps_its_original_folder_after_rules_change() {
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
    engine
        .set_folder_rules(vec![FolderRule {
            by: MatchBy::Extension,
            pattern: "txt".into(),
            folder: "Reading".into(),
        }])
        .unwrap();
    drop(engine);
    let engine = open();
    let replay = engine
        .add_remote(request.clone(), 10, 0, "phone", "one")
        .await
        .unwrap();
    assert_eq!(original.id, replay.id);
    assert_eq!(original.directory, replay.directory);
    assert!(!dir.join("Reading").exists());
    let new = engine
        .add_remote(request, 10, 0, "phone", "two")
        .await
        .unwrap();
    assert_eq!(std::path::Path::new(&new.directory), dir.join("Reading"));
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
    std::fs::create_dir(&other).unwrap();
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
        serde_json::from_slice(&std::fs::read(&journal).unwrap()).unwrap();
    let old = &mut saved["downloads"][0];
    old["remote"].as_object_mut().unwrap().remove("organized");
    old["download"]["fileName"] = "Report%2Epdf".into();
    std::fs::write(&journal, serde_json::to_vec(&saved).unwrap()).unwrap();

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
    assert_eq!(std::path::Path::new(&new.directory), dir.join("Documents"));
}
