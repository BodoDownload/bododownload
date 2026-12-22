#![cfg(feature = "host")]

use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    routing::get,
    Router,
};
use bododownload_engine::{AddRequest, DownloadState, Engine, TransferPolicy};
use bododownload_lan::{pair, Host, HostConfig};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;

const RANGE: usize = 4 * 1024 * 1024;
const SIZE: usize = 3 * RANGE;

#[derive(Clone, Default)]
struct Origin {
    missing: Arc<Mutex<Vec<(usize, usize)>>>,
    ready: Arc<std::sync::atomic::AtomicBool>,
    changed: Arc<std::sync::atomic::AtomicBool>,
}

fn contents(start: usize, end: usize) -> Vec<u8> {
    (start..end)
        .map(|position| (position % 251) as u8)
        .collect()
}

async fn ranges(
    State(origin): State<Origin>,
    headers: HeaderMap,
) -> impl axum::response::IntoResponse {
    let (start, end) = headers[header::RANGE]
        .to_str()
        .unwrap()
        .strip_prefix("bytes=")
        .unwrap()
        .split_once('-')
        .unwrap();
    let start: usize = start.parse().unwrap();
    let end = end.parse::<usize>().unwrap() + 1;
    if end > 1 {
        if origin.ready.load(std::sync::atomic::Ordering::SeqCst) {
            origin.missing.lock().unwrap().push((start, end));
        } else if start == RANGE {
            std::future::pending::<()>().await;
        }
    }
    let etag = if origin.changed.load(std::sync::atomic::Ordering::SeqCst) {
        "\"changed\""
    } else {
        "\"original\""
    };
    (
        StatusCode::PARTIAL_CONTENT,
        [
            (
                header::CONTENT_RANGE,
                format!("bytes {start}-{}/{SIZE}", end - 1),
            ),
            (header::ETAG, etag.into()),
        ],
        contents(start, end),
    )
}

