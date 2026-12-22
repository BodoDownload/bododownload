use bododownload_engine::{AddRequest, DownloadState, Engine, Error};
use serde_json::json;
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn follows_redirect_and_drops_an_unbounded_full_response() {
    let state = TempDir::new().unwrap();
    let engine = Engine::open(state.path().to_owned()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let release = CancellationToken::new();
    let server = tokio::spawn({
        let release = release.clone();
        async move {
            let mut redirect = receive_request(&listener, "/link").await;
            redirect
                .write_all(
                    b"HTTP/1.1 302 Found\r\nLocation: /folder/final%20name.zip?token=fixture#ignored\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
            drop(redirect);

            let mut content =
                receive_request(&listener, "/folder/final%20name.zip?token=fixture").await;
            content
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 22000000000\r\nContent-Disposition: attachment; filename=\"../bad.zip\"\r\n\r\n",
                )
                .await
                .unwrap();
            release.cancelled().await;
        }
    });
    let result = tokio::time::timeout(
        Duration::from_secs(3),
        engine.probe_link(&format!("{base_url}/link")),
    )
    .await;
    release.cancel();
    server.await.unwrap();

    assert_eq!(
        serde_json::to_value(result.unwrap().unwrap()).unwrap(),
        json!({
            "fileName": "final name.zip",
            "totalBytes": 22_000_000_000_u64,
            "resumable": false,
            "finalUrl": format!("{base_url}/folder/final%20name.zip?token=fixture"),
        })
    );
    assert!(engine.list().is_empty());
    assert!(!state.path().join("queue.json").exists());
}

#[tokio::test]
async fn resumability_requires_a_strong_validator_and_exactly_one_probe_byte() {
    let state = TempDir::new().unwrap();
    let engine = Engine::open(state.path().to_owned()).unwrap();
    let (url, server) =
        serve_once(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-0/50\r\nContent-Length: 1\r\nETag: \"immutable\"\r\nContent-Disposition: attachment; filename=\"original.bin\"; filename*=UTF-8''gr%C3%BCn.bin\r\n\r\nx")
            .await;
    let result = engine.probe_link(&url).await.unwrap();
    server.await.unwrap();
    assert_eq!(result.file_name, "grün.bin");
    assert_eq!(result.total_bytes, Some(50));
    assert!(result.resumable);

    let (url, server) = serve_once(
        "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nContent-Disposition: attachment; filename=\"grün.pdf\"\r\n\r\n"
            .as_bytes(),
    )
    .await;
    assert_eq!(engine.probe_link(&url).await.unwrap().file_name, "grün.pdf");
    server.await.unwrap();

    let (url, server) =
        serve_once(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-0/50\r\nContent-Length: 1\r\nETag: W/\"immutable\"\r\n\r\nx")
            .await;
    let result = engine.probe_link(&url).await.unwrap();
    server.await.unwrap();
    assert_eq!(result.file_name, "download");
    assert_eq!(result.total_bytes, Some(50));
    assert!(!result.resumable);

    let (url, server) =
        serve_once(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-0/50\r\nTransfer-Encoding: chunked\r\nETag: \"immutable\"\r\n\r\n2\r\nxx\r\n0\r\n\r\n")
            .await;
    assert!(matches!(
        engine.probe_link(&url).await,
        Err(Error::InvalidRange)
    ));
    server.await.unwrap();
    assert!(matches!(
        engine.probe_link("file:///tmp/report.bin").await,
        Err(Error::InvalidUrl)
    ));
}

async fn serve_once(response: &'static [u8]) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let mut socket = receive_request(&listener, "/").await;
        socket.write_all(response).await.unwrap();
    });
    (url, server)
}

async fn receive_request(listener: &TcpListener, path: &str) -> TcpStream {
    let (socket, request) = read_request(listener, path).await;
    assert!(request
        .to_ascii_lowercase()
        .contains("\r\nrange: bytes=0-0\r\n"));
    socket
}

