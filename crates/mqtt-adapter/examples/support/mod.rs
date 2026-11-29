//! Shared bounded exchange for opt-in transport probes.
use bytes::Bytes;
use mqtt_adapter::{Event, Options, Protocol, Proxy, QoS, Transport, build};
use std::{error::Error, num::NonZeroUsize, time::Duration};
use tokio::{sync::mpsc, time::timeout};

pub async fn probe(
    protocol: Protocol,
    transport: Transport,
    proxy: Option<Proxy>,
) -> Result<(), Box<dyn Error>> {
    // UUIDs avoid collisions with concurrent runs. Only fixed sample data is sent.
    let unique = uuid::Uuid::new_v4().simple().to_string();
    let topic = format!("mqtt-explorer-rust/spike/{unique}");
    let (client, mut driver) = build(Options {
        protocol,
        client_id: format!("men-{}", &unique[..16]),
        transport,
        credentials: None,
        proxy,
        keep_alive_seconds: 30,
        capacity: NonZeroUsize::new(8).unwrap(),
        max_packet_bytes: NonZeroUsize::new(17 * 1024 * 1024).unwrap(),
        manual_ack: true,
        clean_start: true,
        session_expiry_seconds: None,
        will: None,
    })?;
    let (events, mut rx) = mpsc::channel(16);
    // Poll independently of subscribe/publish/ACK calls. Awaiting an operation
    // on this task could deadlock once the bounded client queue fills.
    let poller = tokio::spawn(async move {
        loop {
            let event = driver.poll().await;
            let done = event.is_err();
            // This is intentionally a tiny test queue. Overflow fails visibly;
            // a real ingestion path needs a count-and-byte bounded policy.
            if events.try_send(event).is_err() || done {
                break;
            }
        }
    });
    // Wait for the broker's SUBACK before publishing: enqueue order does not
    // imply wire order, and publish might otherwise precede the subscription.
    let result = timeout(Duration::from_secs(30), async {
        loop {
            if matches!(
                rx.recv().await.ok_or("event loop stopped")??,
                Event::Connected { .. }
            ) {
                break;
            }
        }
        client.subscribe(&topic, QoS::ExactlyOnce).await?;
        loop {
            if let Event::Subscribed { accepted } =
                rx.recv().await.ok_or("event loop stopped")??
            {
                if !accepted {
                    return Err("subscription rejected".into());
                }
                break;
            }
        }
        for (payload, qos, retained) in [
            (b"qos0".as_slice(), QoS::AtMostOnce, false),
            (b"qos1".as_slice(), QoS::AtLeastOnce, false),
            (b"qos2".as_slice(), QoS::ExactlyOnce, true),
        ] {
            client
                .publish(&topic, Bytes::copy_from_slice(payload), qos, retained)
                .await?;
            loop {
                if let Event::Publish(message) = rx.recv().await.ok_or("event loop stopped")?? {
                    if message.topic.as_ref() != topic.as_bytes()
                        || message.payload.as_ref() != payload
                    {
                        return Err("unexpected message".into());
                    }
                    if message.qos != qos {
                        return Err("broker delivered a different QoS".into());
                    }
                    // Manual acknowledgements are queued here, outside the poller.
                    if let Some(ack) = message.acknowledgement {
                        client.acknowledge(ack).await?;
                    }
                    println!("received {:?}, {} bytes", qos, payload.len());
                    break;
                }
            }
        }
        // Wait for UNSUBACK before resubscribing: a queued unsubscribe alone
        // does not prove that the broker has removed the first subscription.
        client.unsubscribe(&topic).await?;
        loop {
            if let Event::Unsubscribed { accepted } =
                rx.recv().await.ok_or("event loop stopped")??
            {
                if !accepted {
                    return Err("unsubscribe rejected".into());
                }
                break;
            }
        }
        client.subscribe(&topic, QoS::ExactlyOnce).await?;
        // SUBACK and retained PUBLISH may arrive in either order, so observe
        // both before declaring a retained-message round trip successful.
        let (mut subscribed, mut retained_received) = (false, false);
        while !subscribed || !retained_received {
            match rx.recv().await.ok_or("event loop stopped")?? {
                Event::Subscribed { accepted } => {
                    if !accepted {
                        return Err("resubscription rejected".into());
                    }
                    subscribed = true;
                }
                Event::Publish(message) => {
                    if message.topic.as_ref() != topic.as_bytes()
                        || message.payload.as_ref() != b"qos2"
                        || !message.retain
                        || message.qos != QoS::ExactlyOnce
                    {
                        return Err("unexpected retained message".into());
                    }
                    if let Some(ack) = message.acknowledgement {
                        client.acknowledge(ack).await?;
                    }
                    retained_received = true;
                }
                _ => {}
            }
        }
        println!("retained QoS 2 message received after resubscription");
        Ok::<(), Box<dyn Error>>(())
    })
    .await;
    // Try to clear the retained message even when a step failed or timed out.
    // This also gives a diagnostic topic if the broker cannot be reached.
    // A zero-byte retained publish clears the retained sample on the broker.
    let cleanup = timeout(Duration::from_secs(3), async {
        client.clear_retained(&topic).await?;
        while let Some(event) = rx.recv().await {
            if let Event::Publish(message) = event?
                && message.topic.as_ref() == topic.as_bytes()
                && message.payload.is_empty()
            {
                if let Some(ack) = message.acknowledgement {
                    client.acknowledge(ack).await?;
                }
                return Ok::<(), mqtt_adapter::Error>(());
            }
        }
        Err(mqtt_adapter::Error::Connection("event loop stopped".into()))
    })
    .await;
    let _ = timeout(Duration::from_secs(2), async {
        client.disconnect().await?;
        while let Some(event) = rx.recv().await {
            if matches!(event?, Event::Disconnected) {
                break;
            }
        }
        Ok::<(), mqtt_adapter::Error>(())
    })
    .await;
    poller.abort();
    if !matches!(&cleanup, Ok(Ok(()))) {
        eprintln!("Could not confirm retained cleanup for topic {topic}");
    }
    match result {
        Err(_) => Err("probe timed out".into()),
        Ok(Err(error)) => Err(error),
        Ok(Ok(())) if !matches!(&cleanup, Ok(Ok(()))) => {
            Err("could not confirm retained cleanup".into())
        }
        Ok(Ok(())) => {
            println!("probe passed; retained sample cleared");
            Ok(())
        }
    }
}
