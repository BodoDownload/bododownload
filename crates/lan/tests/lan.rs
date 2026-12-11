#![cfg(feature = "host")]

use axum::{routing::get, Router};
use bododownload_engine::{DownloadState, Engine};
use bododownload_lan::{
    find_local_copy, pair, save_peer_copy, Client, CopyQuery, Host, HostConfig, LanError,
    RemoteRequest,
};
use sha2::{Digest, Sha256};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;
use tempfile::TempDir;
use tokio::net::TcpListener;

const BODY: &[u8] = &[b'a'; 2 * 256 * 1024 + 123];

fn remote_error(error: LanError, expected: &str) {
    assert_eq!(error.api_error().code, expected, "{error}");
}

#[tokio::test]
async fn pair_send_check_space_and_reuse_only_allowed_verified_copies() {
    let scratch = TempDir::new().unwrap();
    let destination = scratch.path().join("host-files");
    let received = scratch.path().join("received");
    std::fs::create_dir(&destination).unwrap();
    std::fs::create_dir(&received).unwrap();
    let engine = Engine::open(scratch.path().join("queue")).unwrap();
    let host = Host::start(
        engine.clone(),
        HostConfig {
            bind: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            destination: destination.clone(),
            state_directory: scratch.path().join("host-state"),
            reserve_bytes: 8 * 1024 * 1024,
            device_name: "Test PC".into(),
        },
    )
    .await
    .unwrap();
    let fixture = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let url = format!("http://{}/fixture.bin", fixture.local_addr().unwrap());
    let fixture = tokio::spawn(async move {
        axum::serve(
            fixture,
            Router::new().route("/fixture.bin", get(|| async { BODY })),
        )
        .await
        .unwrap();
    });

    let sender = pair(host.invite(false).unwrap(), "Phone".into())
        .await
        .unwrap();
    assert_eq!(sender.device_name, "Test PC");
    let sender = Client::new(&sender).unwrap();
    let space = sender.status().await.unwrap();
    assert!(space.available_bytes < space.free_bytes);
    let size_bytes = sender.probe_size(&url).await.unwrap().unwrap();
    assert_eq!(size_bytes, BODY.len() as u64);
    assert!(engine.list().is_empty());

    let request = RemoteRequest {
        request_id: "send-fixture".into(),
        url: url.clone(),
        file_name: Some("fixture.bin".into()),
        size_bytes,
    };
    let no_space = sender
        .submit(RemoteRequest {
            request_id: "too-large".into(),
            size_bytes: space.available_bytes + 1024 * 1024,
            ..request.clone()
        })
        .await
        .unwrap_err();
    remote_error(no_space, "insufficient_space");
    assert!(engine.list().is_empty());
    let download = sender.submit(request.clone()).await.unwrap();
    assert_eq!(download.id, sender.submit(request).await.unwrap().id);
    tokio::time::timeout(Duration::from_secs(6), async {
        loop {
            let item = sender.download(&download.id).await.unwrap();
            assert_ne!(item.state, DownloadState::Failed, "{:?}", item.error);
            if item.state == DownloadState::Completed {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        std::fs::read(destination.join("fixture.bin")).unwrap(),
        BODY
    );

    let query = CopyQuery {
        sha256: format!("{:x}", Sha256::digest(BODY)),
        size_bytes,
    };
    remote_error(
        sender.find_copy(query.clone()).await.unwrap_err(),
        "forbidden",
    );
    let peer = pair(host.invite(true).unwrap(), "Laptop".into())
        .await
        .unwrap();
    let paired_client = Client::new(&peer).unwrap();
    remote_error(
        paired_client.download(&download.id).await.unwrap_err(),
        "not_found",
    );

    // A real file outside download history must remain invisible, even with an exact digest.
    let unrelated = vec![b'z'; BODY.len()];
    std::fs::write(destination.join("unrelated.bin"), &unrelated).unwrap();
    let unrelated = CopyQuery {
        sha256: format!("{:x}", Sha256::digest(unrelated)),
        size_bytes,
    };
    assert!(paired_client.find_copy(unrelated).await.unwrap().is_none());
    assert_eq!(
        find_local_copy(&engine, query.clone())
            .await
            .unwrap()
            .unwrap()
            .id,
        download.id
    );

    let copy = paired_client
        .find_copy(query.clone())
        .await
        .unwrap()
        .unwrap();
    assert_ne!(copy.id, download.id);
    remote_error(sender.open_copy(&copy.id).await.unwrap_err(), "forbidden");
    let saved = save_peer_copy(&paired_client, copy, &received, 0)
        .await
        .unwrap();
    assert_eq!(std::fs::read(&saved.path).unwrap(), BODY);
    assert_eq!(saved.sha256, query.sha256);

    let unexpected = scratch.path().join("unexpected");
    std::fs::create_dir(&unexpected).unwrap();
    let mut copy = paired_client
        .find_copy(query.clone())
        .await
        .unwrap()
        .unwrap();
    copy.sha256 = "0".repeat(64);
    assert!(matches!(
        save_peer_copy(&paired_client, copy, &unexpected, 0).await,
        Err(LanError::CopyMismatch)
    ));
    assert!(std::fs::read_dir(&unexpected).unwrap().next().is_none());

    // Changes between lookup and fetch must never become a successful copy.
    let copy = paired_client.find_copy(query).await.unwrap().unwrap();
    std::fs::write(destination.join("fixture.bin"), b"changed").unwrap();
    assert!(save_peer_copy(&paired_client, copy, &unexpected, 0)
        .await
        .is_err());
    assert!(std::fs::read_dir(&unexpected).unwrap().next().is_none());
    assert!(host.revoke(&peer.peer_id).unwrap());
    remote_error(paired_client.status().await.unwrap_err(), "unauthorized");
    host.stop().await.unwrap();
    fixture.abort();
}
