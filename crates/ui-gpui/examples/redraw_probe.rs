//! Measures full workspace scene construction, not presentation or monitor FPS.
use std::time::{Duration, Instant, SystemTime};

use app_core::{CoreHandle, config::ConfigStore};
use archive_sqlite::repository::{ArchiveRecord, Repository};
use bytes::Bytes;
use domain::{
    ConnectionId, ConnectionProfile, MessageId, MessageMeta, PayloadState, ProtocolVersion, QoS,
    TopicId, TopicName, Transport,
};
use gpui_kit::*;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!("mqtt-redraw-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir)?;
    let id = ConnectionId::new();
    {
        ConfigStore::open(dir.join("config.sqlite"))?.upsert_profile(&ConnectionProfile {
            id,
            name: "Offline redraw probe".into(),
            protocol: ProtocolVersion::V311,
            client_id: "probe".into(),
            transport: Transport::Tcp {
                host: "127.0.0.1".into(),
                port: 1883,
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
        })?;
        let mut archive = Repository::open(dir.join("history.sqlite"))?;
        for batch in 0..5 {
            let mut records = Vec::new();
            for index in batch * 250..(batch + 1) * 250 {
                records.push(ArchiveRecord {
                    topic: TopicName::new(format!("row-{index:04}"))?,
                    payload: Bytes::from_static(b"1"),
                    meta: MessageMeta {
                        id: MessageId::new(),
                        connection_id: id,
                        topic_id: TopicId(1),
                        received_at: SystemTime::UNIX_EPOCH + Duration::from_secs(1),
                        qos: QoS::AtMostOnce,
                        retain: false,
                        duplicate: false,
                        payload_len: 1,
                        properties: None,
                        payload_state: PayloadState::PendingArchive,
                    },
                });
            }
            archive.append_batch(&records)?;
        }
    }
    let core = CoreHandle::open(dir.clone())?;
    let service = core.clone();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1010.), px(700.)),
                    cx,
                ))),
                ..Default::default()
            };
            let (handle, _) = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| ui_gpui::Explorer::new(Ok(service), window, cx))
            })
            .expect("probe needs a native window");
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                handle
                    .update(cx, |_, window, cx| {
                        window.dispatch_event(
                            PlatformInput::KeyDown(KeyDownEvent {
                                keystroke: Keystroke::parse("escape").expect("literal key"),
                                is_held: false,
                                prefer_character_input: false,
                            }),
                            cx,
                        );
                    })
                    .expect("probe window closed");
                cx.background_executor().timer(Duration::from_secs(1)).await;
                handle
                    .update(cx, |_, window, cx| {
                        let mut times = Vec::new();
                        for index in 0..110 {
                            let start = Instant::now();
                            window.refresh();
                            window.draw(cx).clear(cx);
                            if index >= 10 {
                                times.push(start.elapsed().as_micros());
                            }
                        }
                        times.sort_unstable();
                        println!("100 full draws: p50={} us, p95={} us", times[49], times[94]);
                        cx.quit();
                    })
                    .expect("probe window closed");
            })
            .detach();
        });
    tokio::runtime::Builder::new_current_thread()
        .build()?
        .block_on(core.shutdown())?;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
