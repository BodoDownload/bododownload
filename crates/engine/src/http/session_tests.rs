use super::*;
use crate::AddRequest;
use bytes::Bytes;
use reqwest::Version;
use tokio::io::AsyncReadExt;

const MIB: u64 = 1024 * 1024;

#[test]
fn retire_only_a_consistently_slow_group_of_streams() {
    let mut written = [16 * MIB; 8];
    written[2] = MIB;
    assert_eq!(slow_session(&written, 4), None);
    written[6] = 5 * MIB;
    assert_eq!(slow_session(&written, 4), None);
    written[6] = 2 * MIB;
    assert_eq!(slow_session(&written, 4), Some(2));
    assert_eq!(slow_session(&[0; 8], 4), None);
    assert_eq!(slow_session(&[MIB; 4], 4), None);

    let peers = Peers::new(
        Validator {
            resource: "https://example.com/a".into(),
            etag: "\"v1\"".into(),
            length: 256 * MIB,
        },
        4,
    );
    peers.retired.store(2, Ordering::Relaxed);
    assert_eq!(
        (0..8).map(|i| peers.session(i)).collect::<Vec<_>>(),
        [0, 1, 3, 3, 0, 1, 0, 3]
    );
    peers.retired.store(0, Ordering::Relaxed);
    peers.fallback(&Error::Network);
    assert_eq!(peers.session(0), 0);
    assert_eq!(peers.session(6), 0);
}

#[test]
fn slow_ranges_split_while_enough_of_them_is_left() {
    // A large file has eight ranges and starts with four connections. Two of them slow down.
    let segments = crate::model::segments_for(256 * MIB, 8);
    let split = |left: [u64; 8]| {
        let written = left.map(|left| 32 * MIB - left);
        let parts = crate::model::tail_split_counts(&segments, &written, 8, Split::IdleWorkers);
        parts.iter().any(|&parts| parts > 1)
    };
    let four_left = [16, 16, 0, 0, 0, 0, 32, 32].map(|left| left * MIB);
    assert!(tails_can_split(4, 4, 4) && split(four_left));
    // Once the healthy ranges finish, it is too late.
    let two_left = [11, 11, 0, 0, 0, 0, 0, 0].map(|left| left * MIB);
    assert!(!split(two_left));
    // Ranges that wait for a connection are not slow.
    assert!(!tails_can_split(32, 32, 8));
    assert!(tails_can_split(8, 32, 8));
}

#[test]
fn only_large_unlimited_http2_ranges_use_extra_sessions() {
    assert_eq!(session_count(Version::HTTP_11, 512 * MIB, 64, false), 1);
    assert_eq!(session_count(Version::HTTP_2, 512 * MIB, 64, true), 1);
    assert_eq!(session_count(Version::HTTP_2, 128 * MIB - 1, 8, false), 1);
    assert_eq!(session_count(Version::HTTP_2, 512 * MIB, 1, false), 1);
    if cfg!(any(target_os = "android", target_os = "ios")) {
        assert_eq!(session_count(Version::HTTP_2, 512 * MIB, 8, false), 1);
    } else {
        assert_eq!(session_count(Version::HTTP_2, 128 * MIB, 8, false), 2);
        assert_eq!(session_count(Version::HTTP_2, 512 * MIB, 4, false), 2);
        assert_eq!(session_count(Version::HTTP_2, 256 * MIB, 8, false), 4);
        assert_eq!(session_count(Version::HTTP_2, u64::MAX, 8, false), 4);
        assert_eq!(session_count(Version::HTTP_2, u64::MAX, 64, false), 16);
    }
}

