//! Opt-in local broker smoke test that leaves received data for desktop inspection.
use app_core::{ConnectionState, Content, CoreHandle, Format, PayloadLookup};
use bytes::Bytes;
use domain::{
    ConnectionId, ConnectionProfile, ProtocolVersion, QoS, TopicFilter, TopicName, Transport,
};
use std::{error::Error, net::IpAddr, path::PathBuf, time::Duration};
use tokio::time::{sleep, timeout};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() != 4 {
        return Err("usage: workflow_probe data-directory 311|5 loopback-ip port".into());
    }
    let protocol = match args[1].as_str() {
        "311" => ProtocolVersion::V311,
        "5" => ProtocolVersion::V5,
        _ => return Err("invalid protocol".into()),
    };
    let ip: IpAddr = args[2].parse()?;
    if !ip.is_loopback() {
        return Err("only a loopback broker is permitted".into());
    }
    let port: u16 = args[3].parse()?;
    timeout(
        Duration::from_secs(30),
        run(PathBuf::from(&args[0]), protocol, ip, port),
    )
    .await
    .map_err(|_| "workflow timed out")??;
    Ok(())
}

async fn run(
    path: PathBuf,
    protocol: ProtocolVersion,
    ip: IpAddr,
    port: u16,
) -> Result<(), Box<dyn Error>> {
    let unique = uuid::Uuid::new_v4().simple().to_string();
    let topic = format!("mqtt-explorer-rust/workflow/{unique}");
    let id = ConnectionId::new();
    let profile = ConnectionProfile {
        id,
        name: format!("Local workflow {}", &unique[..8]),
        protocol,
        client_id: format!("workflow-{}", &unique[..12]),
        transport: Transport::Tcp {
            host: ip.to_string(),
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
    // Open databases off the caller runtime, just as desktop startup must.
    let dir = path.clone();
    let core = tokio::task::spawn_blocking(move || CoreHandle::open(dir)).await??;
    core.upsert_profile_with_password(profile, None).await?;
    core.connect(id).await?;
    loop {
        let snapshot = core.snapshot(Some(id), None, String::new()).await?;
        if snapshot
            .connections
            .iter()
            .any(|c| c.id == id && c.state == ConnectionState::Connected)
        {
            break;
        }
        sleep(Duration::from_millis(25)).await;
    }
    core.subscribe(id, TopicFilter::new(topic.clone())?, QoS::ExactlyOnce)
        .await?;
    // The current core reports request admission, not broker SUBACK. This
    // bounded grace period is only for the local smoke test, not a guarantee.
    sleep(Duration::from_millis(250)).await;
    for (payload, qos) in [
        (br#"{"sample":0}"#.as_slice(), QoS::AtMostOnce),
        (br#"{"sample":1}"#.as_slice(), QoS::AtLeastOnce),
        (br#"{"sample":2}"#.as_slice(), QoS::ExactlyOnce),
    ] {
        core.publish(
            id,
            TopicName::new(topic.clone())?,
            Bytes::copy_from_slice(payload),
            qos,
            false,
        )
        .await?;
    }
    let snapshot = loop {
        let snapshot = core.snapshot(Some(id), None, String::new()).await?;
        if snapshot.messages.len() >= 3 {
            break snapshot;
        }
        sleep(Duration::from_millis(25)).await;
    };
    let ids: Vec<_> = snapshot.messages.iter().map(|m| m.id).collect();
    if ids.len() != 3 {
        return Err("unexpected message count".into());
    }
    let preview = core.decode(ids[0], Format::Json).await?;
    if !matches!(preview.content, Content::Text(_)) {
        return Err("JSON decode failed".into());
    }
    core.flush().await?;
    core.shutdown().await?;
    drop(core);
    let dir = path.clone();
    let reopened = tokio::task::spawn_blocking(move || CoreHandle::open(dir)).await??;
    let snapshot = reopened.snapshot(Some(id), None, topic.clone()).await?;
    let restored = snapshot
        .topics
        .iter()
        .find(|t| t.name == topic)
        .ok_or("restored topic missing")?;
    let selected = reopened
        .snapshot(Some(id), Some(restored.id), String::new())
        .await?;
    if selected.messages.len() != 3
        || !ids
            .iter()
            .all(|id| selected.messages.iter().any(|m| m.id == *id))
    {
        return Err("restored history mismatch".into());
    }
    for id in ids {
        if !matches!(reopened.payload(id).await?, PayloadLookup::Present(_)) {
            return Err("restored payload missing".into());
        }
    }
    reopened.shutdown().await?;
    println!("local workflow passed: three received messages archived and restored");
    Ok(())
}
