//! Opt-in loopback broker probe for Will delivery after an abrupt TCP close.
use bytes::Bytes;
use mqtt_adapter::{Event, Options, Protocol, QoS, Transport, Will, build};
use std::{num::NonZeroUsize, time::Duration};
use tokio::time::timeout;

fn options(protocol: Protocol, port: u16, client_id: String, will: Option<Will>) -> Options {
    Options {
        protocol,
        client_id,
        transport: Transport::Tcp {
            host: "127.0.0.1".into(),
            port,
        },
        credentials: None,
        proxy: None,
        keep_alive_seconds: 30,
        capacity: NonZeroUsize::new(8).unwrap(),
        max_packet_bytes: NonZeroUsize::new(4096).unwrap(),
        manual_ack: false,
        clean_start: true,
        session_expiry_seconds: None,
        will,
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port: u16 = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "28883".into())
        .parse()?;
    timeout(Duration::from_secs(20), async {
        for protocol in [Protocol::V311, Protocol::V5] {
            let id = uuid::Uuid::new_v4().to_string();
            let topic = format!("mqtt-explorer-next/will-probe/{id}");
            let (subscriber, mut receiver) =
                build(options(protocol, port, format!("sub-{id}"), None))?;
            subscriber.subscribe(&topic, QoS::AtLeastOnce).await?;
            loop {
                if let Event::Subscribed { accepted } = receiver.poll().await? {
                    if !accepted {
                        return Err("broker rejected subscription".into());
                    }
                    break;
                }
            }
            let will = Will {
                topic: topic.clone(),
                payload: Bytes::from_static(b"offline"),
                qos: QoS::AtLeastOnce,
                retain: false,
            };
            let (publisher, mut sender) =
                build(options(protocol, port, format!("pub-{id}"), Some(will)))?;
            loop {
                if let Event::Connected { .. } = sender.poll().await? {
                    break;
                }
            }
            // Closing the driver without DISCONNECT is an ungraceful transport loss.
            drop(sender);
            drop(publisher);
            loop {
                if let Event::Publish(message) = receiver.poll().await?
                    && message.topic.as_ref() == topic.as_bytes()
                {
                    if message.payload.as_ref() != b"offline" || message.qos != QoS::AtLeastOnce {
                        return Err("incorrect Will delivery".into());
                    }
                    break;
                }
            }
            println!("{protocol:?}: Will delivered after transport close");
            let will = Will {
                topic: topic.clone(),
                payload: Bytes::from_static(b"graceful"),
                qos: QoS::AtLeastOnce,
                retain: false,
            };
            let (graceful, mut graceful_driver) = build(options(
                protocol,
                port,
                format!("graceful-{id}"),
                Some(will),
            ))?;
            loop {
                if let Event::Connected { .. } = graceful_driver.poll().await? {
                    break;
                }
            }
            graceful.disconnect().await?;
            loop {
                if let Event::Disconnected = graceful_driver.poll().await? {
                    break;
                }
            }
            drop(graceful_driver);
            drop(graceful);
            let observed = timeout(Duration::from_secs(1), async {
                loop {
                    if let Event::Publish(message) = receiver.poll().await?
                        && message.topic.as_ref() == topic.as_bytes()
                    {
                        return Ok::<(), mqtt_adapter::Error>(());
                    }
                }
            })
            .await;
            match observed {
                Ok(Ok(())) => return Err("Will was published after graceful disconnect".into()),
                Ok(Err(error)) => return Err(error.into()),
                Err(_) => {}
            }
            println!("{protocol:?}: no Will observed after graceful disconnect");
        }
        Ok::<(), Box<dyn std::error::Error>>(())
    })
    .await??;
    Ok(())
}
