use domain::{
    ConnectionId, ConnectionProfile, ProtocolVersion, QoS, Subscription, TopicFilter, TopicName,
    Transport,
};
use session_manager::{
    JournalSubscription, Limits, SecretConnectOptions, SessionManager, State, SubscriptionJournal,
    SubscriptionJournalError,
};
use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::timeout,
};

async fn packet(stream: &mut TcpStream) -> (u8, Vec<u8>) {
    let header = stream.read_u8().await.unwrap();
    let mut length = 0usize;
    let mut multiplier = 1usize;
    loop {
        let b = stream.read_u8().await.unwrap();
        length += usize::from(b & 127) * multiplier;
        if b & 128 == 0 {
            break;
        }
        multiplier *= 128;
        assert!(multiplier <= 128 * 128 * 128);
    }
    let mut data = vec![0; length];
    stream.read_exact(&mut data).await.unwrap();
    (header, data)
}
fn profile(port: u16) -> ConnectionProfile {
    ConnectionProfile {
        id: ConnectionId::new(),
        name: "test".into(),
        protocol: ProtocolVersion::V311,
        client_id: "session-test".into(),
        transport: Transport::Tcp {
            host: "127.0.0.1".into(),
            port,
        },
        username: None,
        password: None,
        proxy: None,
        keep_alive_seconds: 30,
        validate_certificate: true,
        inactive_tls: None,
        clean_start: true,
        session_expiry_seconds: None,
        will: None,
    }
}
fn limits() -> Limits {
    Limits {
        commands: NonZeroUsize::new(4).unwrap(),
        messages: NonZeroUsize::new(1).unwrap(),
        payload_bytes: NonZeroUsize::new(16).unwrap(),
        max_subscriptions: NonZeroUsize::new(4).unwrap(),
        max_payload_bytes: NonZeroUsize::new(8).unwrap(),
        mqtt_requests: NonZeroUsize::new(4).unwrap(),
        max_packet_bytes: NonZeroUsize::new(1024).unwrap(),
        retry_initial: Duration::from_millis(20),
        retry_max: Duration::from_millis(100),
    }
}

