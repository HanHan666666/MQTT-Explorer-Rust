//! Phase 0 protocol spike. Poll the driver independently of request producers.
use bytes::Bytes;
use std::{num::NonZeroUsize, sync::Arc};
use thiserror::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    V311,
    V5,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QoS {
    AtMostOnce,
    AtLeastOnce,
    ExactlyOnce,
}
#[derive(Clone)]
pub enum Tls {
    PlatformRoots,
    Custom {
        ca_pem: Vec<u8>,
        client_identity_pem: Option<(Vec<u8>, Vec<u8>)>,
    },
}
#[derive(Clone)]
pub enum Transport {
    Tcp { host: String, port: u16 },
    Tls { host: String, port: u16, tls: Tls },
    WebSocket { url: String },
    SecureWebSocket { url: String, tls: Tls },
}
#[derive(Clone)]
pub struct Proxy {
    pub host: String,
    pub port: u16,
    pub secure: bool,
    pub credentials: Option<(String, String)>,
}
#[derive(Clone)]
pub struct Options {
    pub protocol: Protocol,
    pub client_id: String,
    pub transport: Transport,
    pub credentials: Option<(String, String)>,
    pub proxy: Option<Proxy>,
    pub keep_alive_seconds: u16,
    pub capacity: NonZeroUsize,
    /// Maximum encoded MQTT packet size, including headers and topic bytes.
    pub max_packet_bytes: NonZeroUsize,
    pub manual_ack: bool,
}
#[derive(Debug, Error)]
pub enum Error {
    #[error("invalid transport options: {0}")]
    Transport(String),
    #[error("MQTT request failed: {0}")]
    Request(String),
    #[error("MQTT connection failed: {0}")]
    Connection(String),
    #[error("acknowledgement belongs to a different session")]
    WrongSession,
    #[error("encoded publish exceeds configured packet limit")]
    PacketTooLarge,
}
#[derive(Clone)]
pub struct Client(ClientInner, Arc<()>, usize);
#[derive(Clone)]
enum ClientInner {
    V311(mqtt311::AsyncClient),
    V5(mqtt5::AsyncClient),
}
pub struct Driver {
    inner: DriverInner,
    manual_ack: bool,
    session: Arc<()>,
}
enum DriverInner {
    V311(mqtt311::AsyncClient, Box<mqtt311::EventLoop>),
    V5(mqtt5::AsyncClient, Box<mqtt5::EventLoop>),
}
/// Opaque acknowledgement, present for QoS 1 and 2 when manual ACK is enabled.
pub struct Acknowledgement(AckInner, Arc<()>);
enum AckInner {
    V311(mqtt311::ManualAck),
    V5(mqtt5::ManualAck),
}
pub struct Publish {
    pub topic: Bytes,
    pub payload: Bytes,
    pub qos: QoS,
    pub retain: bool,
    pub duplicate: bool,
    pub acknowledgement: Option<Acknowledgement>,
}
pub enum Event {
    Connected { session_present: bool },
    Subscribed { accepted: bool },
    Unsubscribed { accepted: bool },
    Disconnected,
    Publish(Publish),
    Other,
}

