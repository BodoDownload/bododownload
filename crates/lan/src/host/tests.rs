use std::fs;

use super::store::{open_store, save_store, StoredPeer, TlsIdentity};
use super::*;
use crate::{pair as pair_device, Client, PairedDevice};

#[tokio::test]
async fn discovery_recovers_when_the_udp_port_was_busy_at_startup() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path().join("queue")).unwrap();
    let reserved = tokio::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let port = reserved.local_addr().unwrap().port();
    let host = Host::start(
        engine,
        HostConfig {
            bind: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port),
            destination: dir.path().to_owned(),
            state_directory: dir.path().join("lan"),
            reserve_bytes: 0,
            device_name: "Test host".into(),
        },
    )
    .await
    .unwrap();
    let paired = pair_device(host.invite(false).unwrap(), "Phone".into())
        .await
        .unwrap();
    drop(reserved);
    let (_, _, status) = paired
        .rediscover()
        .await
        .expect("a temporary UDP bind failure must not disable discovery for the session");
    assert_eq!(status.device_name, "Test host");
    host.stop().await.unwrap();
}

#[tokio::test]
async fn a_closed_socket_is_noticed_while_the_server_still_runs() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = Host::start(
        Engine::open(dir.path().join("queue")).unwrap(),
        HostConfig {
            bind: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            destination: dir.path().to_owned(),
            state_directory: dir.path().join("lan"),
            reserve_bytes: 0,
            device_name: "Test host".into(),
        },
    )
    .await
    .unwrap();
    assert!(host.is_listening().await);
    // Point at a closed port to stand in for a socket the system took away.
    let closed = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    host.address.set_port(closed.local_addr().unwrap().port());
    drop(closed);
    assert!(!host.is_listening().await);
    assert!(!host.task.is_finished());
    host.stop().await.unwrap();
}

#[tokio::test]
async fn previous_ip_remains_pinned_on_discovery_and_new_invites() {
    let directory = tempfile::tempdir().unwrap();
    let engine = Engine::open(directory.path().join("queue")).unwrap();
    let state_directory = directory.path().join("lan");
    // Simulate DHCP without requiring a second OS network interface.
    let old_ip = Ipv4Addr::new(127, 0, 0, 2);
    let old_identity = {
        let (path, mut store, _lock) = open_store(&state_directory, old_ip).unwrap();
        store.peers.push(StoredPeer {
            peer: crate::PairedPeer {
                peer_id: "existing".into(),
                device_name: "Laptop".into(),
                allow_copy: false,
            },
            token_digest: [0; 32],
        });
        save_store(&path, &store).unwrap();
        store.identity
    };
    let host = Host::start(
        engine,
        HostConfig {
            bind: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            destination: directory.path().to_owned(),
            state_directory,
            reserve_bytes: 0,
            device_name: "Test host".into(),
        },
    )
    .await
    .unwrap();
    let invite = host.invite(false).unwrap();
    assert_eq!(invite.certificate, old_identity.certificate);
    assert_eq!(invite.certificate_ip, Some(old_ip));
    assert!(host.revoke("existing").unwrap());
    let mut old = pair_device(invite, "Paired phone".into()).await.unwrap();
    old.address.set_ip(old_ip);
    old.certificate_ip = None;
    let (found, _, status) = old.rediscover().await.unwrap();
    assert_eq!(status.device_name, "Test host");
    assert_eq!(found.address, host.local_addr());
    assert_eq!(found.peer_id, old.peer_id);
    assert_eq!(found.token, old.token);
    assert_eq!(found.certificate, old.certificate);
    assert_eq!(found.certificate_ip, Some(old_ip));
    let saved: PairedDevice = serde_json::from_slice(&serde_json::to_vec(&found).unwrap()).unwrap();
    Client::new(&saved).unwrap().status().await.unwrap();
    // A matching datagram cannot authorize a substituted certificate.
    old.certificate = TlsIdentity::generate(old_ip).unwrap().certificate;
    assert!(old.rediscover().await.is_err());
    let mut stale = saved.clone();
    stale.address.set_ip(old_ip);
    stale.certificate_ip = None;
    // Pasting a code without the optional original-IP suffix must not
    // discard the certificate name already authenticated by this pairing.
    let mut renewal = host.invite(false).unwrap();
    renewal.certificate_ip = None;
    let renewed = crate::pair_with_return(renewal, "Phone".into(), None, Some(&stale))
        .await
        .unwrap();
    assert_eq!(renewed.peer_id, saved.peer_id);
    Client::new(&renewed)
        .unwrap()
        .status()
        .await
        .expect("new credentials must still use the verified certificate name");
    assert_eq!(host.peers().unwrap().len(), 1);
    assert!(host.revoke(&renewed.peer_id).unwrap());
    assert!(renewed.rediscover().await.is_err());
    host.stop().await.unwrap();
}