#[tokio::test]
async fn reconnect_resubscribes_and_ack_waits_for_acceptance() {
    timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (first_done, mut first_rx) = tokio::sync::mpsc::channel(1);
        let broker = tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                assert_eq!(packet(&mut stream).await.0, 0x10);
                stream.write_all(&[0x20, 2, 0, 0]).await.unwrap();
                let (header, data) = packet(&mut stream).await;
                assert_eq!(header, 0x82);
                stream
                    .write_all(&[0x90, 3, data[0], data[1], 1])
                    .await
                    .unwrap();
                if attempt == 0 {
                    stream
                        .write_all(&[0x32, 6, 0, 1, b't', 0, 7, b'x'])
                        .await
                        .unwrap();
                    assert!(
                        timeout(Duration::from_millis(150), stream.read_u8())
                            .await
                            .is_err()
                    );
                    first_done.send(()).await.unwrap();
                    let (header, data) = packet(&mut stream).await;
                    assert_eq!(header, 0x40);
                    assert_eq!(&data[..2], &[0, 7]);
                } else {
                    // Reconnecting an idle session must not publish any value.
                    assert!(
                        timeout(Duration::from_millis(250), stream.read_u8())
                            .await
                            .is_err()
                    );
                }
            }
        });
        let p = profile(port);
        let id = p.id;
        let mut manager = SessionManager::new(NonZeroUsize::new(1).unwrap());
        let (handle, mut rx) = manager
            .start(
                p,
                SecretConnectOptions::default(),
                limits(),
                vec![Subscription {
                    filter: TopicFilter::new("t").unwrap(),
                    qos: QoS::AtLeastOnce,
                }],
            )
            .unwrap();
        let message = rx.recv().await.unwrap();
        assert_eq!(message.message.payload.as_ref(), b"x");
        first_rx.recv().await.unwrap();
        message.acknowledge().await.unwrap();
        broker.await.unwrap();
        // The mock broker has closed its socket; shutdown may race with backoff.
        let result = manager.stop(id).await;
        assert!(result.is_ok() || matches!(result, Err(session_manager::Error::DisconnectFailed)));
        assert_eq!(handle.status.borrow().state, State::Stopped);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn unknown_resumed_session_is_not_modified_without_ownership_evidence() {
    timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (established, ready) = tokio::sync::oneshot::channel();
        let broker = tokio::spawn(async move {
            let (mut first, _) = listener.accept().await.unwrap();
            assert_eq!(packet(&mut first).await.0, 0x10);
            first.write_all(&[0x20, 2, 0, 0]).await.unwrap();
            let (header, sub) = packet(&mut first).await;
            assert_eq!(header, 0x82);
            assert_eq!(&sub[4..sub.len() - 1], b"old");
            first
                .write_all(&[0x90, 3, sub[0], sub[1], 0])
                .await
                .unwrap();
            established.send(()).unwrap();
            assert_eq!(packet(&mut first).await.0, 0xe0);
            let (mut second, _) = listener.accept().await.unwrap();
            assert_eq!(packet(&mut second).await.0, 0x10);
            second.write_all(&[0x20, 2, 1, 0]).await.unwrap();
            // The desired subscription may be sent, but an unknown broker
            // subscription must not be removed without ownership evidence.
            if let Ok((header, data)) =
                timeout(Duration::from_millis(250), packet(&mut second)).await
            {
                assert_eq!(header, 0x82);
                assert_eq!(&data[4..data.len() - 1], b"new");
            }
            assert_eq!(packet(&mut second).await.0, 0xe0);
        });
        let mut p = profile(port);
        p.clean_start = false;
        let id = p.id;
        let filter = |name: &str| Subscription {
            filter: TopicFilter::new(name).unwrap(),
            qos: QoS::AtMostOnce,
        };
        let mut manager = SessionManager::new(NonZeroUsize::new(1).unwrap());
        let (_handle, _rx) = manager
            .start(
                p.clone(),
                SecretConnectOptions::default(),
                limits(),
                vec![filter("old")],
            )
            .unwrap();
        ready.await.unwrap();
        manager.stop(id).await.unwrap();
        let (mut handle, _rx) = manager
            .start(
                p,
                SecretConnectOptions::default(),
                limits(),
                vec![filter("new")],
            )
            .unwrap();
        while handle.status.borrow().state != State::Connected {
            handle.status.changed().await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(350)).await;
        manager.stop(id).await.unwrap();
        broker.await.unwrap();
    })
    .await
    .unwrap();
}

struct TestJournal {
    entries: Mutex<Option<Vec<JournalSubscription>>>,
    writes: mpsc::Sender<Vec<JournalSubscription>>,
    refuse_writes: bool,
}

impl TestJournal {
    fn new(
        entries: Option<Vec<JournalSubscription>>,
        refuse_writes: bool,
    ) -> (Arc<Self>, mpsc::Receiver<Vec<JournalSubscription>>) {
        let (writes, attempts) = mpsc::channel(4);
        let journal = Self {
            entries: Mutex::new(entries),
            writes,
            refuse_writes,
        };
        (Arc::new(journal), attempts)
    }
}

impl SubscriptionJournal for TestJournal {
    fn load(&self) -> Result<Option<Vec<JournalSubscription>>, SubscriptionJournalError> {
        Ok(self.entries.lock().unwrap().clone())
    }

    fn save(&self, subscriptions: &[JournalSubscription]) -> Result<(), SubscriptionJournalError> {
        let subscriptions = subscriptions.to_vec();
        if !self.refuse_writes {
            *self.entries.lock().unwrap() = Some(subscriptions.clone());
        }
        self.writes
            .try_send(subscriptions)
            .expect("test observes each expected journal write");
        if self.refuse_writes {
            Err(SubscriptionJournalError)
        } else {
            Ok(())
        }
    }
}

async fn resume_persistent_session(listener: &TcpListener) -> TcpStream {
    let (mut stream, _) = listener.accept().await.unwrap();
    assert_eq!(packet(&mut stream).await.0, 0x10);
    stream.write_all(&[0x20, 2, 1, 0]).await.unwrap();
    stream
}