// The test uses prior knowledge over loopback. Production discovers HTTP/2 via TLS.
#[tokio::test]
async fn refused_extra_session_retries_the_same_range_on_the_probe_connection() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = Url::parse(&format!("http://{}/file", listener.local_addr().unwrap())).unwrap();
    let (tx, mut requests) = tokio::sync::mpsc::unbounded_channel();
    let server = tokio::spawn(async move {
        for session in 0..2 {
            let (stream, _) = listener.accept().await.unwrap();
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut conn = h2::server::handshake(stream).await.unwrap();
                while let Some(Ok((request, mut reply))) = conn.accept().await {
                    let headers = request.headers();
                    let range = headers["range"].to_str().unwrap().to_owned();
                    let conditional = headers.contains_key("if-range");
                    if conditional {
                        assert_eq!(headers["if-range"], "\"v1\"");
                    }
                    tx.send((session, range, conditional)).unwrap();
                    if session == 1 {
                        let response = ::http::Response::builder().status(421).body(()).unwrap();
                        reply.send_response(response, true).unwrap();
                        continue;
                    }
                    let (span, data): (_, &'static [u8]) = if conditional {
                        ("bytes 4-7/8", b"efgh")
                    } else {
                        ("bytes 0-0/8", b"a")
                    };
                    let response = ::http::Response::builder()
                        .status(206)
                        .header("content-range", span)
                        .header("etag", "\"v1\"")
                        .header("content-length", data.len())
                        .body(())
                        .unwrap();
                    let mut body = reply.send_response(response, false).unwrap();
                    body.send_data(Bytes::from_static(data), true).unwrap();
                }
            });
        }
    });
    let tmp = tempfile::tempdir().unwrap();
    let mut engine = Engine::open(tmp.path().to_owned()).unwrap();
    Arc::get_mut(&mut engine.inner).unwrap().client = Engine::http_client(true).unwrap();
    let stop = CancellationToken::new();
    let Probe::Ranges(validator, Version::HTTP_2, _) =
        probe(&engine, &url, &stop, false).await.unwrap()
    else {
        panic!("expected a range-capable HTTP/2 resource");
    };
    let peers = Peers::new(validator, 2);
    let path = tmp.path().join("stage");
    let file = File::create(&path).await.unwrap();
    let segment = Segment {
        start: 4,
        end: 8,
        written: 0,
    };
    let mut progress = Progress::new(&engine, "test", Some(1), 0, None);
    tokio::time::timeout(
        Duration::from_secs(5),
        transfer_range(&engine, &segment, &stop, file, &mut progress, &peers),
    )
    .await
    .unwrap()
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(std::fs::read(path).unwrap(), b"\0\0\0\0efgh");
    assert_eq!(peers.session(1), 0);
    assert_eq!(requests.try_recv().unwrap(), (0, "bytes=0-0".into(), false));
    assert_eq!(requests.try_recv().unwrap(), (1, "bytes=4-7".into(), true));
    assert_eq!(requests.try_recv().unwrap(), (0, "bytes=4-7".into(), true));
    assert!(requests.try_recv().is_err());
}

#[tokio::test]
async fn busy_peer_honors_retry_after_without_spending_the_network_retry_budget() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peers = Peers::new(
        Validator {
            resource: format!("http://{}/file", listener.local_addr().unwrap()),
            etag: "\"v1\"".into(),
            length: 8,
        },
        1,
    );
    let _active = Receiving::new(&peers);
    let server = async {
        let mut first = None;
        for i in 0..=RETRIES + 1 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
            }
            if i == 1 {
                assert!(tokio::time::Instant::now() - first.unwrap() >= Duration::from_secs(1));
            }
            if i > RETRIES {
                socket.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 4-7/8\r\nETag: \"v1\"\r\nContent-Length: 4\r\nConnection: close\r\n\r\nefgh").await.unwrap();
                return;
            }
            let delay = u8::from(i == 0);
            let reply = format!("HTTP/1.1 503 Service Unavailable\r\nRetry-After: {delay}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            first.get_or_insert_with(tokio::time::Instant::now);
            socket.write_all(reply.as_bytes()).await.unwrap();
            // A peer finishes before the requested delay has elapsed.
            tokio::time::sleep(Duration::from_millis(50)).await;
            peers.freed.notify_waiters();
        }
    };
    let tmp = tempfile::tempdir().unwrap();
    let engine = Engine::open(tmp.path().to_owned()).unwrap();
    let file = File::create(tmp.path().join("stage")).await.unwrap();
    let segment = Segment {
        start: 4,
        end: 8,
        written: 0,
    };
    let stop = CancellationToken::new();
    let mut progress = Progress::new(&engine, "test", Some(1), 0, None);
    let client = transfer_range(&engine, &segment, &stop, file, &mut progress, &peers);
    tokio::time::timeout(Duration::from_secs(10), async {
        tokio::try_join!(client, async {
            server.await;
            Ok(())
        })
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(progress.written, 4);
}

async fn prepare(engine: &Engine, directory: &Path, length: u64) -> (Record, Control) {
    engine.set_queue_held(true).unwrap();
    let url = "https://example.com/file".to_owned();
    let download = engine
        .add(AddRequest {
            url: url.clone(),
            file_name: Some("file".into()),
            directory: directory.to_string_lossy().into_owned(),
            connections: Some(8),
        })
        .await
        .unwrap();
    let (id, control) = {
        let mut queue = engine.queue();
        queue.settings.queue_held = false;
        queue.claim_waiting().pop().unwrap()
    };
    assert_eq!(download.id, id);
    let validator = Validator {
        resource: url,
        etag: "\"v1\"".into(),
        length,
    };
    let record = engine
        .prepare_transfer(
            &id,
            &control,
            Body::Ranges {
                validator,
                has_stage: false,
            },
            Some(length),
            Default::default(),
        )
        .unwrap();
    (record, control)
}

#[tokio::test]
async fn late_tail_needs_an_idle_session_and_enough_data_left_to_move() {
    let tmp = tempfile::tempdir().unwrap();
    let engine = Engine::open(tmp.path().join("state")).unwrap();
    let (record, _control) = prepare(&engine, tmp.path(), 256 * MIB).await;
    let id = &record.download.id;
    for i in 1..8 {
        engine.report(id, Some(i), 32 * MIB);
    }
    let _stream = ActiveStream::new(&engine, id);
    engine.report(id, Some(0), 28 * MIB);
    assert_eq!(engine.lagging_tail(id, false).unwrap(), None);
    assert_eq!(engine.lagging_tail(id, true).unwrap(), Some(0));
    engine.report(id, Some(0), 3 * MIB);
    assert_eq!(engine.lagging_tail(id, true).unwrap(), None);
}

#[tokio::test]
async fn pause_after_final_flush_keeps_all_offsets_on_reopen() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let engine = Engine::open(state.clone()).unwrap();
    let (record, control) = prepare(&engine, tmp.path(), 8).await;
    let id = record.download.id.clone();
    let path = stage_path(&record);
    std::fs::write(&path, b"abcdefgh").unwrap();
    let file = Arc::new(StdFile::options().write(true).open(path).unwrap());
    engine.report(&id, Some(0), 8);
    let journal = state.join("queue.json");
    let before = std::fs::read(&journal).unwrap();
    sync_ranges(&engine, &id, &file, true).await.unwrap();
    assert_eq!(before, std::fs::read(&journal).unwrap());
    engine.pause(&id).unwrap();
    let result = engine.publish(&id, &control).await;
    assert!(matches!(result, Err(Error::Stopped)));
    engine.finish_run(&id, &control, result);
    drop(engine);
    let reopened = Engine::open(state).unwrap();
    let file = reopened.list().pop().unwrap();
    assert_eq!(file.state, crate::DownloadState::Paused);
    assert_eq!(file.bytes_written, 8);
    assert_eq!(file.segments[0].written, 8);
}