async fn read_request(listener: &TcpListener, path: &str) -> (TcpStream, String) {
    let (mut socket, _) = listener.accept().await.unwrap();
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        request.push(socket.read_u8().await.unwrap());
    }
    let request = String::from_utf8(request).unwrap();
    assert!(request.starts_with(&format!("GET {path} HTTP/1.1\r\n")));
    assert!(
        request.to_ascii_lowercase().contains(&format!(
            "\r\nuser-agent: {}\r\n",
            bododownload_engine::USER_AGENT.to_ascii_lowercase()
        )),
        "{request}"
    );
    (socket, request)
}

const PREVIEW: &str = "206 Partial Content\r\nContent-Range: bytes 0-0/3\r\nETag: \"v1\"\r\nContent-Length: 1\r\n\r\na";
const BODY: &str = "206 Partial Content\r\nContent-Range: bytes 0-2/3\r\nETag: \"v1\"\r\nContent-Length: 3\r\n\r\nabc";

async fn origin(
    steps: Vec<(&'static str, &'static str, &'static str)>,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        for (path, span, reply) in steps {
            let (mut socket, request) = read_request(&listener, path).await;
            let headers = request.to_ascii_lowercase();
            assert!(
                headers.contains(&format!("\r\nrange: bytes={span}\r\n")),
                "{request}"
            );
            let conditional = headers.lines().find(|line| line.starts_with("if-range:"));
            assert_eq!(
                conditional,
                match span {
                    "0-0" => None,
                    "0-2" => Some("if-range: \"v1\""),
                    "0-3" => Some("if-range: \"v2\""),
                    _ => panic!("unexpected range"),
                }
            );
            let wire = format!("HTTP/1.1 {reply}");
            socket.write_all(wire.as_bytes()).await.unwrap();
        }
    });
    (base, server)
}

async fn download(engine: &Engine, dir: &TempDir, url: &str, size: Option<u64>) -> Vec<u8> {
    let mut end = engine.transfer_events();
    let added = engine
        .add_with_expected_length(
            AddRequest {
                url: url.to_string(),
                directory: dir.path().to_string_lossy().into_owned(),
                file_name: Some("payload.bin".into()),
                connections: None,
            },
            size,
        )
        .await
        .unwrap();
    let event = tokio::time::timeout(Duration::from_secs(4), end.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.id, added.id);
    assert_eq!(event.state, DownloadState::Completed);
    std::fs::read(dir.path().join(added.file_name)).unwrap()
}

#[tokio::test]
async fn automatic_storage_uses_the_safe_preview_name_instead_of_the_url_extension() {
    const NAME: &str = "206 Partial Content\r\nContent-Range: bytes 0-0/3\r\nETag: \"v1\"\r\n\
        Content-Disposition: attachment; filename*=UTF-8''Annual%20Report%2Epdf\r\nContent-Length: 1\r\n\r\na";
    let (base, server) = origin(vec![("/link.zip", "0-0", NAME), ("/link.zip", "0-2", BODY)]).await;
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let engine = Engine::open_organized(root.join("state"), &root, false, None).unwrap();
    let url = format!("{base}/link.zip");
    let probe = engine.probe_link(&url).await.unwrap();
    let mut events = engine.transfer_events();
    let item = engine
        .import(
            AddRequest {
                url,
                directory: root.to_string_lossy().into_owned(),
                file_name: Some(probe.file_name),
                connections: None,
            },
            None,
            None,
            false,
        )
        .await
        .unwrap();
    let event = tokio::time::timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.id, item.id);
    assert_eq!(event.state, DownloadState::Completed);
    let path = engine.completed_file(&item.id).unwrap();
    assert_eq!(path, root.join("Documents/Annual Report.pdf"));
    assert_eq!(std::fs::read(path).unwrap(), b"abc");
    assert!(!root.join("Compressed").exists());
    server.await.unwrap();
}

#[tokio::test]
async fn verified_preview_skips_exactly_one_redundant_probe() {
    let (base, server) = origin(vec![
        ("/file", "0-0", PREVIEW),
        ("/file", "0-2", BODY),
        ("/file", "0-0", PREVIEW),
        ("/file", "0-2", BODY),
    ])
    .await;
    let dir = TempDir::new().unwrap();
    let engine = Engine::open(dir.path().to_owned()).unwrap();
    let url = format!("{base}/file");
    engine.probe_link(&url).await.unwrap();
    for _ in 0..2 {
        assert_eq!(download(&engine, &dir, &url, None).await, b"abc");
    }
    server.await.unwrap();
}

