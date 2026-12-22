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

    // Replacing the pairing credentials must retire outstanding single-use
    // grants even when the peer ID is retained to track previous downloads.
    let grant = paired_client
        .find_copy(query.clone())
        .await
        .unwrap()
        .unwrap();
    let restricted = bododownload_lan::pair_with_return(
        host.invite(false).unwrap(),
        "Laptop".into(),
        None,
        Some(&peer),
    )
    .await
    .unwrap();
    let renewed = bododownload_lan::pair_with_return(
        host.invite(true).unwrap(),
        "Laptop".into(),
        None,
        Some(&restricted),
    )
    .await
    .unwrap();
    assert_eq!(renewed.peer_id, peer.peer_id);
    let paired_client = Client::new(&renewed).unwrap();
    assert!(
        paired_client.open_copy(&grant.id).await.is_err(),
        "a grant from before permission was revoked must stay invalid"
    );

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

async fn start_device(scratch: &TempDir, name: &str) -> Host {
    let root = scratch.path().join(name);
    let destination = root.join("downloads");
    std::fs::create_dir_all(&destination).unwrap();
    Host::start(
        Engine::open(root.join("queue")).unwrap(),
        HostConfig {
            bind: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            destination,
            state_directory: root.join("lan"),
            reserve_bytes: 0,
            device_name: name.into(),
        },
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn one_code_pairs_independent_queues_and_access_can_be_revoked_in_one_direction() {
    let scratch = TempDir::new().unwrap();
    let pc = start_device(&scratch, "PC").await;
    let phone = start_device(&scratch, "Phone").await;
    let original = pair(pc.invite(false).unwrap(), "Phone".into())
        .await
        .unwrap();
    let (remember, destination) = tokio::sync::oneshot::channel();
    let code = pc
        .invite_with_return(false, move |_, device| {
            remember
                .send(device.unwrap())
                .map_err(|_| LanError::Unavailable)
        })
        .unwrap();
    let back = phone.return_invite(*code.address.ip(), None).unwrap();
    let reverse = back.invite.clone();
    let computer = bododownload_lan::pair_with_return(
        code.clone(),
        "Phone".into(),
        Some(back),
        Some(&original),
    )
    .await
    .unwrap();
    assert_eq!(pc.peers().unwrap().len(), 1);
    assert_eq!(original.peer_id, computer.peer_id);
    let mobile = destination.await.unwrap();
    let to_pc = Client::new(&computer).unwrap();
    let to_phone = Client::new(&mobile).unwrap();
    assert_eq!(mobile.local_peer_id.as_ref(), Some(&computer.peer_id));
    assert_eq!(computer.local_peer_id.as_ref(), Some(&mobile.peer_id));
    for invitation in [code, reverse] {
        let Err(err) = pair(invitation, "Other".into()).await else {
            panic!("invite reused")
        };
        remote_error(err, "unauthorized");
    }
    assert!(!phone.peers().unwrap()[0].allow_copy);
    let fixture = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let url = format!("http://{}/fixture.bin", fixture.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(
            fixture,
            Router::new().route("/fixture.bin", get(|| async { BODY })),
        )
        .await
        .unwrap();
    });
    for (client, name, host) in [(&to_phone, "Phone", &phone), (&to_pc, "PC", &pc)] {
        assert_eq!(client.status().await.unwrap().device_name, name);
        let mut accepted = host.accepted_downloads();
        let size_bytes = client.probe_size(&url).await.unwrap().unwrap();
        let started = client
            .submit(RemoteRequest {
                request_id: "independent-queues".into(),
                url: url.clone(),
                file_name: None,
                size_bytes,
            })
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(6), async {
            accepted.changed().await.unwrap();
            loop {
                let download = client.download(&started.id).await.unwrap();
                assert_ne!(
                    download.state,
                    DownloadState::Failed,
                    "{:?}",
                    download.error
                );
                if download.state == DownloadState::Completed {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            std::fs::read(scratch.path().join(name).join("downloads/fixture.bin")).unwrap(),
            BODY
        );
    }
    assert!(phone.revoke(&mobile.peer_id).unwrap());
    remote_error(to_phone.status().await.unwrap_err(), "unauthorized");
    assert!(to_pc.status().await.is_ok());
    server.abort();
    phone.stop().await.unwrap();
    pc.stop().await.unwrap();
}

#[tokio::test]
async fn pairing_back_from_the_other_side_keeps_the_peer_and_its_downloads() {
    let scratch = TempDir::new().unwrap();
    let pc = start_device(&scratch, "PC").await;
    let phone = start_device(&scratch, "Phone").await;
    let fixture = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let url = format!("http://{}/fixture.bin", fixture.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(
            fixture,
            Router::new().route("/fixture.bin", get(|| async { BODY })),
        )
        .await
        .unwrap();
    });
    // The phone can already send to the PC. Now the PC scans the phone's code.
    let original = pair(pc.invite(true).unwrap(), "Phone".into())
        .await
        .unwrap();
    let sent = Client::new(&original)
        .unwrap()
        .submit(RemoteRequest {
            request_id: "before-the-upgrade".into(),
            url,
            file_name: None,
            size_bytes: BODY.len() as u64,
        })
        .await
        .unwrap();
    let saved = original.clone();
    let (remember, destination) = tokio::sync::oneshot::channel();
    let code = phone
        .invite_with_known_return(
            false,
            move |invite| (invite.certificate == saved.certificate).then_some(saved),
            move |_, device| {
                remember
                    .send(device.unwrap())
                    .map_err(|_| LanError::Unavailable)
            },
        )
        .unwrap();
    let back = pc.return_invite(*code.address.ip(), None).unwrap();
    let mobile = bododownload_lan::pair_with_return(code, "PC".into(), Some(back), None)
        .await
        .unwrap();
    let computer = destination.await.unwrap();

    let peers = pc.peers().unwrap();
    assert_eq!(peers.len(), 1, "the phone must not be listed twice");
    assert_eq!(peers[0].peer_id, original.peer_id);
    assert!(peers[0].allow_copy, "a return code must not change access");
    assert_eq!(computer.peer_id, original.peer_id);
    assert_eq!(mobile.local_peer_id.as_ref(), Some(&original.peer_id));
    let to_pc = Client::new(&computer).unwrap();
    assert_eq!(to_pc.download(&sent.id).await.unwrap().id, sent.id);
    let earlier = Client::new(&original).unwrap();
    remote_error(earlier.status().await.unwrap_err(), "unauthorized");

    // Removing the phone on the PC ends its only access.
    let local_peer = mobile.local_peer_id.unwrap();
    assert!(pc.revoke(&local_peer).unwrap());
    remote_error(to_pc.status().await.unwrap_err(), "unauthorized");
    server.abort();
    phone.stop().await.unwrap();
    pc.stop().await.unwrap();
}

#[tokio::test]
async fn one_way_fallback_and_offline_removal_survive_restart() {
    let scratch = TempDir::new().unwrap();
    let phone = start_device(&scratch, "Phone").await;
    let tablet = start_device(&scratch, "Tablet").await;
    let path = scratch.path().join("Tablet/lan");

    // A one-way receiver ignores the additional invitation.
    let code = tablet.invite(false).unwrap();
    let back = phone.return_invite(Ipv4Addr::LOCALHOST, None).unwrap();
    let first = bododownload_lan::pair_with_return(code, "Phone".into(), Some(back), None)
        .await
        .unwrap();
    assert!(first.local_peer_id.is_none());
    assert!(phone.peers().unwrap().is_empty());
    assert_eq!(
        Client::new(&first)
            .unwrap()
            .status()
            .await
            .unwrap()
            .device_name,
        "Tablet"
    );

    // A declined callback must not break the original grant or create another peer.
    let code = tablet
        .invite_with_return(false, |_, destination| {
            assert!(destination.is_none());
            Ok(())
        })
        .unwrap();
    let back = phone
        .return_invite(Ipv4Addr::new(192, 168, 1, 8), None)
        .unwrap();
    let refreshed =
        bododownload_lan::pair_with_return(code, "Phone".into(), Some(back), Some(&first))
            .await
            .unwrap();
    assert!(refreshed.local_peer_id.is_none());
    assert!(phone.peers().unwrap().is_empty());
    assert_eq!(first.peer_id, refreshed.peer_id);
    assert!(Client::new(&refreshed).unwrap().status().await.is_ok());
    assert!(matches!(
        Host::revoke_saved(&path, &first.peer_id),
        Err(LanError::Conflict)
    ));
    tablet.stop().await.unwrap();
    assert_eq!(Host::saved_peers(&path).unwrap().len(), 1);
    assert!(Host::revoke_saved(&path, &first.peer_id).unwrap());
    assert!(Host::saved_peers(&path).unwrap().is_empty());
    let reopened = start_device(&scratch, "Tablet").await;
    assert!(reopened.peers().unwrap().is_empty());
    reopened.stop().await.unwrap();
    phone.stop().await.unwrap();
}