async fn until(test: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(12), async {
        while !test() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn paired_computer_fetches_only_the_gap_and_leaves_the_phone_paused() {
    let dir = tempfile::tempdir().unwrap();
    let phone = Engine::open(dir.path().join("phone")).unwrap();
    let destination = dir.path().join("files");
    std::fs::create_dir(&destination).unwrap();
    let computer =
        Engine::open_organized(dir.path().join("computer"), &destination, false, None).unwrap();
    computer.set_queue_held(true).unwrap();
    let host = Host::start(
        computer.clone(),
        HostConfig {
            bind: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            state_directory: dir.path().join("receiver"),
            destination: destination.clone(),
            device_name: "Computer".into(),
            reserve_bytes: 0,
        },
    )
    .await
    .unwrap();
    let peer = pair(host.invite(false).unwrap(), "Phone".into())
        .await
        .unwrap();
    let origin = Origin::default();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let url = format!("http://{}/original.zip", listener.local_addr().unwrap());
    let server = Router::new()
        .route("/original.zip", get(ranges))
        .with_state(origin.clone());
    let fixture = tokio::spawn(async move {
        axum::serve(listener, server).await.unwrap();
    });
    let item = phone
        .add(AddRequest {
            url,
            file_name: None,
            connections: Some(3),
            directory: dir.path().to_str().unwrap().to_owned(),
        })
        .await
        .unwrap();
    let snapshot = || phone.download(&item.id).unwrap();
    until(|| snapshot().bytes_written == (2 * RANGE) as u64).await;
    phone.pause(&item.id).unwrap();
    until(|| snapshot().state == DownloadState::Paused).await;
    let before = snapshot();
    let outgoing = phone.export_handoff(&item.id).await.unwrap();
    assert!(phone.resume(&item.id).is_err());
    drop(outgoing);

    // Reject changed source data, restrictions and interrupted payloads
    // without registering a download or leaving an upload on disk.
    origin
        .ready
        .store(true, std::sync::atomic::Ordering::SeqCst);
    origin
        .changed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(peer.send_handoff(&phone, &item.id).await.is_err());
    origin
        .changed
        .store(false, std::sync::atomic::Ordering::SeqCst);
    computer
        .set_transfer_policy(TransferPolicy {
            wifi_only: true,
            ..Default::default()
        })
        .unwrap();
    assert!(peer.send_handoff(&phone, &item.id).await.is_err());
    computer.set_transfer_policy(Default::default()).unwrap();
    let mut partial = phone.export_handoff(&item.id).await.unwrap();
    let header = partial.next_chunk().await.unwrap().unwrap();
    assert!(computer
        .receive_handoff(&header[..], None, &destination, 0, &peer.peer_id)
        .await
        .is_err());
    drop(partial);
    assert!(computer.list().is_empty());
    assert_eq!(std::fs::read_dir(&destination).unwrap().count(), 0);

    let remote = peer.send_handoff(&phone, &item.id).await.unwrap();
    assert_eq!(remote.bytes_written, before.bytes_written);
    assert_eq!(
        computer.download(&remote.id).unwrap().segments,
        before.segments
    );
    // The receiver may already have committed when the connection carrying
    // its answer drops. A retry must not depend on a still-live source.
    origin
        .changed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let retry = peer
        .send_handoff(&phone, &item.id)
        .await
        .expect("an acknowledged upload must not re-probe a changed URL");
    assert_eq!(remote.id, retry.id);
    origin
        .changed
        .store(false, std::sync::atomic::Ordering::SeqCst);
    // Even if that first reservation consumed the last space, no second
    // reservation or duplicate body should be needed.
    let replay = computer
        .receive_handoff(&header[..], None, &destination, u64::MAX, &peer.peer_id)
        .await
        .expect("committed retries must require only metadata");
    assert_eq!(remote.id, replay.id);
    let metadata = &header[4..];
    assert!(computer
        .handoff_status(metadata, None, "different")
        .unwrap()
        .is_none());
    let original: serde_json::Value = serde_json::from_slice(metadata).unwrap();
    let mut conflicting = original.clone();
    conflicting["name"] = "other.zip".into();
    assert!(matches!(
        computer.handoff_status(
            &serde_json::to_vec(&conflicting).unwrap(),
            None,
            &peer.peer_id
        ),
        Err(bododownload_engine::Error::RemoteRequestConflict)
    ));
    let mut other_file = original.clone();
    other_file["entity"][0] = (original["entity"][0].as_u64().unwrap() ^ 1).into();
    let other_file = serde_json::to_vec(&other_file).unwrap();
    assert!(matches!(
        computer.handoff_status(&other_file, None, &peer.peer_id),
        Err(bododownload_engine::Error::RemoteRequestConflict)
    ));
    let mut malformed = original;
    malformed["segments"][0]["written"] = u64::MAX.into();
    assert!(matches!(
        computer.handoff_status(
            &serde_json::to_vec(&malformed).unwrap(),
            None,
            &peer.peer_id
        ),
        Err(bododownload_engine::Error::InvalidStage)
    ));
    assert!(computer
        .receive_handoff(&header[..], None, &destination, u64::MAX, "different")
        .await
        .is_err());
    assert_eq!(computer.list().len(), 1);
    computer.set_queue_held(false).unwrap();
    until(|| computer.download(&remote.id).unwrap().state == DownloadState::Completed).await;
    assert_eq!(*origin.missing.lock().unwrap(), [(RANGE, 2 * RANGE)]);
    assert_eq!(snapshot().state, DownloadState::Paused);
    assert_eq!(snapshot().segments, before.segments);
    let path = computer.completed_file(&remote.id).unwrap();
    assert_eq!(
        path.parent().unwrap(),
        destination.canonicalize().unwrap().join("Compressed")
    );
    assert!(std::fs::read(path).unwrap() == contents(0, SIZE));
    fixture.abort();
    let after_completion = peer.send_handoff(&phone, &item.id).await.unwrap();
    assert_eq!(after_completion.id, remote.id);
    assert_eq!(after_completion.state, DownloadState::Completed);
    assert_eq!(computer.list().len(), 1);
    host.stop().await.unwrap();
    drop(computer);

    // The computer can finish from a newly signed address. The phone still gets its receipt.
    let journal = dir.path().join("computer/queue.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&journal).unwrap()).unwrap();
    saved["downloads"][0]["validator"]["resource"] = "https://example.com/signed".into();
    std::fs::write(&journal, serde_json::to_vec(&saved).unwrap()).unwrap();
    let computer =
        Engine::open_organized(dir.path().join("computer"), &destination, false, None).unwrap();
    let receipt = computer
        .handoff_status(metadata, None, &peer.peer_id)
        .unwrap();
    assert_eq!(receipt.unwrap().id, remote.id);
    assert!(computer
        .handoff_status(&other_file, None, &peer.peer_id)
        .is_err());
}

/// A host that redirects every request to a newly signed address.
async fn signed(State(count): State<Arc<AtomicUsize>>) -> axum::response::Redirect {
    let signature = count.fetch_add(1, Ordering::SeqCst);
    axum::response::Redirect::temporary(&format!("/files/original.zip?signature={signature}"))
}

#[tokio::test]
async fn a_link_signed_again_for_every_request_continues_on_the_other_device() {
    let dir = tempfile::tempdir().unwrap();
    let phone = Engine::open(dir.path().join("phone")).unwrap();
    let destination = dir.path().join("files");
    std::fs::create_dir(&destination).unwrap();
    let open = || Engine::open_organized(dir.path().join("computer"), &destination, false, None);
    let computer = open().unwrap();
    computer.set_queue_held(true).unwrap();
    let host = Host::start(
        computer.clone(),
        HostConfig {
            bind: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            state_directory: dir.path().join("receiver"),
            destination: destination.clone(),
            device_name: "Computer".into(),
            reserve_bytes: 0,
        },
    )
    .await
    .unwrap();
    let peer = pair(host.invite(false).unwrap(), "Phone".into())
        .await
        .unwrap();
    let origin = Origin::default();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let url = format!("http://{}/download", listener.local_addr().unwrap());
    let server = Router::new()
        .route("/files/original.zip", get(ranges))
        .with_state(origin.clone())
        .merge(
            Router::new()
                .route("/download", get(signed))
                .with_state(Arc::new(AtomicUsize::new(0))),
        );
    let fixture = tokio::spawn(async move {
        axum::serve(listener, server).await.unwrap();
    });
    let item = phone
        .add(AddRequest {
            url,
            file_name: None,
            connections: Some(3),
            directory: dir.path().to_str().unwrap().to_owned(),
        })
        .await
        .unwrap();
    let snapshot = || phone.download(&item.id).unwrap();
    until(|| snapshot().bytes_written == (2 * RANGE) as u64).await;
    phone.pause(&item.id).unwrap();
    until(|| snapshot().state == DownloadState::Paused).await;
    until(|| phone.transfer_activity(&item.id).unwrap().can_handoff).await;
    origin.ready.store(true, Ordering::SeqCst);

    let mut outgoing = phone.export_handoff(&item.id).await.unwrap();
    let id = outgoing.file_id().unwrap().to_owned();
    assert_eq!(id.len(), 64);
    let mut body = Vec::new();
    while let Some(chunk) = outgoing.next_chunk().await.unwrap() {
        body.extend_from_slice(&chunk);
    }
    drop(outgoing);
    let metadata = &body[4..4 + u32::from_be_bytes(body[..4].try_into().unwrap()) as usize];
    // Without the ID, as from an older app, or with another file's, the address must be exact.
    let other = "0".repeat(64);
    for id in [None, Some(other.as_str())] {
        assert!(matches!(
            computer
                .receive_handoff(&body[..], id, &destination, 0, &peer.peer_id)
                .await,
            Err(bododownload_engine::Error::ReplacementMismatch)
        ));
    }
    // The ID covers the entity tag, so a changed file is still refused.
    origin.changed.store(true, Ordering::SeqCst);
    assert!(peer.send_handoff(&phone, &item.id).await.is_err());
    origin.changed.store(false, Ordering::SeqCst);
    assert!(computer.list().is_empty());
    assert_eq!(std::fs::read_dir(&destination).unwrap().count(), 0);

    let remote = peer.send_handoff(&phone, &item.id).await.unwrap();
    assert_eq!(remote.bytes_written, snapshot().bytes_written);
    // A lost reply still gets its receipt, though the two addresses never matched.
    let status = |id| computer.handoff_status(metadata, id, &peer.peer_id);
    assert_eq!(status(Some(&id)).unwrap().unwrap().id, remote.id);
    assert_eq!(
        peer.send_handoff(&phone, &item.id).await.unwrap().id,
        remote.id
    );
    assert_eq!(computer.list().len(), 1);
    computer.set_queue_held(false).unwrap();
    until(|| computer.download(&remote.id).unwrap().state == DownloadState::Completed).await;
    assert_eq!(*origin.missing.lock().unwrap(), [(RANGE, 2 * RANGE)]);
    assert!(
        std::fs::read(computer.completed_file(&remote.id).unwrap()).unwrap() == contents(0, SIZE)
    );
    fixture.abort();
    host.stop().await.unwrap();
}
