use app_core::CoreHandle;
use domain::{ConnectionId, ConnectionProfile, ProtocolVersion, Transport};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::oneshot,
    time::timeout,
};

fn profile(port: u16, name: &str) -> ConnectionProfile {
    ConnectionProfile {
        id: ConnectionId::new(),
        name: name.into(),
        protocol: ProtocolVersion::V311,
        client_id: name.into(),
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

async fn connect_packet(stream: &mut TcpStream) {
    assert_eq!(stream.read_u8().await.unwrap(), 0x10);
    let mut len = 0usize;
    let mut multiplier = 1;
    loop {
        let byte = stream.read_u8().await.unwrap();
        len += usize::from(byte & 127) * multiplier;
        if byte & 128 == 0 {
            break;
        }
        multiplier *= 128;
        assert!(multiplier <= 128 * 128 * 128);
    }
    let mut body = vec![0; len];
    stream.read_exact(&mut body).await.unwrap();
    stream.write_all(&[0x20, 2, 0, 0]).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disconnect_after_incoming_burst_then_connect_another_profile() {
    timeout(Duration::from_secs(20), async {
        let old = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let new = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let old_profile = profile(old.local_addr().unwrap().port(), "old");
        let new_profile = profile(new.local_addr().unwrap().port(), "new");
        let (burst_drained, ready_to_disconnect) = oneshot::channel();
        let (new_connected, new_ready) = oneshot::channel();
        let old_broker = tokio::spawn(async move {
            let (mut stream, _) = old.accept().await.unwrap();
            connect_packet(&mut stream).await;
            let mut packet = vec![0x30, 0x83, 0x08, 0, 1, b't'];
            packet.extend_from_slice(&[b'x'; 1024]);
            for _ in 0..5_000 {
                stream.write_all(&packet).await.unwrap();
            }
            stream
                .write_all(&[0x32, 6, 0, 1, b't', 0, 1, b'x'])
                .await
                .unwrap();
            let mut puback = [0; 4];
            stream.read_exact(&mut puback).await.unwrap();
            assert_eq!(puback, [0x40, 2, 0, 1]);
            burst_drained.send(()).unwrap();

            let mut disconnect = [0; 2];
            stream.read_exact(&mut disconnect).await.unwrap();
            assert_eq!(disconnect, [0xe0, 0]);
            match stream.read_u8().await {
                Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                    ) => {}
                other => panic!("expected EOF or reset after DISCONNECT, got {other:?}"),
            }
            assert!(
                timeout(Duration::from_millis(500), old.accept())
                    .await
                    .is_err()
            );
        });
        let new_broker = tokio::spawn(async move {
            let (mut stream, _) = new.accept().await.unwrap();
            connect_packet(&mut stream).await;
            new_connected.send(()).unwrap();
            assert_eq!(stream.read_u8().await.unwrap(), 0xe0);
        });
        let path =
            std::env::temp_dir().join(format!("mqtt-disconnect-load-{}", uuid::Uuid::new_v4()));
        let core = CoreHandle::open(path.clone()).unwrap();
        core.upsert_profile_with_password(old_profile.clone(), None)
            .await
            .unwrap();
        core.upsert_profile_with_password(new_profile.clone(), None)
            .await
            .unwrap();
        core.connect(old_profile.id).await.unwrap();
        ready_to_disconnect.await.unwrap();
        core.disconnect(old_profile.id).await.unwrap();
        core.connect(new_profile.id).await.unwrap();
        new_ready.await.unwrap();
        old_broker.await.unwrap();
        core.disconnect(new_profile.id).await.unwrap();
        new_broker.await.unwrap();
        core.shutdown().await.unwrap();
        std::fs::remove_dir_all(path).unwrap();
    })
    .await
    .unwrap();
}