#[tokio::test]
async fn stale_preview_reprobes_before_starting_a_clean_generation() {
    for changed in [
        "416 Range Not Satisfiable\r\nContent-Range: bytes */4\r\nContent-Length: 0\r\n\r\n",
        "200 OK\r\nContent-Length: 4\r\n\r\nstal",
        "206 Partial Content\r\nContent-Range: bytes 0-2/4\r\nETag: \"v2\"\r\nContent-Length: 3\r\n\r\nold",
    ] {
        let (base, server) = origin(vec![
            ("/file", "0-0", PREVIEW),
            ("/file", "0-2", changed),
            ("/file", "0-0", "206 Partial Content\r\nContent-Range: bytes 0-0/4\r\nETag: \"v2\"\r\nContent-Length: 1\r\n\r\nn"),
            ("/file", "0-3", "206 Partial Content\r\nContent-Range: bytes 0-3/4\r\nETag: \"v2\"\r\nContent-Length: 4\r\n\r\nnew!"),
        ])
        .await;
        let dir = TempDir::new().unwrap();
        let engine = Engine::open(dir.path().to_owned()).unwrap();
        let url = format!("{base}/file");
        engine.probe_link(&url).await.unwrap();
        assert_eq!(download(&engine, &dir, &url, None).await, b"new!");
        server.await.unwrap();
    }
}

#[tokio::test]
async fn redirects_different_query_strings_and_expected_lengths_require_new_probes() {
    let (base, server) = origin(vec![
        (
            "/link",
            "0-0",
            "302 Found\r\nLocation: /file\r\nContent-Length: 0\r\n\r\n",
        ),
        ("/file", "0-0", PREVIEW),
        ("/file", "0-0", PREVIEW),
        ("/file", "0-2", BODY),
        ("/file?token=a", "0-0", PREVIEW),
        ("/file?token=b", "0-0", PREVIEW),
        ("/file?token=b", "0-2", BODY),
        ("/file", "0-0", PREVIEW),
        ("/file", "0-0", PREVIEW),
        ("/file", "0-2", BODY),
    ])
    .await;
    let dir = TempDir::new().unwrap();
    let engine = Engine::open(dir.path().to_owned()).unwrap();
    for (preview, actual, size) in [
        ("/link", "/file", None),
        ("/file?token=a", "/file?token=b", None),
        ("/file", "/file", Some(3)),
    ] {
        engine
            .probe_link(&format!("{base}{preview}"))
            .await
            .unwrap();
        assert_eq!(
            download(&engine, &dir, &format!("{base}{actual}"), size).await,
            b"abc"
        );
    }
    server.await.unwrap();
}

#[tokio::test]
async fn an_existing_queued_item_cannot_consume_a_new_preview() {
    let (base, server) = origin(vec![
        ("/file", "0-0", PREVIEW),
        ("/file", "0-0", PREVIEW),
        ("/file", "0-2", BODY),
    ])
    .await;
    let dir = TempDir::new().unwrap();
    let engine = Engine::open(dir.path().to_owned()).unwrap();
    let url = format!("{base}/file");
    engine.set_queue_held(true).unwrap();
    let mut end = engine.transfer_events();
    engine
        .add(AddRequest {
            url: url.clone(),
            directory: dir.path().to_string_lossy().into_owned(),
            file_name: None,
            connections: None,
        })
        .await
        .unwrap();
    engine.probe_link(&url).await.unwrap();
    engine.set_queue_held(false).unwrap();
    let event = tokio::time::timeout(Duration::from_secs(4), end.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.state, DownloadState::Completed);
    server.await.unwrap();
}

