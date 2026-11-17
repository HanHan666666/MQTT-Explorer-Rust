//! Local-only 16 MiB binary MQTT round trip; no retained or private data.
use bytes::Bytes;
use mqtt_adapter::{Event, Options, Protocol, QoS, Transport, build};
use std::{error::Error, net::IpAddr, num::NonZeroUsize, time::Duration};
use tokio::{sync::mpsc, time::timeout};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() != 3 {
        return Err("usage: large_payload_probe 311|5 loopback-ip port".into());
    }
    let protocol = match args[0].as_str() {
        "311" => Protocol::V311,
        "5" => Protocol::V5,
        _ => return Err("invalid protocol".into()),
    };
    let ip: IpAddr = args[1].parse()?;
    if !ip.is_loopback() {
        return Err("only loopback broker addresses are allowed".into());
    }
    let port: u16 = args[2].parse()?;
    timeout(Duration::from_secs(30), run(protocol, ip, port))
        .await
        .map_err(|_| "probe timed out")??;
    Ok(())
}

async fn run(protocol: Protocol, ip: IpAddr, port: u16) -> Result<(), Box<dyn Error>> {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let topic = format!("mqtt-explorer-next/large/{id}");
    let (client, mut driver) = build(Options {
        protocol,
        client_id: format!("large-{}", &id[..16]),
        transport: Transport::Tcp {
            host: ip.to_string(),
            port,
        },
        credentials: None,
        proxy: None,
        keep_alive_seconds: 30,
        capacity: NonZeroUsize::new(2).unwrap(),
        max_packet_bytes: NonZeroUsize::new(17 * 1024 * 1024).unwrap(),
        manual_ack: true,
        clean_start: true,
        session_expiry_seconds: None,
        will: None,
    })?;
    // Carry at most one payload event. The poller never awaits this queue or
    // any ACK request; a full queue fails visibly instead of accumulating data.
    let (event_tx, mut events) = mpsc::channel(1);
    let (status_tx, mut status) = mpsc::channel(8);
    let poller = tokio::spawn(async move {
        loop {
            match driver.poll().await {
                Ok(Event::Publish(p)) => {
                    if event_tx.try_send(p).is_err() {
                        break;
                    }
                }
                Ok(Event::Connected { .. }) => {
                    if status_tx.try_send(true).is_err() {
                        break;
                    }
                }
                Ok(Event::Subscribed { accepted }) => {
                    if status_tx.try_send(accepted).is_err() {
                        break;
                    }
                }
                Ok(Event::Disconnected) => {
                    let _ = status_tx.try_send(true);
                    break;
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    });
    if !status.recv().await.ok_or("driver stopped")? {
        return Err("connection failed".into());
    }
    client.subscribe(&topic, QoS::AtLeastOnce).await?;
    if !status.recv().await.ok_or("driver stopped")? {
        return Err("subscription rejected".into());
    }
    let payload = Bytes::from(
        (0..16 * 1024 * 1024)
            .map(|i| (i % 251) as u8)
            .collect::<Vec<_>>(),
    );
    client
        .publish(&topic, payload.clone(), QoS::AtLeastOnce, false)
        .await?;
    let received = events.recv().await.ok_or("driver stopped")?;
    if received.topic.as_ref() != topic.as_bytes()
        || received.payload != payload
        || received.qos != QoS::AtLeastOnce
    {
        return Err("binary round trip mismatch".into());
    }
    client
        .acknowledge(received.acknowledgement.ok_or("missing manual ACK")?)
        .await?;
    client.disconnect().await?;
    let _ = timeout(Duration::from_secs(2), status.recv()).await;
    poller.abort();
    println!("16 MiB binary QoS 1 round trip passed");
    Ok(())
}
