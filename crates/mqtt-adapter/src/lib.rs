//! Phase 0 protocol spike. Poll the driver independently of request producers.
use bytes::Bytes;
use std::{num::NonZeroUsize, sync::Arc};
use thiserror::Error;

mod certificate_policy;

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
    PlatformRootsWithIdentity {
        client_identity_pem: (Vec<u8>, Vec<u8>),
    },
    Custom {
        ca_pem: Vec<u8>,
        client_identity_pem: Option<(Vec<u8>, Vec<u8>)>,
    },
    /// An explicit per-broker opt-out. TLS and client authentication remain enabled.
    SkipServerValidation {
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
pub struct Will {
    pub topic: String,
    pub payload: Bytes,
    pub qos: QoS,
    pub retain: bool,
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
    pub clean_start: bool,
    pub session_expiry_seconds: Option<u32>,
    pub will: Option<Will>,
}
#[derive(Debug, Error)]
pub enum Error {
    #[error("invalid transport options: {0}")]
    Transport(String),
    #[error("MQTT request failed: {0}")]
    Request(String),
    #[error("MQTT connection failed: {0}")]
    Connection(String),
    #[error("broker rejected authentication or authorization")]
    AuthenticationRejected,
    #[error("broker offered a persistent session without matching local MQTT 5 state")]
    PersistentSessionUnavailable,
    #[error("acknowledgement belongs to a different session")]
    WrongSession,
    #[error("encoded publish exceeds configured packet limit")]
    PacketTooLarge,
    #[error("invalid or unsupported publish properties")]
    InvalidProperties,
}
#[derive(Clone)]
pub struct Client(ClientInner, Arc<()>, usize);
#[derive(Clone)]
enum ClientInner {
    V311(mqtt311::AsyncClient),
    V5(mqtt5::AsyncClient),
}

/// Correlates a client request with its own transport or protocol result.
#[derive(Debug)]
pub struct PublishReceipt(PublishReceiptInner);

#[derive(Debug)]
enum PublishReceiptInner {
    V311(mqtt311::PublishNotice),
    V5(mqtt5::PublishNotice),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublishOutcome {
    Sent,
    Acknowledged,
    NoMatchingSubscribers,
    BrokerRejected(u8),
    Unconfirmed,
    TimedOut,
}

impl PublishReceipt {
    pub async fn wait(self) -> PublishOutcome {
        match self.0 {
            PublishReceiptInner::V311(notice) => match notice.wait_async().await {
                Ok(mqtt311::PublishResult::Qos0Flushed) => PublishOutcome::Sent,
                Ok(mqtt311::PublishResult::Qos1(_) | mqtt311::PublishResult::Qos2Completed(_)) => {
                    PublishOutcome::Acknowledged
                }
                Err(_) => PublishOutcome::Unconfirmed,
            },
            PublishReceiptInner::V5(notice) => match notice.wait_async().await {
                Ok(mqtt5::PublishResult::Qos0Flushed) => PublishOutcome::Sent,
                Ok(mqtt5::PublishResult::Qos1(ack)) => match ack.reason {
                    mqtt5::PubAckReason::Success => PublishOutcome::Acknowledged,
                    mqtt5::PubAckReason::NoMatchingSubscribers => {
                        PublishOutcome::NoMatchingSubscribers
                    }
                    reason => PublishOutcome::BrokerRejected(reason as u8),
                },
                Ok(mqtt5::PublishResult::Qos2Completed(ack)) => match ack.reason {
                    mqtt5::PubCompReason::Success => PublishOutcome::Acknowledged,
                    reason => PublishOutcome::BrokerRejected(reason as u8),
                },
                Ok(mqtt5::PublishResult::Qos2PubRecRejected(ack)) => {
                    PublishOutcome::BrokerRejected(ack.reason as u8)
                }
                Err(_) => PublishOutcome::Unconfirmed,
            },
        }
    }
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
    pub properties: Option<domain::PublishProperties>,
    pub acknowledgement: Option<Acknowledgement>,
}
pub enum Event {
    Connected { session_present: bool },
    Subscribed { accepted: bool },
    Unsubscribed { accepted: bool },
    Disconnected,
    Publish(Box<Publish>),
    Other,
}

pub enum SubscriptionOutcome {
    Accepted,
    Rejected,
}

fn qos(q: QoS) -> mqtt311::QoS {
    match q {
        QoS::AtMostOnce => mqtt311::QoS::AtMostOnce,
        QoS::AtLeastOnce => mqtt311::QoS::AtLeastOnce,
        QoS::ExactlyOnce => mqtt311::QoS::ExactlyOnce,
    }
}

fn v5_publish_options(
    quality: QoS,
    retain: bool,
    properties: Option<domain::PublishProperties>,
) -> mqtt5::PublishOptions {
    let options = mqtt5::PublishOptions::new(qos(quality)).retain(retain);
    match properties {
        Some(properties) => options.properties(mqtt5::PublishProperties {
            payload_format_indicator: properties.payload_format_indicator,
            message_expiry_interval: properties.message_expiry_interval,
            topic_alias: properties.topic_alias,
            response_topic: properties
                .response_topic
                .map(|topic| topic.as_str().to_owned()),
            correlation_data: properties.correlation_data.map(Bytes::from),
            user_properties: properties.user_properties,
            subscription_identifiers: vec![],
            content_type: properties.content_type,
        }),
        None => options,
    }
}
fn from_qos(q: mqtt311::QoS) -> QoS {
    match q {
        mqtt311::QoS::AtMostOnce => QoS::AtMostOnce,
        mqtt311::QoS::AtLeastOnce => QoS::AtLeastOnce,
        mqtt311::QoS::ExactlyOnce => QoS::ExactlyOnce,
    }
}
fn properties_v5(p: &mqtt5::Publish) -> Result<Option<domain::PublishProperties>, Error> {
    p.properties
        .as_ref()
        .map(|properties| {
            Ok(domain::PublishProperties {
                payload_format_indicator: properties.payload_format_indicator,
                message_expiry_interval: properties.message_expiry_interval,
                topic_alias: properties.topic_alias,
                response_topic: properties
                    .response_topic
                    .as_ref()
                    .map(|t| {
                        domain::TopicName::new(t.clone())
                            .map_err(|e| Error::Connection(e.to_string()))
                    })
                    .transpose()?,
                correlation_data: properties
                    .correlation_data
                    .as_ref()
                    .map(|data| data.to_vec()),
                user_properties: properties.user_properties.clone(),
                subscription_identifiers: properties
                    .subscription_identifiers
                    .iter()
                    .map(|id| {
                        u32::try_from(*id).map_err(|_| {
                            Error::Connection("subscription identifier exceeds u32".into())
                        })
                    })
                    .collect::<Result<_, _>>()?,
                content_type: properties.content_type.clone(),
            })
        })
        .transpose()
}
fn tls(t: &Tls) -> Result<mqtt311::TlsConfiguration, Error> {
    match t {
        Tls::PlatformRoots => mqtt311::TlsConfiguration::try_default_rustls()
            .map_err(|error| Error::Transport(error.to_string())),
        Tls::PlatformRootsWithIdentity {
            client_identity_pem,
        } => certificate_policy::platform_roots_with_identity(client_identity_pem),
        Tls::Custom {
            ca_pem,
            client_identity_pem,
        } => Ok(mqtt311::TlsConfiguration::Simple {
            ca: ca_pem.clone(),
            alpn: None,
            client_auth: client_identity_pem.clone(),
        }),
        Tls::SkipServerValidation {
            client_identity_pem,
        } => certificate_policy::without_server_validation(client_identity_pem.as_ref()),
    }
}
/// Constructs the clients without connecting to the broker.
pub fn build(options: Options) -> Result<(Client, Driver), Error> {
    if let Some(will) = &options.will
        && (domain::TopicName::new(will.topic.clone()).is_err()
            || will.payload.len() > u16::MAX as usize)
    {
        return Err(Error::Transport("invalid Will topic or payload".into()));
    }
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
                        tls(config)?,
                    )
                    .map_err(|e| Error::Transport(e.to_string()))?
                }
            };
            if let Transport::Tls { tls: config, .. } = &options.transport {
                mqtt.set_transport($m::Transport::tls_with_config(tls(config)?));
            }
            mqtt.set_keep_alive(options.keep_alive_seconds);
            $configure(&mut mqtt, packet_limit, &options)?;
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
        Protocol::V311 => create!(mqtt311, V311, |m: &mut mqtt311::MqttOptions,
                                                  n: u32,
                                                  o: &Options|
         -> Result<(), Error> {
            if let Some(w) = &o.will {
                m.set_last_will(mqtt311::LastWill::new(
                    w.topic.clone(),
                    w.payload.to_vec(),
                    qos(w.qos),
                    w.retain,
                ));
            }
            m.set_max_packet_size(n as usize, n as usize);
            m.try_set_clean_session(o.clean_start)
                .map_err(|e| Error::Transport(e.to_string()))?;
            if o.session_expiry_seconds.is_some() {
                return Err(Error::Transport("session expiry is MQTT 5 only".into()));
            }
            Ok(())
        }),
        Protocol::V5 => create!(mqtt5, V5, |m: &mut mqtt5::MqttOptions,
                                            n: u32,
                                            o: &Options|
         -> Result<(), Error> {
            if let Some(w) = &o.will {
                m.set_last_will(mqtt5::LastWill::new(
                    w.topic.clone(),
                    w.payload.to_vec(),
                    qos(w.qos),
                    w.retain,
                    None,
                ));
            }
            m.set_max_packet_size(Some(n));
            m.set_clean_start(o.clean_start);
            m.set_session_expiry_interval(o.session_expiry_seconds);
            Ok(())
        }),
    })
}
impl Client {
    /// Queue a single MQTT 3.1.1 subscription and correlate its broker reply.
    pub async fn subscribe_confirmed_v311(
        &self,
        topic: &str,
        quality: QoS,
    ) -> Result<SubscriptionOutcome, Error> {
        let ClientInner::V311(client) = &self.0 else {
            return Err(Error::Request("expected MQTT 3.1.1".into()));
        };
        let result = client
            .subscribe_tracked(topic.to_owned(), qos(quality))
            .await
            .map_err(|e| Error::Request(e.to_string()))?
            .wait_completion_async()
            .await;
        match result {
            Ok(()) => Ok(SubscriptionOutcome::Accepted),
            Err(mqtt311::SubscribeNoticeError::V4SubAckFailure(_)) => {
                Ok(SubscriptionOutcome::Rejected)
            }
            Err(error) => Err(Error::Request(error.to_string())),
        }
    }