#[tokio::test]
async fn full_response_accepts_matching_strong_checksums_and_ignores_unknown_ones() {
    let (url, server) = serve_once(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nContent-Digest: sha-256=:ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=:\r\nDigest: md5=ignored, SHA-512=3a81oZNherrMQXNJriBBMRLm+k6JqX6iCp7u5ktV05ohkpkqJ0/BqDa6PCOj/uu9RU1EI2Q86A4qmslPpUyknw==\r\n\r\nabc").await;
    let dir = TempDir::new().unwrap();
    let engine = Engine::open(dir.path().to_owned()).unwrap();
    assert_eq!(download(&engine, &dir, &url, None).await, b"abc");
    server.await.unwrap();
}

#[tokio::test]
async fn preview_preserves_repr_digest_not_the_digest_of_the_one_byte_sample() {
    let preview = "206 Partial Content\r\nContent-Range: bytes 0-0/3\r\nETag: \"v1\"\r\nContent-Length: 1\r\nRepr-Digest: sha-256=:ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=:\r\nContent-Digest: sha-256=:ypeBEsobvcr6wjGzmiPcTaeG7/gUfE5yuYB3ha/uSLs=:\r\n\r\na";
    let corrupt = "206 Partial Content\r\nContent-Range: bytes 0-2/3\r\nETag: \"v1\"\r\nContent-Length: 3\r\n\r\naxc";
    let (base, server) = origin(vec![
        ("/file", "0-0", preview),
        ("/file", "0-2", corrupt),
        ("/file", "0-0", preview),
        ("/file", "0-2", BODY),
    ])
    .await;
    let dir = TempDir::new().unwrap();
    let engine = Engine::open(dir.path().to_owned()).unwrap();
    let url = format!("{base}/file");
    engine.probe_link(&url).await.unwrap();
    engine.set_conditions(Default::default()).unwrap();
    let mut events = engine.transfer_events();
    let item = engine
        .add(AddRequest {
            url,
            file_name: Some("payload.bin".into()),
            directory: dir.path().to_string_lossy().into_owned(),
            connections: None,
        })
        .await
        .unwrap();
    let failed_event = tokio::time::timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(failed_event.state, DownloadState::Failed);
    let failed = engine.download(&item.id).unwrap();
    assert!(failed.error.unwrap().contains("Checksum mismatch"));
    assert_eq!(failed.bytes_written, 0);
    assert!(failed.segments.is_empty());
    let file = dir.path().join(&item.file_name);
    assert!(!file.exists());
    assert!(!dir
        .path()
        .join(format!(".bododownload-{}.part", item.id))
        .exists());
    drop(engine);
    let engine = Engine::open(dir.path().to_owned()).unwrap();
    assert!(engine
        .download(&item.id)
        .unwrap()
        .error
        .unwrap()
        .contains("Checksum mismatch"));
    let mut events = engine.transfer_events();
    engine.resume(&item.id).unwrap();
    let done = tokio::time::timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(done.state, DownloadState::Completed);
    assert_eq!(std::fs::read(file).unwrap(), b"abc");
    server.await.unwrap();
}

#[tokio::test]
async fn checksum_is_not_lost_when_the_same_resource_switches_to_a_full_body() {
    const CHECKSUM: &str =
        "Repr-Digest: sha-256=:ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=:\r\n";
    for (probe, ignored) in [(CHECKSUM, ""), ("", CHECKSUM)] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let probe = format!("206 Partial Content\r\nContent-Range: bytes 0-0/3\r\nETag: \"v1\"\r\nContent-Length: 1\r\n{probe}\r\na");
            let ignored =
                format!("200 OK\r\nETag: \"v1\"\r\nContent-Length: 3\r\n{ignored}\r\nabc");
            let corrupt = "200 OK\r\nETag: \"v1\"\r\nContent-Length: 3\r\n\r\naxc";
            for reply in [probe.as_str(), ignored.as_str(), corrupt] {
                let (mut socket, _) = read_request(&listener, "/file").await;
                socket
                    .write_all(format!("HTTP/1.1 {reply}").as_bytes())
                    .await
                    .unwrap();
            }
        });
        let dir = TempDir::new().unwrap();
        let engine = Engine::open(dir.path().join("state")).unwrap();
        let mut events = engine.transfer_events();
        let item = engine
            .add(AddRequest {
                url,
                directory: dir.path().to_string_lossy().into_owned(),
                file_name: None,
                connections: None,
            })
            .await
            .unwrap();
        let event = tokio::time::timeout(Duration::from_secs(4), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event.state, DownloadState::Failed);
        assert_eq!(
            engine.download(&item.id).unwrap().error_code,
            Some(bododownload_engine::DownloadErrorCode::IntegrityFailure)
        );
        assert!(!dir.path().join("file").exists());
        server.await.unwrap();
    }
}