#[tokio::test]
async fn journal_write_refusal_prevents_subscribe_but_allows_publish() {
    timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut profile = profile(listener.local_addr().unwrap().port());
        profile.clean_start = false;
        let id = profile.id;
        let filter = TopicFilter::new("desired/#").unwrap();
        let (journal, mut writes) = TestJournal::new(None, true);
        let mut manager = SessionManager::new(NonZeroUsize::new(1).unwrap());
        let (mut handle, _incoming) = manager
            .start_with_subscription_journal(
                profile,
                SecretConnectOptions::default(),
                limits(),
                vec![Subscription {
                    filter: filter.clone(),
                    qos: QoS::AtLeastOnce,
                }],
                journal.clone(),
            )
            .unwrap();
        let mut stream = resume_persistent_session(&listener).await;

        assert_eq!(
            writes.recv().await.unwrap(),
            [JournalSubscription {
                filter,
                qos: QoS::AtLeastOnce,
                confirmed: false,
            }]
        );
        assert_eq!(
            handle
                .status
                .wait_for(|status| status.subscription_errors > 0)
                .await
                .unwrap()
                .subscription_errors,
            1
        );
        assert_eq!(journal.load().unwrap(), None);
        handle
            .publish(
                TopicName::new("check").unwrap(),
                bytes::Bytes::from_static(b"ok"),
                QoS::AtMostOnce,
                false,
            )
            .await
            .unwrap();
        assert_eq!(
            packet(&mut stream).await,
            (0x30, b"\x00\x05checkok".to_vec()),
            "the next broker packet must be PUBLISH, not SUBSCRIBE"
        );
        let (stopped, disconnect) = tokio::join!(manager.stop(id), packet(&mut stream));
        stopped.unwrap();
        assert_eq!(disconnect, (0xe0, vec![]));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn rejected_suback_restores_the_previous_confirmed_subscription() {
    timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut profile = profile(listener.local_addr().unwrap().port());
        profile.clean_start = false;
        let id = profile.id;
        let previous = JournalSubscription {
            filter: TopicFilter::new("owned/#").unwrap(),
            qos: QoS::AtMostOnce,
            confirmed: true,
        };
        let (journal, mut writes) = TestJournal::new(Some(vec![previous.clone()]), false);
        let mut manager = SessionManager::new(NonZeroUsize::new(1).unwrap());
        let (mut handle, _incoming) = manager
            .start_with_subscription_journal(
                profile,
                SecretConnectOptions::default(),
                limits(),
                vec![Subscription {
                    filter: previous.filter.clone(),
                    qos: QoS::AtLeastOnce,
                }],
                journal.clone(),
            )
            .unwrap();
        let mut stream = resume_persistent_session(&listener).await;

        let (header, subscribe) = packet(&mut stream).await;
        assert_eq!(header, 0x82);
        assert_eq!(&subscribe[2..], b"\x00\x07owned/#\x01");
        let pending = vec![JournalSubscription {
            filter: previous.filter.clone(),
            qos: QoS::AtLeastOnce,
            confirmed: false,
        }];
        assert_eq!(writes.try_recv().unwrap(), pending);
        assert_eq!(journal.load().unwrap(), Some(pending));
        stream
            .write_all(&[0x90, 3, subscribe[0], subscribe[1], 0x80])
            .await
            .unwrap();

        let restored = vec![previous];
        assert_eq!(writes.recv().await.unwrap(), restored);
        assert_eq!(journal.load().unwrap(), Some(restored));
        assert_eq!(
            handle
                .status
                .wait_for(|status| status.subscription_errors > 0)
                .await
                .unwrap()
                .subscription_errors,
            1
        );
        let (stopped, disconnect) = tokio::join!(manager.stop(id), packet(&mut stream));
        stopped.unwrap();
        assert_eq!(disconnect, (0xe0, vec![]));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn mqtt5_resume_without_local_state_stops_retrying() {
    timeout(Duration::from_secs(5), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut profile = profile(listener.local_addr().unwrap().port());
        profile.protocol = ProtocolVersion::V5;
        profile.clean_start = false;
        profile.session_expiry_seconds = Some(60);
        let mut manager = SessionManager::new(NonZeroUsize::new(1).unwrap());
        let (mut handle, _rx) = manager
            .start(profile, SecretConnectOptions::default(), limits(), vec![])
            .unwrap();
        let (mut socket, _) = listener.accept().await.unwrap();
        assert_eq!(packet(&mut socket).await.0, 0x10);
        socket.write_all(&[0x20, 3, 1, 0, 0]).await.unwrap();
        while handle.status.borrow().state != State::Stopped {
            handle.status.changed().await.unwrap();
        }
        assert!(handle.status.borrow().persistent_session_unavailable);
        assert_eq!(handle.status.borrow().connection_attempts, 1);
        assert!(
            timeout(Duration::from_millis(250), listener.accept())
                .await
                .is_err()
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn live_subscription_changes_are_replayed_on_a_new_broker_session() {
    timeout(Duration::from_secs(10), async {
        for protocol in [ProtocolVersion::V311, ProtocolVersion::V5] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let (connected, ready) = tokio::sync::oneshot::channel();
            let (changed, wait_changed) = tokio::sync::oneshot::channel();
            let (replayed, wait_replayed) = tokio::sync::oneshot::channel();
            let broker = tokio::spawn(async move {
                let (mut first, _) = listener.accept().await.unwrap();
                assert_eq!(packet(&mut first).await.0, 0x10);
                let connack: &[u8] = match protocol {
                    ProtocolVersion::V311 => &[0x20, 2, 0, 0],
                    ProtocolVersion::V5 => &[0x20, 3, 0, 0, 0],
                };
                first.write_all(connack).await.unwrap();
                connected.send(()).unwrap();
                let (header, sub) = packet(&mut first).await;
                assert_eq!(header, 0x82);
                let pos = if protocol == ProtocolVersion::V5 {
                    5
                } else {
                    4
                };
                assert_eq!(&sub[pos..sub.len() - 1], b"live/new");
                let suback = if protocol == ProtocolVersion::V5 {
                    vec![0x90, 4, sub[0], sub[1], 0, 1]
                } else {
                    vec![0x90, 3, sub[0], sub[1], 1]
                };
                first.write_all(&suback).await.unwrap();
                wait_changed.await.unwrap();
                drop(first);
                let (mut second, _) = listener.accept().await.unwrap();
                assert_eq!(packet(&mut second).await.0, 0x10);
                second.write_all(connack).await.unwrap();
                let (header, sub) = packet(&mut second).await;
                assert_eq!(header, 0x82);
                assert_eq!(&sub[pos..sub.len() - 1], b"live/new");
                let suback = if protocol == ProtocolVersion::V5 {
                    vec![0x90, 4, sub[0], sub[1], 0, 1]
                } else {
                    vec![0x90, 3, sub[0], sub[1], 1]
                };
                second.write_all(&suback).await.unwrap();
                replayed.send(()).unwrap();
                assert_eq!(packet(&mut second).await.0, 0xe0);
            });
            let mut p = profile(port);
            p.protocol = protocol;
            let id = p.id;
            let mut manager = SessionManager::new(NonZeroUsize::new(1).unwrap());
            let (handle, _rx) = manager
                .start(p, SecretConnectOptions::default(), limits(), vec![])
                .unwrap();
            ready.await.unwrap();
            handle
                .subscribe(Subscription {
                    filter: TopicFilter::new("live/new").unwrap(),
                    qos: QoS::AtLeastOnce,
                })
                .await
                .unwrap();
            changed.send(()).unwrap();
            wait_replayed.await.unwrap();
            manager.stop(id).await.unwrap();
            broker.await.unwrap();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn rejected_authentication_stops_until_explicit_retry() {
    timeout(Duration::from_secs(10), async {
        for protocol in [ProtocolVersion::V311, ProtocolVersion::V5] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let broker = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                assert_eq!(packet(&mut stream).await.0, 0x10);
                let refusal: &[u8] = match protocol {
                    ProtocolVersion::V311 => &[0x20, 2, 0, 5],
                    ProtocolVersion::V5 => &[0x20, 3, 0, 0x87, 0],
                };
                stream.write_all(refusal).await.unwrap();
                drop(stream);
                assert!(
                    timeout(Duration::from_millis(300), listener.accept())
                        .await
                        .is_err()
                );
                let (mut stream, _) = listener.accept().await.unwrap();
                assert_eq!(packet(&mut stream).await.0, 0x10);
                let connack: &[u8] = match protocol {
                    ProtocolVersion::V311 => &[0x20, 2, 0, 0],
                    ProtocolVersion::V5 => &[0x20, 3, 0, 0, 0],
                };
                stream.write_all(connack).await.unwrap();
                assert_eq!(packet(&mut stream).await.0, 0xe0);
            });
            let mut p = profile(port);
            p.protocol = protocol;
            let id = p.id;
            let mut manager = SessionManager::new(NonZeroUsize::new(1).unwrap());
            let (mut handle, _rx) = manager
                .start(p.clone(), SecretConnectOptions::default(), limits(), vec![])
                .unwrap();
            loop {
                handle.status.changed().await.unwrap();
                let state = handle.status.borrow().state;
                assert_ne!(
                    state,
                    State::Connected,
                    "a rejected CONNACK cannot establish a session"
                );
                if state == State::Stopped {
                    break;
                }
            }
            assert!(handle.status.borrow().authentication_rejected);
            tokio::time::sleep(Duration::from_millis(350)).await;
            let (mut retry, _rx) = manager
                .start(p, SecretConnectOptions::default(), limits(), vec![])
                .unwrap();
            while retry.status.borrow().state != State::Connected {
                retry.status.changed().await.unwrap();
            }
            assert!(!retry.status.borrow().authentication_rejected);
            manager.stop(id).await.unwrap();
            broker.await.unwrap();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn temporary_server_refusal_still_retries() {
    timeout(Duration::from_secs(10), async {
        for protocol in [ProtocolVersion::V311, ProtocolVersion::V5] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let broker = tokio::spawn(async move {
                let (mut first, _) = listener.accept().await.unwrap();
                assert_eq!(packet(&mut first).await.0, 0x10);
                let unavailable: &[u8] = match protocol {
                    ProtocolVersion::V311 => &[0x20, 2, 0, 3],
                    ProtocolVersion::V5 => &[0x20, 3, 0, 0x88, 0],
                };
                first.write_all(unavailable).await.unwrap();
                drop(first);
                let (mut second, _) = listener.accept().await.unwrap();
                assert_eq!(packet(&mut second).await.0, 0x10);
                let success: &[u8] = match protocol {
                    ProtocolVersion::V311 => &[0x20, 2, 0, 0],
                    ProtocolVersion::V5 => &[0x20, 3, 0, 0, 0],
                };
                second.write_all(success).await.unwrap();
                assert_eq!(packet(&mut second).await.0, 0xe0);
            });
            let mut p = profile(port);
            p.protocol = protocol;
            let id = p.id;
            let mut manager = SessionManager::new(NonZeroUsize::new(1).unwrap());
            let (mut handle, _rx) = manager
                .start(p, SecretConnectOptions::default(), limits(), vec![])
                .unwrap();
            while handle.status.borrow().state != State::Connected {
                handle.status.changed().await.unwrap();
            }
            assert!(!handle.status.borrow().authentication_rejected);
            assert!(handle.status.borrow().connection_attempts >= 2);
            manager.stop(id).await.unwrap();
            broker.await.unwrap();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn payload_budget_overflow_is_visible_and_unacknowledged() {
    timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let broker = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            packet(&mut stream).await;
            stream.write_all(&[0x20, 2, 0, 0]).await.unwrap();
            // Payload exceeds the configured per-message bound; no PUBACK should be sent.
            stream
                .write_all(&[0x32, 14, 0, 1, b't', 0, 9, 0, 1, 2, 3, 4, 5, 6, 7, 8])
                .await
                .unwrap();
            let _ = timeout(Duration::from_secs(2), stream.read_u8()).await;
        });
        let p = profile(port);
        let id = p.id;
        let mut manager = SessionManager::new(NonZeroUsize::new(1).unwrap());
        let (mut handle, mut rx) = manager
            .start(p, SecretConnectOptions::default(), limits(), vec![])
            .unwrap();
        loop {
            if handle.status.borrow().oversized > 0 {
                break;
            }
            handle.status.changed().await.unwrap();
        }
        assert!(rx.try_recv().is_err());
        assert_eq!(handle.status.borrow().unacknowledged_rejected, 1);
        manager.stop(id).await.unwrap();
        broker.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn subscription_rejections_are_counted_even_with_one_control_slot() {
    timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut profile = profile(listener.local_addr().unwrap().port());
        profile.protocol = ProtocolVersion::V5;
        let id = profile.id;
        let broker = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            assert_eq!(packet(&mut stream).await.0, 0x10);
            stream.write_all(&[0x20, 3, 0, 0, 0]).await.unwrap();
            let mut replies = Vec::new();
            for reason in [0, 0x87, 0x87] {
                let (header, body) = packet(&mut stream).await;
                assert_eq!(header, 0x82);
                replies.extend([0x90, 4, body[0], body[1], 0, reason]);
            }
            stream.write_all(&replies).await.unwrap();
            let (header, body) = packet(&mut stream).await;
            assert_eq!(header, 0xa2);
            stream
                .write_all(&[0xb0, 4, body[0], body[1], 0, 0x87])
                .await
                .unwrap();
            assert_eq!(packet(&mut stream).await.0, 0xe0);
        });
        let mut manager = SessionManager::new(NonZeroUsize::MIN);
        let subscriptions = ["a", "b", "c"].map(|name| Subscription {
            filter: TopicFilter::new(name).unwrap(),
            qos: QoS::AtMostOnce,
        });
        let (mut handle, _messages) = manager
            .start(
                profile,
                SecretConnectOptions::default(),
                Limits {
                    commands: NonZeroUsize::MIN,
                    ..limits()
                },
                subscriptions.to_vec(),
            )
            .unwrap();
        handle
            .status
            .wait_for(|status| status.subscription_errors == 2)
            .await
            .unwrap();
        handle
            .unsubscribe(TopicFilter::new("a").unwrap())
            .await
            .unwrap();
        handle
            .status
            .wait_for(|status| status.subscription_errors == 3)
            .await
            .unwrap();
        manager.stop(id).await.unwrap();
        broker.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn mqtt5_properties_reach_session_consumer() {
    timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (done, done_rx) = tokio::sync::oneshot::channel::<()>();
        let broker = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            packet(&mut stream).await;
            stream.write_all(&[0x20, 3, 0, 0, 0]).await.unwrap();
            stream
                .write_all(&[
                    0x30, 12, 0, 1, b't', 7, 3, 0, 4, b'j', b's', b'o', b'n', b'y',
                ])
                .await
                .unwrap();
            let _ = done_rx.await;
            // Keep the mock connection alive until the client sends DISCONNECT.
            assert_eq!(packet(&mut stream).await.0, 0xe0);
        });
        let mut p = profile(port);
        p.protocol = ProtocolVersion::V5;
        let id = p.id;
        let mut l = limits();
        l.payload_bytes = NonZeroUsize::new(1024).unwrap();
        let mut manager = SessionManager::new(NonZeroUsize::new(1).unwrap());
        let (handle, mut rx) = manager
            .start(p, SecretConnectOptions::default(), l, vec![])
            .unwrap();
        let msg = rx.recv().await.unwrap();
        assert_eq!(
            msg.message
                .properties
                .as_ref()
                .unwrap()
                .content_type
                .as_deref(),
            Some("json")
        );
        assert_eq!(msg.message.payload.as_ref(), b"y");
        assert_eq!(handle.status.borrow().received_messages, 1);
        assert_eq!(handle.status.borrow().received_bytes, 1);
        assert_eq!(handle.status.borrow().reconnects, 0);
        msg.acknowledge().await.unwrap();
        done.send(()).unwrap();
        manager.stop(id).await.unwrap();
        broker.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn profile_will_reaches_connect_and_oversize_is_rejected() {
    timeout(Duration::from_secs(10), async {
        for protocol in [ProtocolVersion::V311, ProtocolVersion::V5] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut p = profile(listener.local_addr().unwrap().port());
            p.protocol = protocol;
            p.will = Some(domain::WillConfig {
                topic: domain::TopicName::new("status").unwrap(),
                payload: "offline".into(),
                qos: QoS::ExactlyOnce,
                retain: true,
            });
            let mut too_large = p.clone();
            too_large.will.as_mut().unwrap().payload = "x".repeat(16 * 1024 + 1);
            let mut manager = SessionManager::new(NonZeroUsize::new(1).unwrap());
            assert!(
                manager
                    .start(too_large, SecretConnectOptions::default(), limits(), vec![])
                    .is_err()
            );
            let id = p.id;
            let (mut handle, _rx) = manager
                .start(p, SecretConnectOptions::default(), limits(), vec![])
                .unwrap();
            let (mut stream, _) = listener.accept().await.unwrap();
            let (header, data) = packet(&mut stream).await;
            assert_eq!(header, 0x10);
            assert_eq!(data[7] & 0x3c, 0x34);
            assert!(data.ends_with(b"\0\x06status\0\x07offline"));
            stream
                .write_all(if protocol == ProtocolVersion::V5 {
                    &[0x20, 3, 0, 0, 0][..]
                } else {
                    &[0x20, 2, 0, 0][..]
                })
                .await
                .unwrap();
            while handle.status.borrow().state != State::Connected {
                handle.status.changed().await.unwrap();
            }
            let stop = tokio::spawn(async move { manager.stop(id).await });
            assert_eq!(packet(&mut stream).await.0, 0xe0);
            stop.await.unwrap().unwrap();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn stop_waits_for_graceful_disconnect_packet() {
    timeout(Duration::from_secs(10), async {
        for protocol in [ProtocolVersion::V311, ProtocolVersion::V5] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut p = profile(listener.local_addr().unwrap().port());
            p.protocol = protocol;
            p.will = Some(domain::WillConfig {
                topic: domain::TopicName::new("status").unwrap(),
                payload: "offline".into(),
                qos: QoS::AtLeastOnce,
                retain: false,
            });
            let id = p.id;
            let mut manager = SessionManager::new(NonZeroUsize::new(1).unwrap());
            let (mut handle, _rx) = manager
                .start(p, SecretConnectOptions::default(), limits(), vec![])
                .unwrap();
            let (mut stream, _) = listener.accept().await.unwrap();
            assert_eq!(packet(&mut stream).await.0, 0x10);
            stream
                .write_all(if protocol == ProtocolVersion::V5 {
                    &[0x20, 3, 0, 0, 0][..]
                } else {
                    &[0x20, 2, 0, 0][..]
                })
                .await
                .unwrap();
            while handle.status.borrow().state != State::Connected {
                handle.status.changed().await.unwrap();
            }
            let stop = tokio::spawn(async move { manager.stop(id).await });
            assert_eq!(packet(&mut stream).await.0, 0xe0);
            stop.await.unwrap().unwrap();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn incoming_occupancy_tracks_queue_and_envelope_lifetime() {
    timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let broker = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            packet(&mut stream).await;
            stream.write_all(&[0x20, 2, 0, 0]).await.unwrap();
            stream
                .write_all(&[0x30, 6, 0, 1, b't', b'a', b'b', b'c'])
                .await
                .unwrap();
            assert_eq!(packet(&mut stream).await.0, 0xe0);
        });
        let p = profile(port);
        let id = p.id;
        let mut manager = SessionManager::new(NonZeroUsize::new(1).unwrap());
        let (mut handle, mut rx) = manager
            .start(p, SecretConnectOptions::default(), limits(), vec![])
            .unwrap();
        while handle.status.borrow().queue_high_water == 0 {
            handle.status.changed().await.unwrap();
        }
        while rx.is_empty() {
            tokio::task::yield_now().await;
        }
        assert_eq!(handle.incoming_queue_capacity(), 1);
        assert_eq!(handle.incoming_occupancy(), (1, 4));
        let envelope = rx.recv().await.unwrap();
        assert_eq!(handle.incoming_occupancy(), (0, 4));
        envelope.acknowledge().await.unwrap();
        assert_eq!(handle.incoming_occupancy(), (0, 0));
        let status = handle.status.borrow().clone();
        assert_eq!(status.queue_high_water, 1);
        assert_eq!(status.inflight_bytes_high_water, 4);
        manager.stop(id).await.unwrap();
        broker.await.unwrap();
    })
    .await
    .unwrap();
}