fn qos(q: QoS) -> mqtt311::QoS {
    match q {
        QoS::AtMostOnce => mqtt311::QoS::AtMostOnce,
        QoS::AtLeastOnce => mqtt311::QoS::AtLeastOnce,
        QoS::ExactlyOnce => mqtt311::QoS::ExactlyOnce,
    }
}
fn from_qos(q: mqtt311::QoS) -> QoS {
    match q {
        mqtt311::QoS::AtMostOnce => QoS::AtMostOnce,
        mqtt311::QoS::AtLeastOnce => QoS::AtLeastOnce,
        mqtt311::QoS::ExactlyOnce => QoS::ExactlyOnce,
    }
}
fn tls(t: &Tls) -> mqtt311::TlsConfiguration {
    match t {
        Tls::PlatformRoots => mqtt311::TlsConfiguration::default_rustls(),
        Tls::Custom {
            ca_pem,
            client_identity_pem,
        } => mqtt311::TlsConfiguration::Simple {
            ca: ca_pem.clone(),
            alpn: None,
            client_auth: client_identity_pem.clone(),
        },
    }
}
/// Constructs the clients without connecting to the broker.
pub fn build(options: Options) -> Result<(Client, Driver), Error> {
    let packet_limit = u32::try_from(options.max_packet_bytes.get())
        .map_err(|_| Error::Transport("packet limit exceeds u32".into()))?;
    let session = Arc::new(());
    macro_rules! create {
        ($m:ident, $variant:ident, $configure:expr) => {{
            let mut mqtt = match &options.transport {
                Transport::Tcp { host, port } | Transport::Tls { host, port, .. } => {
                    $m::MqttOptions::new(options.client_id.clone(), (host.clone(), *port))
                }
                Transport::WebSocket { url } => $m::MqttOptions::new(
                    options.client_id.clone(),
                    $m::Broker::websocket(url.clone())
                        .map_err(|e| Error::Transport(e.to_string()))?,
                ),
                Transport::SecureWebSocket { url, tls: config } => {
                    $m::MqttOptions::websocket_with_tls_config(
                        options.client_id.clone(),
                        url.clone(),
                        tls(config),
                    )
                    .map_err(|e| Error::Transport(e.to_string()))?
                }
            };
            if let Transport::Tls { tls: config, .. } = &options.transport {
                mqtt.set_transport($m::Transport::tls_with_config(tls(config)));
            }
            mqtt.set_keep_alive(options.keep_alive_seconds);
            $configure(&mut mqtt, packet_limit);
            if options.manual_ack {
                mqtt.set_ack_mode($m::AckMode::Manual);
            }
            if let Some((username, password)) = &options.credentials {
                mqtt.set_credentials(username.clone(), password.clone());
            }
            if let Some(proxy) = &options.proxy {
                mqtt.set_proxy($m::Proxy {
                    ty: if proxy.secure {
                        $m::ProxyType::Https($m::TlsConfiguration::default_rustls())
                    } else {
                        $m::ProxyType::Http
                    },
                    auth: match &proxy.credentials {
                        Some((username, password)) => $m::ProxyAuth::Basic {
                            username: username.clone(),
                            password: password.clone(),
                        },
                        None => $m::ProxyAuth::None,
                    },
                    addr: proxy.host.clone(),
                    port: proxy.port,
                });
            }
            let (client, eventloop) = $m::AsyncClient::builder(mqtt)
                .capacity(options.capacity.get())
                .try_build()
                .map_err(|e| Error::Transport(e.to_string()))?;
            (
                Client(
                    ClientInner::$variant(client.clone()),
                    session.clone(),
                    options.max_packet_bytes.get(),
                ),
                Driver {
                    inner: DriverInner::$variant(client, Box::new(eventloop)),
                    manual_ack: options.manual_ack,
                    session,
                },
            )
        }};
    }
    Ok(match options.protocol {
        Protocol::V311 => create!(mqtt311, V311, |m: &mut mqtt311::MqttOptions, n: u32| {
            m.set_max_packet_size(n as usize, n as usize);
        }),
        Protocol::V5 => create!(mqtt5, V5, |m: &mut mqtt5::MqttOptions, n: u32| {
            m.set_max_packet_size(Some(n));
        }),
    })
}
impl Client {
    pub async fn unsubscribe(&self, topic: &str) -> Result<(), Error> {
        match &self.0 {
            ClientInner::V311(c) => c
                .unsubscribe(topic.to_owned())
                .await
                .map_err(|e| Error::Request(e.to_string())),
            ClientInner::V5(c) => c
                .unsubscribe(topic.to_owned())
                .await
                .map_err(|e| Error::Request(e.to_string())),
        }
    }
    pub async fn subscribe(&self, topic: &str, quality: QoS) -> Result<(), Error> {
        match &self.0 {
            ClientInner::V311(c) => c
                .subscribe(topic.to_owned(), qos(quality))
                .await
                .map_err(|e| Error::Request(e.to_string())),
            ClientInner::V5(c) => c
                .subscribe(topic.to_owned(), qos(quality))
                .await
                .map_err(|e| Error::Request(e.to_string())),
        }
    }
    pub async fn publish(
        &self,
        topic: &str,
        payload: Bytes,
        quality: QoS,
        retain: bool,
    ) -> Result<(), Error> {
        // Compute the encoded size for the current no-properties publish. MQTT
        // variable-length encoding consumes up to four bytes in the fixed header.
        let remaining = 2usize
            .checked_add(topic.len())
            .and_then(|n| n.checked_add(payload.len()))
            .and_then(|n| n.checked_add(if quality == QoS::AtMostOnce { 0 } else { 2 }))
            .and_then(|n| n.checked_add(usize::from(matches!(&self.0, ClientInner::V5(_)))))
            .ok_or(Error::PacketTooLarge)?;
        if remaining > 268_435_455 {
            return Err(Error::PacketTooLarge);
        }
        let length_bytes = if remaining < 128 {
            1
        } else if remaining < 16_384 {
            2
        } else if remaining < 2_097_152 {
            3
        } else {
            4
        };
        if remaining + 1 + length_bytes > self.2 {
            return Err(Error::PacketTooLarge);
        }
        match &self.0 {
            ClientInner::V311(c) => c
                .publish(
                    topic.to_owned(),
                    payload,
                    mqtt311::PublishOptions::new(qos(quality)).retain(retain),
                )
                .await
                .map_err(|e| Error::Request(e.to_string())),
            ClientInner::V5(c) => c
                .publish(
                    topic.to_owned(),
                    payload,
                    mqtt5::PublishOptions::new(qos(quality)).retain(retain),
                )
                .await
                .map_err(|e| Error::Request(e.to_string())),
        }
    }
    pub async fn acknowledge(&self, ack: Acknowledgement) -> Result<(), Error> {
        // A packet identifier is only meaningful in the session that received it.
        if !Arc::ptr_eq(&self.1, &ack.1) {
            return Err(Error::WrongSession);
        }
        match (&self.0, ack.0) {
            (ClientInner::V311(c), AckInner::V311(a)) => c
                .manual_ack(a)
                .await
                .map_err(|e| Error::Request(e.to_string())),
            (ClientInner::V5(c), AckInner::V5(a)) => c
                .manual_ack(a)
                .await
                .map_err(|e| Error::Request(e.to_string())),
            _ => Err(Error::WrongSession),
        }
    }
    pub async fn disconnect(&self) -> Result<(), Error> {
        match &self.0 {
            ClientInner::V311(c) => c
                .disconnect()
                .await
                .map_err(|e| Error::Request(e.to_string())),
            ClientInner::V5(c) => c
                .disconnect()
                .await
                .map_err(|e| Error::Request(e.to_string())),
        }
    }
    /// Confirm broker PUBACK for a small, retained QoS 1 deletion publish.
    /// Call from a task independent of the driver, which must keep polling.
    pub async fn clear_retained(&self, topic: &str) -> Result<(), Error> {
        match &self.0 {
            ClientInner::V311(c) => c
                .publish_tracked(
                    topic.to_owned(),
                    Bytes::new(),
                    mqtt311::PublishOptions::at_least_once().retained(),
                )
                .await
                .map_err(|e| Error::Request(e.to_string()))?
                .wait_completion_async()
                .await
                .map_err(|e| Error::Request(e.to_string())),
            ClientInner::V5(c) => c
                .publish_tracked(
                    topic.to_owned(),
                    Bytes::new(),
                    mqtt5::PublishOptions::at_least_once().retained(),
                )
                .await
                .map_err(|e| Error::Request(e.to_string()))?
                .wait_completion_async()
                .await
                .map_err(|e| Error::Request(e.to_string())),
        }
    }
}
impl Driver {
    pub async fn poll(&mut self) -> Result<Event, Error> {
        macro_rules! poll {
            ($c:expr, $e:expr, $m:ident, $variant:ident, $unsub:expr) => {{
                match $e
                    .poll()
                    .await
                    .map_err(|e| Error::Connection(e.to_string()))?
                {
                    $m::Event::Incoming($m::Packet::ConnAck(c)) => Event::Connected {
                        session_present: c.session_present,
                    },
                    $m::Event::Incoming($m::Packet::SubAck(s)) => Event::Subscribed {
                        accepted: !s.return_codes.is_empty()
                            && s.return_codes
                                .iter()
                                .all(|code| matches!(code, $m::SubscribeReasonCode::Success(_))),
                    },
                    $m::Event::Incoming($m::Packet::UnsubAck(u)) => Event::Unsubscribed {
                        accepted: $unsub(u),
                    },
                    $m::Event::Outgoing($m::Outgoing::Disconnect) => Event::Disconnected,
                    $m::Event::Incoming($m::Packet::Publish(p)) => {
                        let acknowledgement = if self.manual_ack {
                            $c.prepare_ack(&p).map(|a| {
                                Acknowledgement(AckInner::$variant(a), self.session.clone())
                            })
                        } else {
                            None
                        };
                        Event::Publish(Publish {
                            topic: p.topic,
                            payload: p.payload,
                            qos: from_qos(p.qos),
                            retain: p.retain,
                            duplicate: p.dup,
                            acknowledgement,
                        })
                    }
                    _ => Event::Other,
                }
            }};
        }
        // Client queue admission must happen outside the task that polls this
        // driver: a full bounded request queue needs this poller to drain it.
        Ok(match &mut self.inner {
            DriverInner::V311(c, e) => poll!(c, e, mqtt311, V311, |_: mqtt311::UnsubAck| true),
            DriverInner::V5(c, e) => poll!(c, e, mqtt5, V5, |ack: mqtt5::UnsubAck| !ack
                .reasons
                .is_empty()
                && ack.reasons.iter().all(|r| matches!(
                    r,
                    mqtt5::UnsubAckReason::Success | mqtt5::UnsubAckReason::NoSubscriptionExisted
                ))),
        })
    }
}
