//! Observe the production core during an opt-in, loopback-only archive run.
use app_core::{ConnectionState, CoreHandle};
use domain::{
    ConnectionId, ConnectionProfile, ProtocolVersion, QoS, Subscription, TopicFilter, Transport,
};
use std::{
    error::Error,
    path::PathBuf,
    time::{Duration, Instant},
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() != 6 {
        return Err("usage: archive_endurance <new-directory> <port> <seconds:1..900> <archive-MiB:512..8192> <hot-MiB:1..256> <qos:0|1>".into());
    }
    let path = PathBuf::from(&args[0]);
    let port = args[1].parse()?;
    let seconds: u64 = args[2].parse()?;
    let quota: u64 = args[3].parse()?;
    let hot: u64 = args[4].parse()?;
    let qos = match args[5].as_str() {
        "0" => QoS::AtMostOnce,
        "1" => QoS::AtLeastOnce,
        _ => return Err("QoS must be 0 or 1".into()),
    };
    if !(1..=900).contains(&seconds) || !(512..=8192).contains(&quota) || !(1..=256).contains(&hot)
    {
        return Err("duration or storage budget outside probe limits".into());
    }
    std::fs::create_dir(&path)?;
    let core = CoreHandle::open(path.clone())?;
    let settings = app_core::AppSettings {
        archive_bytes: quota * 1024 * 1024,
        hot_bytes: hot * 1024 * 1024,
        max_payload_bytes: hot.min(16) * 1024 * 1024,
        ..Default::default()
    };
    core.set_settings(settings).await?;
    let id = ConnectionId::new();
    let profile = ConnectionProfile {
        id,
        name: "Archive endurance".into(),
        protocol: ProtocolVersion::V311,
        client_id: "mqtt-explorer-rust-archive-endurance".into(),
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
    };
    core.upsert_profile_with_password(profile, None).await?;
    core.replace_subscriptions(
        id,
        vec![Subscription {
            filter: TopicFilter::new("archive-qa/#")?,
            qos,
        }],
    )
    .await?;
    core.connect(id).await?;
    let start = Instant::now();
    let mut ready = false;
    let mut browsed = false;
    let mut next_sample = Instant::now();
    loop {
        let snapshot = core
            .workspace_snapshot_at(Some(id), None, String::new(), 0)
            .await?;
        if let Some(s) = snapshot.connections.iter().find(|s| s.id == id) {
            if !ready && s.state == ConnectionState::Connected {
                std::fs::write(path.join("ready"), b"connected\n")?;
                ready = true;
            }
            if !browsed
                && let Some(branch) = snapshot
                    .topics
                    .iter()
                    .find(|row| row.name == "archive-qa" && row.has_children)
            {
                core.expand_topic(id, branch.id, true).await?;
                browsed = true;
            }
            println!(
                "{}",
                serde_json::json!({
                    "elapsed_s": start.elapsed().as_secs_f64(), "state": format!("{:?}", s.state),
                    "memory_profile": format!("{:?}", snapshot.memory_profile),
                    "received": s.received_messages, "received_bytes": s.received_bytes,
                    "dropped": s.qos0_dropped, "rejected": s.unacknowledged_rejected,
                    "reconnects": s.reconnects, "invalid": s.invalid_messages, "oversized": s.oversized,
                    "queue": s.queue_count, "queue_peak": s.queue_high_water,
                    "hot_bytes": snapshot.hot_bytes, "archive_bytes": snapshot.archive_bytes,
                    "archived": snapshot.archive_metrics.records, "batches": snapshot.archive_metrics.batches,
                    "archive_failures": snapshot.archive_metrics.failed_batches,
                    "archive_max_ms": snapshot.archive_metrics.max_micros as f64 / 1000.0,
                    "evicted": snapshot.evicted_messages, "degraded": snapshot.degraded,
                })
            );
        }
        if path.join("stop").try_exists()? {
            break;
        }
        if start.elapsed() > Duration::from_secs(seconds + 45) {
            return Err("publisher did not signal completion before the probe deadline".into());
        }
        next_sample += Duration::from_secs(1);
        tokio::time::sleep_until(next_sample.into()).await;
    }
    let start = Instant::now();
    core.flush().await?;
    let s = core
        .workspace_snapshot_at(Some(id), None, String::new(), 0)
        .await?;
    println!(
        "{}",
        serde_json::json!({"flushed": s.archive_metrics.records, "flush_s": start.elapsed().as_secs_f64(), "evicted": s.evicted_messages, "archive_failures": s.archive_metrics.failed_batches})
    );
    core.shutdown().await?;
    Ok(())
}
