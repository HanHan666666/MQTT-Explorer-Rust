//! Measures worker round trips for tree toggles with concurrent window refreshes.

use std::time::{Instant, SystemTime};

use app_core::CoreHandle;
use archive_sqlite::repository::{ArchiveRecord, Repository};
use bytes::Bytes;
use domain::{ConnectionId, MessageId, MessageMeta, PayloadState, QoS, TopicId, TopicName};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!("mqtt-tree-probe-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir)?;
    let connection = ConnectionId::new();
    {
        let mut archive = Repository::open(dir.join("history.sqlite"))?;
        let payload = Bytes::from(vec![b'x'; 16 * 1024]);
        for batch in 0..8 {
            let records = (0..250)
                .map(|index| {
                    let index = batch * 250 + index;
                    Ok(ArchiveRecord {
                        topic: TopicName::new(if index == 1 {
                            "root-0000/child".into()
                        } else {
                            format!("root-{index:04}")
                        })?,
                        payload: payload.clone(),
                        meta: MessageMeta {
                            id: MessageId::new(),
                            connection_id: connection,
                            topic_id: TopicId(1),
                            received_at: SystemTime::now(),
                            qos: QoS::AtMostOnce,
                            retain: false,
                            duplicate: false,
                            payload_len: payload.len() as u64,
                            properties: None,
                            payload_state: PayloadState::PendingArchive,
                        },
                    })
                })
                .collect::<Result<Vec<_>, domain::TopicError>>()?;
            archive.append_batch(&records)?;
        }
    }
    let owner = CoreHandle::open(dir.clone())?;
    let foreground = owner.for_window();
    let background = [owner.for_window(), owner.for_window(), owner.for_window()];
    let initial = foreground
        .topic_window(connection, String::new(), 0)
        .await?;
    let branch = initial
        .rows
        .iter()
        .find(|row| row.has_children)
        .expect("seeded branch");
    let mut samples = Vec::new();
    let mut idle_samples = Vec::new();
    for index in 0..110 {
        let toggle = || async {
            let started = Instant::now();
            let rows = foreground
                .expand_topic_rows(connection, branch.id, None)
                .await?;
            let elapsed = started.elapsed().as_micros();
            assert_eq!(rows.rows[0].expanded, index % 2 == 0);
            Ok::<_, app_core::CoreError>(elapsed)
        };
        let (first, second, third, elapsed) = tokio::join!(
            biased;
            background[0].snapshot_at(Some(connection), None, String::new(), 0),
            background[1].snapshot_at(Some(connection), None, String::new(), 250),
            background[2].snapshot_at(Some(connection), None, String::new(), 500),
            toggle(),
        );
        first?;
        second?;
        third?;
        let elapsed = elapsed?;
        let idle = async {
            let started = Instant::now();
            foreground
                .expand_topic_rows(connection, branch.id, None)
                .await?;
            let elapsed = started.elapsed().as_micros();
            foreground
                .expand_topic_rows(connection, branch.id, None)
                .await?;
            Ok::<_, app_core::CoreError>(elapsed)
        }
        .await?;
        if index >= 10 {
            samples.push(elapsed);
            idle_samples.push(idle);
        }
    }
    for (load, samples) in [
        ("3 background snapshots", &mut samples),
        ("idle", &mut idle_samples),
    ] {
        samples.sort_unstable();
        println!("{load}: p50={} us, p95={} us", samples[49], samples[94]);
    }
    owner.shutdown().await?;
    // On Windows a recently closed SQLite file may be briefly held by a scanner.
    if let Err(error) = std::fs::remove_dir_all(&dir) {
        eprintln!("Could not remove probe data in {}: {error}", dir.display());
    }
    Ok(())
}