#[tokio::test]
async fn recovered_ranges_keep_the_first_digest_only_for_the_same_generation() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let engine = Engine::open(state.clone()).unwrap();
    let (record, control) = prepare(&engine, root.path(), 3).await;
    let id = &record.download.id;
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "repr-digest",
        "sha-256=:ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=:"
            .parse()
            .unwrap(),
    );
    let checksum = Digests::from_headers(&headers, false).unwrap();
    engine
        .prepare_transfer(
            id,
            &control,
            Body::Ranges {
                validator: record.validator.clone().unwrap(),
                has_stage: false,
            },
            Some(3),
            checksum,
        )
        .unwrap();
    let path = stage_path(&record);
    std::fs::write(&path, b"abc").unwrap();
    engine.checkpoint_ranges(id, vec![2], false).unwrap();
    engine
        .set_conditions(crate::Conditions {
            online: Some(false),
            ..Default::default()
        })
        .unwrap();
    assert!(engine.finish_run(id, &control, Err(Error::Stopped)));
    drop(engine);
    let engine = Engine::open(state).unwrap();
    let (_, control) = {
        let mut queue = engine.queue();
        queue.settings.queue_held = false;
        queue.claim_waiting().pop().unwrap()
    };
    // The resumed response has the same validator but omits the checksum.
    let current = engine
        .prepare_transfer(
            id,
            &control,
            Body::Ranges {
                validator: record.validator.clone().unwrap(),
                has_stage: true,
            },
            Some(3),
            Digests::default(),
        )
        .unwrap();
    assert_eq!(current.download.bytes_written, 2);
    std::fs::write(&path, b"axc").unwrap();
    engine.report(id, Some(0), 1);
    assert!(matches!(
        engine.publish(id, &control).await,
        Err(Error::DigestMismatch)
    ));
    assert!(!root.path().join("file").exists());
    // A genuinely new entity must not inherit offsets or a stale checksum.
    let mut next = record.validator.unwrap();
    next.etag = "\"v2\"".into();
    let current = engine
        .prepare_transfer(
            id,
            &control,
            Body::Ranges {
                validator: next,
                has_stage: true,
            },
            Some(3),
            Digests::default(),
        )
        .unwrap();
    assert_eq!(current.download.bytes_written, 0);
    assert!(current.digests.is_empty());
}

#[tokio::test]
async fn explicit_pause_after_close_checkpoint_cancels_automatic_resume() {
    for stopping in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        let engine = Engine::open(state.clone()).unwrap();
        let (record, control) = prepare(&engine, root.path(), 3).await;
        let id = &record.download.id;
        engine.suspend_dispatch();
        engine.checkpoint_before_exit().unwrap();
        if stopping {
            engine.pause(id).unwrap();
        }
        engine.finish_run(id, &control, Err(Error::Stopped));
        if !stopping {
            engine.pause(id).unwrap();
        }
        drop(engine);
        let engine = Engine::open(state).unwrap();
        assert_eq!(
            engine.download(id).unwrap().state,
            crate::DownloadState::Paused
        );
    }
}