#[tokio::test]
async fn interrupted_full_body_cannot_lose_its_checksum_on_retry_or_apply_it_to_another_entity() {
    for (tag, expected) in [
        ("v1", DownloadState::Failed),
        ("v2", DownloadState::Completed),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut socket = receive_request(&listener, "/file").await;
            socket.write_all(b"HTTP/1.1 200 OK\r\nETag: \"v1\"\r\nContent-Length: 3\r\nContent-Digest: sha-256=:ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=:\r\n\r\na").await.unwrap();
            drop(socket);
            let (mut next, _) = read_request(&listener, "/file").await;
            next.write_all(
                format!("HTTP/1.1 200 OK\r\nETag: \"{tag}\"\r\nContent-Length: 3\r\n\r\naxc")
                    .as_bytes(),
            )
            .await
            .unwrap();
        });
        let dir = TempDir::new().unwrap();
        let engine = Engine::open(dir.path().join("state")).unwrap();
        let mut events = engine.transfer_events();
        engine
            .add(AddRequest {
                url,
                directory: dir.path().to_string_lossy().into_owned(),
                file_name: None,
                connections: None,
            })
            .await
            .unwrap();
        let event = tokio::time::timeout(Duration::from_secs(4), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event.state, expected);
        assert_eq!(
            dir.path().join("file").exists(),
            expected == DownloadState::Completed
        );
        server.await.unwrap();
    }
}

#[tokio::test]
async fn overlapping_saved_ranges_cannot_publish_a_file_with_a_hole() {
    let (base, server) = origin(vec![("/file", "0-0", PREVIEW), ("/file", "0-2", BODY)]).await;
    let dir = TempDir::new().unwrap();
    let state = dir.path().join("state");
    let url = format!("{base}/file");
    let engine = Engine::open(state.clone()).unwrap();
    engine.set_queue_held(true).unwrap();
    let item = engine
        .add(AddRequest {
            url: url.clone(),
            directory: dir.path().to_string_lossy().into_owned(),
            file_name: None,
            connections: None,
        })
        .await
        .unwrap();
    drop(engine);

    // The offsets add up to the right total, but byte 1 is counted twice
    // and the stage never received byte 2. Restart from a clean generation.
    let journal = state.join("queue.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&journal).unwrap()).unwrap();
    let record = &mut saved["downloads"][0];
    record["validator"] = json!({"resource":url,"etag":"\"v1\"","length":3});
    record["download"]["totalBytes"] = json!(3);
    record["download"]["bytesWritten"] = json!(3);
    record["download"]["segments"] = json!([
        {"start":0,"end":2,"written":2}, {"start":1,"end":2,"written":1}
    ]);
    std::fs::write(journal, serde_json::to_vec(&saved).unwrap()).unwrap();
    std::fs::write(
        dir.path().join(format!(".bododownload-{}.part", item.id)),
        b"ab\0",
    )
    .unwrap();

    let engine = Engine::open(state).unwrap();
    let mut events = engine.transfer_events();
    engine.set_queue_held(false).unwrap();
    let event = tokio::time::timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.state, DownloadState::Completed);
    assert_eq!(
        std::fs::read(engine.completed_file(&item.id).unwrap()).unwrap(),
        b"abc"
    );
    server.await.unwrap();
}

#[tokio::test]
async fn a_partial_response_labeled_200_cannot_be_saved_as_a_complete_download() {
    let (url, server) = serve_once(
        b"HTTP/1.1 200 OK\r\nContent-Range: bytes 0-0/10000\r\nContent-Length: 1\r\n\r\nx",
    )
    .await;
    let dir = TempDir::new().unwrap();
    let engine = Engine::open(dir.path().join("state")).unwrap();
    let mut events = engine.transfer_events();
    let item = engine
        .add(AddRequest {
            url,
            directory: dir.path().to_string_lossy().into_owned(),
            file_name: None,
            connections: None,
        })
        .await
        .unwrap();
    let event = tokio::time::timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.state, DownloadState::Failed);
    assert!(!dir.path().join(item.file_name).exists());
    server.await.unwrap();
}
