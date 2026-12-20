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