#[test]
fn a_new_address_gets_its_own_certificate_until_a_device_has_paired() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("lan");
    let first = Ipv4Addr::new(192, 168, 1, 2);
    let second = Ipv4Addr::new(10, 0, 0, 2);
    let open = |ip| open_store(&directory, ip).unwrap().1.identity;
    let original = open(first);
    assert_eq!(open(first).certificate, original.certificate);
    // Apps up to 0.1.19 check the certificate against the address in the code.
    let moved = open(second);
    assert_eq!(moved.ip, second);
    assert_ne!(moved.certificate, original.certificate);
    assert_eq!(open(second).certificate, moved.certificate);
}

#[tokio::test]
async fn pairing_is_single_use_and_credentials_survive_a_restart_until_revoked() {
    let directory = tempfile::tempdir().unwrap();
    let engine = Engine::open(directory.path().join("queue")).unwrap();
    let config = || HostConfig {
        bind: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
        destination: directory.path().to_owned(),
        state_directory: directory.path().join("lan"),
        reserve_bytes: 0,
        device_name: "Test host".into(),
    };
    let host = Host::start(engine.clone(), config()).await.unwrap();
    let invite = host.invite(false).unwrap();
    let mut first = pair_device(invite.clone(), "First device".into())
        .await
        .unwrap();
    assert_ne!(first.token, invite.token);
    assert_eq!(first.device_name, "Test host");
    assert!(matches!(
        pair_device(invite.clone(), "Reused invite".into()).await,
        Err(LanError::Remote(error)) if error.code == "unauthorized"
    ));
    let mut second = pair_device(host.invite(true).unwrap(), "Other device".into())
        .await
        .unwrap();
    assert_ne!(second.token, first.token);
    let peers = host.peers().unwrap();
    assert_eq!(peers[0].device_name, "First device");
    assert!(!peers[0].allow_copy);
    assert!(peers[1].allow_copy);
    let persisted = fs::read_to_string(config().state_directory.join("host.json")).unwrap();
    assert!(!persisted.contains(&first.token));
    assert!(!persisted.contains(&second.token));
    assert!(!persisted.contains(&invite.token));

    host.stop().await.unwrap();
    let restarted = Host::start(engine, config()).await.unwrap();
    assert_eq!(
        restarted.invite(false).unwrap().certificate,
        invite.certificate
    );
    first.address = restarted.local_addr();
    second.address = restarted.local_addr();
    let first_client = Client::new(&first).unwrap();
    assert_eq!(
        first_client.status().await.unwrap().device_name,
        "Test host"
    );
    assert!(restarted.revoke(&first.peer_id).unwrap());
    assert!(matches!(
        first_client.status().await,
        Err(LanError::Remote(error)) if error.code == "unauthorized"
    ));
    assert!(Client::new(&second).unwrap().status().await.is_ok());
    assert!(!restarted.revoke(&first.peer_id).unwrap());
    restarted.stop().await.unwrap();
}
