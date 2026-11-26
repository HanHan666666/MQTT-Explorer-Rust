//! Bounded in-process MQTT 3.1.1 loopback fixture and app-core archive probe.
use app_core::{AppSettings, ConnectionState, CoreHandle};
use domain::{ConnectionId, ConnectionProfile, ProtocolVersion, QoS, TopicFilter, Transport};
use serde_json::{Value, json};
use std::{
    error::Error,
    path::PathBuf,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::oneshot,
    time::{sleep, timeout},
};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
const MAX_LOGICAL_BYTES: u64 = 128 * 1024 * 1024;

async fn packet(stream: &mut TcpStream) -> Result<(u8, Vec<u8>)> {
    let header = stream.read_u8().await?;
    let mut length = 0usize;
    let mut multiplier = 1usize;
    for _ in 0..4 {
        let b = stream.read_u8().await?;
        length += usize::from(b & 127) * multiplier;
        if b & 128 == 0 {
            if length > 64 * 1024 {
                return Err("fixture input packet too large".into());
            }
            let mut data = vec![0; length];
            stream.read_exact(&mut data).await?;
            return Ok((header, data));
        }
        multiplier *= 128;
    }
    Err("invalid MQTT remaining length".into())
}
fn frame(payload_bytes: usize) -> Vec<u8> {
    let topic = b"probe/topic";
    let mut remaining = 2 + topic.len() + payload_bytes;
    let mut result = vec![0x30];
    loop {
        let mut digit = (remaining % 128) as u8;
        remaining /= 128;
        if remaining > 0 {
            digit |= 128;
        }
        result.push(digit);
        if remaining == 0 {
            break;
        }
    }
    result.extend_from_slice(&(topic.len() as u16).to_be_bytes());
    result.extend_from_slice(topic);
    result.resize(result.len() + payload_bytes, 0x5a);
    result
}
fn rss_bytes() -> Option<u64> {
    // Linux reports VmRSS in KiB. Other platforms intentionally report null.
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|line| line.starts_with("VmRSS:"))?;
    line.split_whitespace()
        .nth(1)?
        .parse::<u64>()
        .ok()?
        .checked_mul(1024)
}
async fn sample(core: &CoreHandle, id: ConnectionId, started: Instant) -> Result<Value> {
    let s = core.snapshot(Some(id), None, String::new()).await?;
    let c = s
        .connections
        .iter()
        .find(|c| c.id == id)
        .ok_or("connection missing from snapshot")?;
    Ok(
        json!({"elapsed_seconds": started.elapsed().as_secs_f64(), "rss_bytes": rss_bytes(),
        "received_messages": c.received_messages, "received_bytes": c.received_bytes,
        "qos0_dropped": c.qos0_dropped, "unacknowledged_rejected": c.unacknowledged_rejected,
        "oversized": c.oversized, "hot_bytes": s.hot_bytes, "archive_bytes": s.archive_bytes,
        "evicted_messages": s.evicted_messages, "degraded": s.degraded,
        "queue_count": c.queue_count, "queue_capacity": c.queue_capacity,
        "queue_high_water": c.queue_high_water, "inflight_bytes": c.inflight_bytes,
        "inflight_bytes_high_water": c.inflight_bytes_high_water,
        "archive_batches": s.archive_metrics.batches, "archive_failed_batches": s.archive_metrics.failed_batches,
        "archive_records": s.archive_metrics.records, "archive_total_micros": s.archive_metrics.total_micros,
        "archive_max_micros": s.archive_metrics.max_micros}),
    )
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<()> {
    timeout(Duration::from_secs(100), run()).await?
}

async fn run() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 5 && args.len() != 6 {
        return Err("usage: core-probe <new-data-directory> <seconds:1-60> <messages-per-second:1-10000> <payload-bytes:1-65536> [hot-budget-bytes:65536-268435456]".into());
    }
    let dir = PathBuf::from(&args[1]);
    let seconds: u64 = args[2].parse()?;
    let rate: u64 = args[3].parse()?;
    let payload_bytes: u64 = args[4].parse()?;
    let hot_bytes = if args.len() == 6 {
        args[5].parse::<u64>()?
    } else {
        (payload_bytes * 8).max(64 * 1024)
    };
    if !(1..=60).contains(&seconds)
        || !(1..=10_000).contains(&rate)
        || !(1..=65_536).contains(&payload_bytes)
        || !(64 * 1024..=256 * 1024 * 1024).contains(&hot_bytes)
        || seconds * rate * payload_bytes > MAX_LOGICAL_BYTES
    {
        return Err("limits: seconds 1..60, rate 1..10000, payload 1..65536, hot budget 64 KiB..256 MiB, total logical payload <=128 MiB".into());
    }
    // Refuse existing paths to avoid altering or deleting any user data.
    std::fs::create_dir(&dir)?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (ready_tx, ready_rx) = oneshot::channel();
    let (stop_tx, mut stop_rx) = oneshot::channel();
    let broker = tokio::spawn(async move {
        let (mut stream, _) = timeout(Duration::from_secs(10), listener.accept()).await??;
        if packet(&mut stream).await?.0 != 0x10 {
            return Err("expected CONNECT".into());
        }
        stream.write_all(&[0x20, 2, 0, 0]).await?;
        let (header, data) = packet(&mut stream).await?;
        if header != 0x82 || data.len() < 2 {
            return Err("expected SUBSCRIBE".into());
        }
        stream.write_all(&[0x90, 3, data[0], data[1], 0]).await?;
        let _ = ready_tx.send(());
        let frame = frame(payload_bytes as usize);
        let start = Instant::now();
        let mut sent = 0u64;
        // Send at most one 10 ms batch at a time and stop after the deadline.
        while start.elapsed() < Duration::from_secs(seconds) {
            let target = ((start.elapsed().as_nanos() * u128::from(rate)) / 1_000_000_000) as u64;
            while sent < target.min(seconds * rate)
                && start.elapsed() < Duration::from_secs(seconds)
            {
                timeout(Duration::from_secs(2), stream.write_all(&frame)).await??;
                sent += 1;
            }
            sleep(Duration::from_millis(10)).await;
        }
        let elapsed = start.elapsed().as_secs_f64();
        // Keep the socket alive while the application drains the fixture output.
        // Read concurrently so PINGREQ and DISCONNECT do not fill the peer's
        // receive buffer during a longer run. This is still only a fixture.
        let mut incoming = [0u8; 4096];
        loop {
            tokio::select! {
                _ = &mut stop_rx => break,
                read = stream.read(&mut incoming) => match read {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {},
                },
                _ = sleep(Duration::from_secs(15)) => break,
            }
        }
        Ok::<_, Box<dyn Error + Send + Sync>>((sent, elapsed))
    });
    let core = CoreHandle::open(dir.clone())?;
    core.set_settings(AppSettings {
        hot_bytes,
        max_payload_bytes: payload_bytes,
        archive_bytes: 256 * 1024 * 1024,
        metadata_count: 100_000,
        read_cache_bytes: payload_bytes,
        ..Default::default()
    })
    .await?;
    let profile = ConnectionProfile {
        id: ConnectionId::new(),
        name: "probe-loopback".into(),
        protocol: ProtocolVersion::V311,
        client_id: "core-probe".into(),
        transport: Transport::Tcp {
            host: "127.0.0.1".into(),
            port,
        },
        username: None,
        password: None,
        proxy: None,
        keep_alive_seconds: 120,
        validate_certificate: true,
        inactive_tls: None,
        clean_start: true,
        session_expiry_seconds: None,
        will: None,
    };
    let id = profile.id;
    core.upsert_profile_with_password(profile, None).await?;
    core.connect(id).await?;
    timeout(Duration::from_secs(10), async {
        loop {
            let s = core.snapshot(Some(id), None, String::new()).await?;
            if s.connections
                .iter()
                .any(|c| c.id == id && c.state == ConnectionState::Connected)
            {
                return Ok::<_, Box<dyn Error + Send + Sync>>(());
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;
    core.subscribe(id, TopicFilter::new("probe/#")?, QoS::AtMostOnce)
        .await?;
    timeout(Duration::from_secs(10), ready_rx).await??;
    let start = Instant::now();
    let mut samples = Vec::new();
    while start.elapsed() < Duration::from_secs(seconds) {
        samples.push(sample(&core, id, start).await?);
        sleep(Duration::from_secs(1)).await;
    }
    // Fixed drain period is included in samples; it is not counted as offered load.
    sleep(Duration::from_secs(2)).await;
    let before_flush = sample(&core, id, start).await?;
    let flush_start = Instant::now();
    let flush_result = core.flush().await;
    let flush_seconds = flush_start.elapsed().as_secs_f64();
    let after_flush = sample(&core, id, start).await?;
    let _ = stop_tx.send(());
    // Report a failed fixture separately from application counters. A reset
    // cannot be interpreted as achieved throughput or as a measured drop.
    let fixture = timeout(Duration::from_secs(5), broker).await??;
    core.shutdown().await?;
    let received = before_flush["received_messages"].as_u64().unwrap_or(0);
    let (sent, send_seconds, fixture_error) = match fixture {
        Ok((sent, seconds)) => (Some(sent), Some(seconds), None),
        Err(error) => (None, None, Some(error.to_string())),
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "fixture": "loopback MQTT 3.1.1 QoS 0", "requested_seconds": seconds,
            "requested_messages_per_second": rate, "payload_bytes": payload_bytes,
            "hot_budget_bytes": hot_bytes,
            "sent_messages": sent, "send_seconds": send_seconds,
            "actual_send_messages_per_second": sent.zip(send_seconds).map(|(count, seconds)| count as f64 / seconds),
            "fixture_error": fixture_error,
            "received_at_drain": received,
            "received_per_send_second": send_seconds.map(|seconds| received as f64 / seconds),
            "flush_seconds": flush_seconds, "flush_ok": flush_result.is_ok(), "flush_error": flush_result.err().map(|e| e.to_string()),
            "samples": samples, "before_flush": before_flush, "after_flush": after_flush,
            "data_directory": dir, "notes": ["RSS is process-wide and includes fixture; null when unavailable", "queue high-water includes reserved slots; in-flight bytes include queued and processing envelopes and bounded properties", "archive timings cover record preparation through append including pre-append quota maintenance, but exclude post-append quota enforcement", "archive_bytes is DB + WAL + SHM snapshot", "QoS 0 sent minus received is not necessarily identical to the reported drop counter"]
        }))?
    );
    Ok(())
}