    /// Queue a single MQTT 3.1.1 unsubscribe and wait for its UNSUBACK.
    pub async fn unsubscribe_confirmed_v311(&self, topic: &str) -> Result<(), Error> {
        let ClientInner::V311(client) = &self.0 else {
            return Err(Error::Request("expected MQTT 3.1.1".into()));
        };
        client
            .unsubscribe_tracked(topic.to_owned())
            .await
            .map_err(|e| Error::Request(e.to_string()))?
            .wait_completion_async()
            .await
            .map_err(|e| Error::Request(e.to_string()))
    }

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
        self.publish_with_properties(topic, payload, quality, retain, None)
            .await
    }
    pub async fn publish_with_properties(
        &self,
        topic: &str,
        payload: Bytes,
        quality: QoS,
        retain: bool,
        properties: Option<domain::PublishProperties>,
    ) -> Result<(), Error> {
        self.validate_publish(topic, &payload, quality, properties.as_ref())?;
        match &self.0 {
            ClientInner::V311(client) => client
                .publish(
                    topic.to_owned(),
                    payload,
                    mqtt311::PublishOptions::new(qos(quality)).retain(retain),
                )
                .await
                .map_err(|error| Error::Request(error.to_string())),
            ClientInner::V5(client) => client
                .publish(
                    topic.to_owned(),
                    payload,
                    v5_publish_options(quality, retain, properties),
                )
                .await
                .map_err(|error| Error::Request(error.to_string())),
        }
    }

    pub async fn publish_tracked(
        &self,
        topic: &str,
        payload: Bytes,
        quality: QoS,
        retain: bool,
        properties: Option<domain::PublishProperties>,
    ) -> Result<PublishReceipt, Error> {
        self.validate_publish(topic, &payload, quality, properties.as_ref())?;
        let receipt = match &self.0 {
            ClientInner::V311(client) => client
                .publish_tracked(
                    topic.to_owned(),
                    payload,
                    mqtt311::PublishOptions::new(qos(quality)).retain(retain),
                )
                .await
                .map(PublishReceiptInner::V311)
                .map_err(|error| Error::Request(error.to_string()))?,
            ClientInner::V5(client) => client
                .publish_tracked(
                    topic.to_owned(),
                    payload,
                    v5_publish_options(quality, retain, properties),
                )
                .await
                .map(PublishReceiptInner::V5)
                .map_err(|error| Error::Request(error.to_string()))?,
        };
        Ok(PublishReceipt(receipt))
    }

    fn validate_publish(
        &self,
        topic: &str,
        payload: &[u8],
        quality: QoS,
        properties: Option<&domain::PublishProperties>,
    ) -> Result<(), Error> {
        // Compute the encoded size for the publish. MQTT
        // variable-length encoding consumes up to four bytes in the fixed header.
        let is_v5 = matches!(&self.0, ClientInner::V5(_));
        if !is_v5 && properties.is_some() {
            return Err(Error::InvalidProperties);
        }
        let mut property_bytes = 0usize;
        if let Some(p) = properties {
            if p.payload_format_indicator.is_some_and(|n| n > 1)
                || p.topic_alias == Some(0)
                || !p.subscription_identifiers.is_empty()
            {
                return Err(Error::InvalidProperties);
            }
            property_bytes = usize::from(p.payload_format_indicator.is_some()) * 2
                + usize::from(p.message_expiry_interval.is_some()) * 5
                + usize::from(p.topic_alias.is_some()) * 3;
            for text in p
                .content_type
                .iter()
                .map(String::as_str)
                .chain(p.response_topic.iter().map(|s| s.as_str()))
            {
                if text.len() > u16::MAX as usize || text.contains('\0') {
                    return Err(Error::InvalidProperties);
                }
                property_bytes = property_bytes
                    .checked_add(3 + text.len())
                    .ok_or(Error::PacketTooLarge)?;
            }
            if let Some(data) = &p.correlation_data {
                if data.len() > u16::MAX as usize {
                    return Err(Error::InvalidProperties);
                }
                property_bytes = property_bytes
                    .checked_add(3 + data.len())
                    .ok_or(Error::PacketTooLarge)?;
            }
            for (k, v) in &p.user_properties {
                if k.len() > u16::MAX as usize
                    || v.len() > u16::MAX as usize
                    || k.contains('\0')
                    || v.contains('\0')
                {
                    return Err(Error::InvalidProperties);
                }
                property_bytes = property_bytes
                    .checked_add(5 + k.len() + v.len())
                    .ok_or(Error::PacketTooLarge)?;
            }
        }
        if property_bytes > 268_435_455 {
            return Err(Error::PacketTooLarge);
        }
        let property_prefix = if property_bytes < 128 {
            1
        } else if property_bytes < 16_384 {
            2
        } else if property_bytes < 2_097_152 {
            3
        } else {
            4
        };
        let remaining = 2usize
            .checked_add(topic.len())
            .and_then(|n| n.checked_add(payload.len()))
            .and_then(|n| n.checked_add(if quality == QoS::AtMostOnce { 0 } else { 2 }))
            .and_then(|n| {
                n.checked_add(if is_v5 {
                    property_prefix + property_bytes
                } else {
                    0
                })
            })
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
        Ok(())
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
            ($c:expr, $e:expr, $m:ident, $variant:ident, $unsub:expr, $props:expr, $fallback:expr) => {{
                match $e
                    .poll()
                    .await
                    .map_err(|e| match e {
                        $m::ConnectionError::ConnectionRefused(
                            $m::ConnectReturnCode::BadUserNamePassword
                            | $m::ConnectReturnCode::NotAuthorized,
                        ) => Error::AuthenticationRejected,
                        other => $fallback(other),
                    })?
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
                        Event::Publish(Box::new(Publish {
                            properties: $props(&p)?,
                            topic: p.topic,
                            payload: p.payload,
                            qos: from_qos(p.qos),
                            retain: p.retain,
                            duplicate: p.dup,
                            acknowledgement,
                        }))
                    }
                    _ => Event::Other,
                }
            }};
        }
        // Client queue admission must happen outside the task that polls this
        // driver: a full bounded request queue needs this poller to drain it.
        Ok(match &mut self.inner {
            DriverInner::V311(c, e) => poll!(
                c,
                e,
                mqtt311,
                V311,
                |_: mqtt311::UnsubAck| true,
                |_: &mqtt311::Publish| -> Result<Option<domain::PublishProperties>, Error> {
                    Ok(None)
                },
                |error: mqtt311::ConnectionError| Error::Connection(error.to_string())
            ),
            DriverInner::V5(c, e) => poll!(
                c,
                e,
                mqtt5,
                V5,
                |ack: mqtt5::UnsubAck| !ack.reasons.is_empty()
                    && ack.reasons.iter().all(|r| matches!(
                        r,
                        mqtt5::UnsubAckReason::Success
                            | mqtt5::UnsubAckReason::NoSubscriptionExisted
                    )),
                properties_v5,
                |error: mqtt5::ConnectionError| match error {
                    mqtt5::ConnectionError::SessionStateMismatch {
                        clean_start: false,
                        session_present: true,
                    } => Error::PersistentSessionUnavailable,
                    other => Error::Connection(other.to_string()),
                }
            ),
        })
    }
}
