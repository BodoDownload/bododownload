use bododownload_engine::{Engine, Error};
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
    let (mut socket, _) = listener.accept().await.unwrap();
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        request.push(socket.read_u8().await.unwrap());
    }
    let request = String::from_utf8(request).unwrap();
    assert!(request.starts_with(&format!("GET {path} HTTP/1.1\r\n")));
    assert!(request
        .to_ascii_lowercase()
        .contains("\r\nrange: bytes=0-0\r\n"));
    socket
}
