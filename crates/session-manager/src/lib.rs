//! Independent, bounded MQTT sessions. No UI or storage handles are held here.
use bytes::Bytes;
use domain::{
    ConnectionId, ConnectionProfile, IncomingMessage, ProtocolVersion, ProxyKind, QoS,
    Subscription, TopicFilter, TopicName, Transport,
};
use mqtt_adapter as mqtt;
pub use mqtt_adapter::{PublishOutcome, PublishReceipt};
use std::{
    collections::{BTreeMap, HashMap},
    num::NonZeroUsize,
    sync::Arc,
    time::Duration,
};
use thiserror::Error;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch},
    task::JoinHandle,
    time::{sleep, timeout},
};

/// A filter previously installed, or possibly installed after a lost reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalSubscription {
    pub filter: TopicFilter,
    pub qos: QoS,
    pub confirmed: bool,
}

#[derive(Clone, Copy, Debug, Error)]
#[error("subscription ownership could not be read or saved")]
pub struct SubscriptionJournalError;

/// The caller binds this journal to one saved broker and client identity.
/// Methods run on a blocking executor, outside the MQTT poller.
pub trait SubscriptionJournal: Send + Sync {
    fn load(&self) -> Result<Option<Vec<JournalSubscription>>, SubscriptionJournalError>;
    fn save(&self, subscriptions: &[JournalSubscription]) -> Result<(), SubscriptionJournalError>;
}

mod subscription_sync;
use subscription_sync::{SyncWork, Update as SubscriptionUpdate};

/// Secret bytes are supplied by the caller after credential-store/file access.
/// This value deliberately does not implement Debug or serialization.
#[derive(Clone, Default)]
pub struct SecretConnectOptions {
    pub password: Option<String>,
    pub proxy_password: Option<String>,
    pub ca_pem: Option<Vec<u8>>,
    pub client_certificate_pem: Option<Vec<u8>>,
    pub client_key_pem: Option<Vec<u8>>,
}
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub commands: NonZeroUsize,
    pub messages: NonZeroUsize,
    pub payload_bytes: NonZeroUsize,
    pub max_subscriptions: NonZeroUsize,
    pub max_payload_bytes: NonZeroUsize,
    pub mqtt_requests: NonZeroUsize,
    pub max_packet_bytes: NonZeroUsize,
    pub retry_initial: Duration,
    pub retry_max: Duration,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Connecting,
    Connected,
    Backoff,
    Backpressure,
    Stopped,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    pub authentication_rejected: bool,
    pub persistent_session_unavailable: bool,
    pub connection_attempts: u64,
    pub reconnects: u64,
    pub qos0_dropped: u64,
    pub unacknowledged_rejected: u64,
    pub oversized: u64,
    pub invalid_messages: u64,
    pub subscription_errors: u64,
    pub request_errors: u64,
    pub received_messages: u64,
    pub received_bytes: u64,
    /// Maximum queued message slots observed during this session.
    pub queue_high_water: usize,
    /// Maximum topic, payload and bounded property bytes held by in-flight envelopes.
    pub inflight_bytes_high_water: usize,
}
impl Default for Status {
    fn default() -> Self {
        Self {
            state: State::Connecting,
            authentication_rejected: false,
            persistent_session_unavailable: false,
            connection_attempts: 0,
            reconnects: 0,
            qos0_dropped: 0,
            unacknowledged_rejected: 0,
            oversized: 0,
            invalid_messages: 0,
            subscription_errors: 0,
            request_errors: 0,
            received_messages: 0,
            received_bytes: 0,
            queue_high_water: 0,
            inflight_bytes_high_water: 0,
        }
    }
}
#[derive(Debug, Error)]
pub enum Error {
    #[error("session limit reached")]
    Limit,
    #[error("subscription limit reached")]
    SubscriptionLimit,
    #[error("subscription ownership could not be read or saved")]
    SubscriptionJournal,
    #[error("broker rejected the subscription")]
    SubscriptionRejected,
    #[error("broker did not confirm the subscription change")]
    SubscriptionUnconfirmed,
    #[error("the session is reconciling subscriptions; retry when it finishes")]
    SubscriptionSyncBusy,
    #[error("session already exists")]
    Duplicate,
    #[error("invalid session limits")]
    InvalidLimits,
    #[error("unsupported configuration: {0}")]
    Unsupported(&'static str),
    #[error("incomplete credentials or certificate material")]
    MissingSecret,
    #[error("session is stopped or disconnected")]
    Disconnected,
    #[error("request could not be queued")]
    Request,
    #[error("acknowledgement could not be queued")]
    Acknowledgement,
    #[error("graceful disconnect could not be confirmed")]
    DisconnectFailed,
}

/// Incoming byte budget is held until this envelope is dropped or acknowledged.
/// The recipient must transfer accounting to its own bounded store before ACK.
pub struct ReceivedEnvelope {
    pub message: IncomingMessage,
    ack: Option<mqtt::Acknowledgement>,
    client: mqtt::Client,
    _permit: OwnedSemaphorePermit,
    reset: watch::Sender<u64>,
    status: watch::Sender<Status>,
    settled: bool,
}
impl ReceivedEnvelope {
    /// Call only after successful application ingestion. The token is consumed
    /// even on failure; failure requests a reconnect and never claims durability.
    pub async fn acknowledge(mut self) -> Result<(), Error> {
        if let Some(ack) = self.ack.take() {
            match timeout(Duration::from_secs(5), self.client.acknowledge(ack)).await {
                Ok(Ok(())) => {}
                _ => {
                    self.reset.send_modify(|n| *n = n.wrapping_add(1));
                    self.settled = true;
                    return Err(Error::Acknowledgement);
                }
            }
        }
        self.settled = true;
        Ok(())
    }
    /// Reject ingestion and reconnect without acknowledging QoS 1/2.
    pub fn reject(mut self) {
        if self.ack.is_some() {
            self.status.send_modify(|s| {
                s.unacknowledged_rejected = s.unacknowledged_rejected.saturating_add(1)
            });
            self.reset.send_modify(|n| *n = n.wrapping_add(1));
        } else {
            self.status
                .send_modify(|s| s.qos0_dropped = s.qos0_dropped.saturating_add(1));
        }
        self.settled = true;
    }
}
impl Drop for ReceivedEnvelope {
    fn drop(&mut self) {
        if !self.settled {
            if self.ack.is_some() {
                self.status.send_modify(|s| {
                    s.unacknowledged_rejected = s.unacknowledged_rejected.saturating_add(1)
                });
                self.reset.send_modify(|n| *n = n.wrapping_add(1));
            } else {
                self.status
                    .send_modify(|s| s.qos0_dropped = s.qos0_dropped.saturating_add(1));
            }
        }
    }
}

enum Command {
    Subscribe(Subscription, oneshot::Sender<Result<(), Error>>),
    Unsubscribe(TopicFilter, oneshot::Sender<Result<(), Error>>),
    Publish {
        topic: TopicName,
        payload: Bytes,
        qos: QoS,
        retain: bool,
        properties: Option<domain::PublishProperties>,
        result: oneshot::Sender<Result<PublishReceipt, Error>>,
        _permit: OwnedSemaphorePermit,
    },
}
#[derive(Clone)]
pub struct SessionHandle {
    commands: mpsc::Sender<Command>,
    stop: watch::Sender<bool>,
    pub status: watch::Receiver<Status>,
    outbound_budget: Arc<Semaphore>,
    max_payload_bytes: usize,
    outbound_capacity: usize,
    incoming_messages: mpsc::WeakSender<ReceivedEnvelope>,
    incoming_queue_capacity: usize,
    incoming_budget: Arc<Semaphore>,
    incoming_capacity: usize,
}
impl SessionHandle {
    pub fn incoming_queue_capacity(&self) -> usize {
        self.incoming_queue_capacity
    }
    /// Current queue slots and bytes held by queued or processing envelopes.
    pub fn incoming_occupancy(&self) -> (usize, usize) {
        (
            self.incoming_messages
                .upgrade()
                .map_or(0, |messages| messages.max_capacity() - messages.capacity()),
            self.incoming_capacity - self.incoming_budget.available_permits(),
        )
    }
    pub async fn subscribe(&self, subscription: Subscription) -> Result<(), Error> {
        let (tx, rx) = oneshot::channel();
        self.commands
            .send(Command::Subscribe(subscription, tx))
            .await
            .map_err(|_| Error::Disconnected)?;
        rx.await.map_err(|_| Error::Disconnected)?
    }
    pub async fn unsubscribe(&self, filter: TopicFilter) -> Result<(), Error> {
        let (tx, rx) = oneshot::channel();
        self.commands
            .send(Command::Unsubscribe(filter, tx))
            .await
            .map_err(|_| Error::Disconnected)?;
        rx.await.map_err(|_| Error::Disconnected)?
    }
    pub async fn publish(
        &self,
        topic: TopicName,
        payload: Bytes,
        qos: QoS,
        retain: bool,
    ) -> Result<(), Error> {
        self.publish_with_properties(topic, payload, qos, retain, None)
            .await
    }
    pub async fn publish_with_properties(
        &self,
        topic: TopicName,
        payload: Bytes,
        qos: QoS,
        retain: bool,
        properties: Option<domain::PublishProperties>,
    ) -> Result<(), Error> {
        self.publish_tracked(topic, payload, qos, retain, properties)
            .await
            .map(|_| ())
    }

    /// Returns after queue admission. Wait on the receipt outside the actor.
    pub async fn publish_tracked(
        &self,
        topic: TopicName,
        payload: Bytes,
        qos: QoS,
        retain: bool,
        properties: Option<domain::PublishProperties>,
    ) -> Result<PublishReceipt, Error> {
        if payload.len() > self.max_payload_bytes {
            return Err(Error::InvalidLimits);
        }
        let accounted = payload
            .len()
            .checked_add(bounded_properties_size(properties.as_ref())?)
            .ok_or(Error::InvalidLimits)?;
        if accounted > self.outbound_capacity {
            return Err(Error::InvalidLimits);
        }
        let permits = u32::try_from(accounted).map_err(|_| Error::InvalidLimits)?;
        let permit = self
            .outbound_budget
            .clone()
            .acquire_many_owned(permits)
            .await
            .map_err(|_| Error::Disconnected)?;
        let (tx, rx) = oneshot::channel();
        self.commands
            .send(Command::Publish {
                topic,
                payload,
                qos,
                retain,
                properties,
                result: tx,
                _permit: permit,
            })
            .await
            .map_err(|_| Error::Disconnected)?;
        rx.await.map_err(|_| Error::Disconnected)?
    }
    pub fn stop(&self) {
        self.stop.send_replace(true);
    }
}
struct Entry {
    handle: SessionHandle,
    task: JoinHandle<Result<(), Error>>,
}
pub struct SessionManager {
    max: NonZeroUsize,
    entries: HashMap<ConnectionId, Entry>,
}
impl SessionManager {
    #[must_use]
    pub fn new(max: NonZeroUsize) -> Self {
        Self {
            max,
            entries: HashMap::new(),
        }
    }
    pub fn start(
        &mut self,
        profile: ConnectionProfile,
        secret: SecretConnectOptions,
        limits: Limits,
        subscriptions: Vec<Subscription>,
    ) -> Result<(SessionHandle, mpsc::Receiver<ReceivedEnvelope>), Error> {
        self.start_inner(profile, secret, limits, subscriptions, None, true)
    }

    pub fn start_with_subscription_journal(
        &mut self,
        profile: ConnectionProfile,
        secret: SecretConnectOptions,
        limits: Limits,
        subscriptions: Vec<Subscription>,
        journal: Arc<dyn SubscriptionJournal>,
    ) -> Result<(SessionHandle, mpsc::Receiver<ReceivedEnvelope>), Error> {
        self.start_inner(profile, secret, limits, subscriptions, Some(journal), true)
    }

    /// End a failed first connection attempt, but retry after a successful CONNACK.
    pub fn start_interactive(
        &mut self,
        profile: ConnectionProfile,
        secret: SecretConnectOptions,
        limits: Limits,
        subscriptions: Vec<Subscription>,
        journal: Arc<dyn SubscriptionJournal>,
    ) -> Result<(SessionHandle, mpsc::Receiver<ReceivedEnvelope>), Error> {
        self.start_inner(profile, secret, limits, subscriptions, Some(journal), false)
    }

    fn start_inner(
        &mut self,
        profile: ConnectionProfile,
        secret: SecretConnectOptions,
        limits: Limits,
        subscriptions: Vec<Subscription>,
        journal: Option<Arc<dyn SubscriptionJournal>>,
        retry_initial_failure: bool,
    ) -> Result<(SessionHandle, mpsc::Receiver<ReceivedEnvelope>), Error> {
        self.entries.retain(|_, e| !e.task.is_finished());
        if self.entries.contains_key(&profile.id) {
            return Err(Error::Duplicate);
        }
        if self.entries.len() >= self.max.get() {
            return Err(Error::Limit);
        }
        if subscriptions.len() > limits.max_subscriptions.get() {
            return Err(Error::SubscriptionLimit);
        }
        if limits.payload_bytes.get() > u32::MAX as usize
            || limits.max_payload_bytes > limits.payload_bytes
            || limits.retry_initial.is_zero()
            || limits.retry_max < limits.retry_initial
        {
            return Err(Error::InvalidLimits);
        }
        let options = adapter_options(&profile, secret, limits)?;
        let (initial_client, initial_driver) =
            mqtt::build(options.clone()).map_err(|_| Error::Unsupported("invalid MQTT options"))?;
        let (commands, command_rx) = mpsc::channel(limits.commands.get());
        let (messages, message_rx) = mpsc::channel(limits.messages.get());
        let incoming_budget = Arc::new(Semaphore::new(limits.payload_bytes.get()));
        let (stop, stop_rx) = watch::channel(false);
        let (status_tx, status) = watch::channel(Status::default());
        let (reset, reset_rx) = watch::channel(0u64);
        let handle = SessionHandle {
            commands,
            stop,
            status,
            outbound_budget: Arc::new(Semaphore::new(limits.payload_bytes.get())),
            max_payload_bytes: limits.max_payload_bytes.get(),
            outbound_capacity: limits.payload_bytes.get(),
            incoming_messages: messages.downgrade(),
            incoming_queue_capacity: limits.messages.get(),
            incoming_budget: incoming_budget.clone(),
            incoming_capacity: limits.payload_bytes.get(),
        };
        let id = profile.id;
        let journal = journal.filter(|_| profile.protocol == ProtocolVersion::V311);
        let task = tokio::spawn(run(
            options,
            limits,
            subscriptions,
            command_rx,
            messages,
            incoming_budget,
            stop_rx,
            status_tx,
            reset,
            reset_rx,
            initial_client,
            initial_driver,
            journal,
            retry_initial_failure,
        ));
        self.entries.insert(
            id,
            Entry {
                handle: handle.clone(),
                task,
            },
        );
        Ok((handle, message_rx))
    }
    pub async fn stop(&mut self, id: ConnectionId) -> Result<(), Error> {
        let entry = self.entries.get_mut(&id).ok_or(Error::Disconnected)?;
        entry.handle.stop();
        // Keep the entry on timeout. Blocking journal commits are not
        // cancellable; a new actor must not start until this one has retired.
        let result = timeout(Duration::from_secs(5), &mut entry.task)
            .await
            .map_err(|_| Error::DisconnectFailed)?;
        self.entries.remove(&id);
        result.unwrap_or(Err(Error::DisconnectFailed))
    }
}
impl Drop for SessionManager {
    fn drop(&mut self) {
        for entry in self.entries.values() {
            entry.handle.stop();
        }
    }
}

fn adapter_qos(q: QoS) -> mqtt::QoS {
    match q {
        QoS::AtMostOnce => mqtt::QoS::AtMostOnce,
        QoS::AtLeastOnce => mqtt::QoS::AtLeastOnce,
        QoS::ExactlyOnce => mqtt::QoS::ExactlyOnce,
    }
}
fn domain_qos(q: mqtt::QoS) -> QoS {
    match q {
        mqtt::QoS::AtMostOnce => QoS::AtMostOnce,
        mqtt::QoS::AtLeastOnce => QoS::AtLeastOnce,
        mqtt::QoS::ExactlyOnce => QoS::ExactlyOnce,
    }
}
// Bound metadata before it can enter the count-bounded command queue.
fn bounded_properties_size(p: Option<&domain::PublishProperties>) -> Result<usize, Error> {
    let Some(p) = p else {
        return Ok(0);
    };
    if p.user_properties.len() > 256 || p.subscription_identifiers.len() > 256 {
        return Err(Error::InvalidLimits);
    }
    let mut total = 32usize;
    for s in p
        .content_type
        .iter()
        .map(String::as_str)
        .chain(p.response_topic.iter().map(|t| t.as_str()))
        .chain(
            p.user_properties
                .iter()
                .flat_map(|(k, v)| [k.as_str(), v.as_str()]),
        )
    {
        total = total
            .checked_add(s.len())
            .and_then(|n| n.checked_add(8))
            .ok_or(Error::InvalidLimits)?;
    }
    total = total
        .checked_add(p.correlation_data.as_ref().map_or(0, Vec::len))
        .and_then(|n| n.checked_add(p.subscription_identifiers.len() * 4))
        .ok_or(Error::InvalidLimits)?;
    if total > 65_536 {
        return Err(Error::InvalidLimits);
    }
    Ok(total)
}
fn adapter_options(
    profile: &ConnectionProfile,
    secret: SecretConnectOptions,
    limits: Limits,
) -> Result<mqtt::Options, Error> {
    if profile.password.is_some() != secret.password.is_some() {
        return Err(Error::MissingSecret);
    }
    let credentials = match (&profile.username, secret.password) {
        (Some(u), Some(p)) => Some((u.clone(), p)),
        (None, None) => None,
        _ => {
            return Err(Error::Unsupported(
                "username-only or password-only authentication",
            ));
        }
    };
    let tls = |config: &domain::TlsOptions| -> Result<mqtt::Tls, Error> {
        if config.key_passphrase.is_some() {
            return Err(Error::Unsupported("encrypted private keys"));
        }
        if config.ca_certificate.is_some() != secret.ca_pem.is_some()
            || config.client_certificate.is_some() != secret.client_certificate_pem.is_some()
            || config.client_key.is_some() != secret.client_key_pem.is_some()
        {
            return Err(Error::MissingSecret);
        }
        if !profile.validate_certificate {
            let identity = match (&secret.client_certificate_pem, &secret.client_key_pem) {
                (None, None) => None,
                (Some(cert), Some(key)) => Some((cert.clone(), key.clone())),
                _ => {
                    return Err(Error::Unsupported(
                        "client certificate requires a matching key",
                    ));
                }
            };
            return Ok(mqtt::Tls::SkipServerValidation {
                client_identity_pem: identity,
            });
        }
        match (
            &secret.ca_pem,
            &secret.client_certificate_pem,
            &secret.client_key_pem,
        ) {
            (None, None, None) => Ok(mqtt::Tls::PlatformRoots),
            (None, Some(cert), Some(key)) => Ok(mqtt::Tls::PlatformRootsWithIdentity {
                client_identity_pem: (cert.clone(), key.clone()),
            }),
            (Some(ca), None, None) => Ok(mqtt::Tls::Custom {
                ca_pem: ca.clone(),
                client_identity_pem: None,
            }),
            (Some(ca), Some(cert), Some(key)) => Ok(mqtt::Tls::Custom {
                ca_pem: ca.clone(),
                client_identity_pem: Some((cert.clone(), key.clone())),
            }),
            _ => Err(Error::Unsupported(
                "client certificate requires a matching key",
            )),
        }
    };
    let transport = match &profile.transport {
        Transport::Tcp { host, port } => mqtt::Transport::Tcp {
            host: host.clone(),
            port: *port,
        },
        Transport::Tls { host, port, tls: t } => mqtt::Transport::Tls {
            host: host.clone(),
            port: *port,
            tls: tls(t)?,
        },
        Transport::WebSocket { url } => mqtt::Transport::WebSocket { url: url.clone() },
        Transport::SecureWebSocket { url, tls: t } => mqtt::Transport::SecureWebSocket {
            url: url.clone(),
            tls: tls(t)?,
        },
    };
    let proxy = profile
        .proxy
        .as_ref()
        .map(|p| {
            if p.kind == ProxyKind::Socks5 {
                return Err(Error::Unsupported("SOCKS5 proxy"));
            }
            if p.password.is_some() != secret.proxy_password.is_some() {
                return Err(Error::MissingSecret);
            }
            let credentials = match (&p.username, &secret.proxy_password) {
                (None, None) => None,
                (Some(u), Some(p)) => Some((u.clone(), p.clone())),
                _ => return Err(Error::MissingSecret),
            };
            Ok(mqtt::Proxy {
                host: p.host.clone(),
                port: p.port,
                secure: p.kind == ProxyKind::Https,
                credentials,
            })
        })
        .transpose()?;
    if profile
        .will
        .as_ref()
        .is_some_and(|will| will.payload.len() > 16 * 1024)
    {
        return Err(Error::Unsupported("Will payload exceeds 16 KiB"));
    }
    Ok(mqtt::Options {
        will: profile.will.as_ref().map(|will| mqtt::Will {
            topic: will.topic.as_str().to_owned(),
            payload: Bytes::copy_from_slice(will.payload.as_bytes()),
            qos: adapter_qos(will.qos),
            retain: will.retain,
        }),
        protocol: match profile.protocol {
            ProtocolVersion::V311 => mqtt::Protocol::V311,
            ProtocolVersion::V5 => mqtt::Protocol::V5,
        },
        client_id: profile.client_id.clone(),
        transport,
        credentials,
        proxy,
        keep_alive_seconds: profile.keep_alive_seconds,
        capacity: limits.mqtt_requests,
        max_packet_bytes: limits.max_packet_bytes,
        manual_ack: true,
        clean_start: profile.clean_start,
        session_expiry_seconds: profile.session_expiry_seconds,
    })
}

// Only one task polls the driver. It never awaits application queue admission or
// client request capacity, so ACK/publish work cannot self-deadlock the poller.
struct DriveContext {
    budget: Arc<Semaphore>,
    messages: mpsc::Sender<ReceivedEnvelope>,
    connected: mpsc::Sender<bool>,
    status: watch::Sender<Status>,
    reset: watch::Sender<u64>,
    limits: Limits,
}

type PendingSubscription = (SyncWork, Option<oneshot::Sender<Result<(), Error>>>);
async fn drive(
    mut driver: mqtt::Driver,
    client: mqtt::Client,
    context: DriveContext,
) -> (mqtt::Driver, bool) {
    let DriveContext {
        budget,
        messages,
        connected,
        status,
        reset,
        limits,
    } = context;
    loop {
        let event = driver.poll().await;
        match event {
            Ok(mqtt::Event::Connected { session_present }) => {
                status.send_modify(|s| {
                    s.state = State::Connected;
                    if s.connection_attempts > 1 {
                        s.reconnects = s.reconnects.saturating_add(1);
                    }
                });
                if connected.try_send(session_present).is_err() {
                    break;
                }
            }
            Ok(mqtt::Event::Disconnected) => return (driver, true),
            Ok(
                mqtt::Event::Subscribed { accepted: false }
                | mqtt::Event::Unsubscribed { accepted: false },
            ) => {
                status.send_modify(|status| {
                    status.subscription_errors = status.subscription_errors.saturating_add(1)
                });
            }
            Ok(mqtt::Event::Publish(p)) => {
                let p = *p;
                status.send_modify(|s| {
                    s.received_messages = s.received_messages.saturating_add(1);
                    s.received_bytes = s.received_bytes.saturating_add(p.payload.len() as u64);
                });
                let qos = domain_qos(p.qos);
                let too_large = p.payload.len() > limits.max_payload_bytes.get();
                let name = std::str::from_utf8(&p.topic)
                    .ok()
                    .and_then(|s| TopicName::new(s).ok());
                let metadata_size = bounded_properties_size(p.properties.as_ref());
                let accounted = metadata_size
                    .as_ref()
                    .ok()
                    .and_then(|n| p.payload.len().checked_add(*n)?.checked_add(p.topic.len()));
                let permit = accounted
                    .and_then(|n| u32::try_from(n).ok())
                    .and_then(|n| budget.clone().try_acquire_many_owned(n).ok());
                if too_large || name.is_none() || permit.is_none() {
                    status.send_modify(|s| {
                        s.state = State::Backpressure;
                        if too_large {
                            s.oversized = s.oversized.saturating_add(1);
                        }
                        if name.is_none() {
                            s.invalid_messages = s.invalid_messages.saturating_add(1);
                        }
                        if qos == QoS::AtMostOnce {
                            s.qos0_dropped = s.qos0_dropped.saturating_add(1);
                        } else {
                            s.unacknowledged_rejected = s.unacknowledged_rejected.saturating_add(1);
                        }
                    });
                    reset.send_modify(|n| *n = n.wrapping_add(1));
                    break;
                }
                let envelope = ReceivedEnvelope {
                    message: IncomingMessage {
                        topic: name.expect("checked"),
                        payload: p.payload,
                        qos,
                        retain: p.retain,
                        duplicate: p.duplicate,
                        properties: p.properties,
                    },
                    ack: p.acknowledgement,
                    client: client.clone(),
                    _permit: permit.expect("checked"),
                    reset: reset.clone(),
                    status: status.clone(),
                    settled: false,
                };
                match messages.try_reserve() {
                    Ok(slot) => {
                        let queued = messages.max_capacity() - messages.capacity();
                        let bytes = limits.payload_bytes.get() - budget.available_permits();
                        status.send_modify(|s| {
                            s.queue_high_water = s.queue_high_water.max(queued);
                            s.inflight_bytes_high_water = s.inflight_bytes_high_water.max(bytes);
                        });
                        slot.send(envelope);
                    }
                    Err(_) => {
                        status.send_modify(|s| s.state = State::Backpressure);
                        reset.send_modify(|n| *n = n.wrapping_add(1));
                        break;
                    }
                }
            }
            Ok(_) => {}
            Err(mqtt::Error::AuthenticationRejected) => {
                status.send_modify(|s| s.authentication_rejected = true);
                break;
            }
            Err(mqtt::Error::PersistentSessionUnavailable) => {
                status.send_modify(|s| s.persistent_session_unavailable = true);
                break;
            }
            Err(_) => break,
        }
    }
    (driver, false)
}

#[allow(clippy::too_many_arguments)]
async fn run(
    options: mqtt::Options,
    limits: Limits,
    initial: Vec<Subscription>,
    mut commands: mpsc::Receiver<Command>,
    messages: mpsc::Sender<ReceivedEnvelope>,
    budget: Arc<Semaphore>,
    mut stop: watch::Receiver<bool>,
    status: watch::Sender<Status>,
    reset: watch::Sender<u64>,
    mut reset_rx: watch::Receiver<u64>,
    mut client: mqtt::Client,
    mut driver: mqtt::Driver,
    journal: Option<Arc<dyn SubscriptionJournal>>,
    retry_initial_failure: bool,
) -> Result<(), Error> {
    let mut subscriptions: BTreeMap<TopicFilter, QoS> =
        initial.into_iter().map(|s| (s.filter, s.qos)).collect();
    let mut backoff = limits.retry_initial;
    let mut first = true;
    let mut ever_connected = false;
    let mut stop_result = Ok(());
    'session: loop {
        if *stop.borrow() {
            break;
        }
        status.send_modify(|s| {
            s.state = State::Connecting;
            s.connection_attempts = s.connection_attempts.saturating_add(1);
        });
        let (connected, mut connections) = mpsc::channel(1);
        let mut poller = tokio::spawn(drive(
            driver,
            client.clone(),
            DriveContext {
                budget: budget.clone(),
                messages: messages.clone(),
                connected,
                status: status.clone(),
                reset: reset.clone(),
                limits,
            },
        ));
        let mut reset_connection = false;
        let mut sync: Option<PendingSubscription> = None;
        // Never apply a journal operation before the broker tells us whether
        // it resumed the session. That decision supersedes the saved state.
        let mut connected = journal.is_none();
        loop {
            tokio::select! {
                _ = stop.changed() => {
                    if let Some((work, _)) = sync.take() {
                        work.finish().await;
                    }
                    let sent = matches!(timeout(Duration::from_secs(1), client.disconnect()).await, Ok(Ok(())));
                    let completed = if sent {
                        matches!(timeout(Duration::from_secs(2), &mut poller).await, Ok(Ok((_, true))))
                    } else { false };
                    if !completed {
                        poller.abort();
                        stop_result = Err(Error::DisconnectFailed);
                    }
                    break 'session;
                }
                _ = reset_rx.changed() => { reset_connection = true; break; }
                event = connections.recv() => match event {
                    Some(session_present) => {
                        ever_connected = true;
                        connected = true;
                        backoff = limits.retry_initial;
                        if let Some(journal) = &journal {
                            // Do not journal transient clean-session subscriptions.
                            // The broker did discard the earlier persistent session.
                            let update = if options.clean_start {
                                SubscriptionUpdate::Clean
                            } else {
                                SubscriptionUpdate::Reconnect { session_present, desired: subscriptions.clone() }
                            };
                            sync = Some((SyncWork::start(client.clone(), journal.clone(), update, limits.max_subscriptions.get()), None));
                        }
                        if options.clean_start || (journal.is_none() && !session_present) {
                            for (filter, qos) in &subscriptions {
                                if timeout(Duration::from_secs(2), client.subscribe(filter.as_str(), adapter_qos(*qos))).await.map_or(true, |r| r.is_err()) { status.send_modify(|s| s.subscription_errors = s.subscription_errors.saturating_add(1)); break; }
                            }
                        }
                    }
                    None => break,
                },
                outcome = async {
                    match &mut sync {
                        Some((work, _)) => (&mut work.task).await,
                        None => std::future::pending().await,
                    }
                }, if sync.is_some() => {
                    let outcome = outcome.unwrap_or(Err(Error::SubscriptionUnconfirmed));
                    // Rejected SUBACKs are also counted by the MQTT poller.
                    if outcome.as_ref().is_err_and(|err| !matches!(err, Error::SubscriptionRejected)) {
                        status.send_modify(|s| s.subscription_errors = s.subscription_errors.saturating_add(1));
                    }
                    if let Some((_, Some(reply))) = sync.take() {
                        let _ = reply.send(outcome);
                    }
                },
                command = commands.recv() => match command {
                    Some(Command::Subscribe(sub, result)) => {
                        if !options.clean_start && journal.is_some() && (!connected || sync.is_some()) {
                            let _ = result.send(Err(Error::SubscriptionSyncBusy));
                            continue;
                        }
                        if !subscriptions.contains_key(&sub.filter) && subscriptions.len() >= limits.max_subscriptions.get() { let _ = result.send(Err(Error::SubscriptionLimit)); continue; }
                        subscriptions.insert(sub.filter.clone(), sub.qos);
                        if let Some(journal) = journal.as_ref().filter(|_| !options.clean_start) {
                            sync = Some((SyncWork::start(client.clone(), journal.clone(), SubscriptionUpdate::Subscribe(sub), limits.max_subscriptions.get()), Some(result)));
                            continue;
                        }
                        let sent = timeout(Duration::from_secs(2), client.subscribe(sub.filter.as_str(), adapter_qos(sub.qos))).await;
                        let _ = result.send(if matches!(sent, Ok(Ok(()))) { Ok(()) } else { Err(Error::Request) });
                    }
                    Some(Command::Unsubscribe(filter, result)) => {
                        if !options.clean_start && journal.is_some() && (!connected || sync.is_some()) {
                            let _ = result.send(Err(Error::SubscriptionSyncBusy));
                            continue;
                        }
                        subscriptions.remove(&filter);
                        if let Some(journal) = journal.as_ref().filter(|_| !options.clean_start) {
                            sync = Some((SyncWork::start(client.clone(), journal.clone(), SubscriptionUpdate::Unsubscribe(filter), limits.max_subscriptions.get()), Some(result)));
                            continue;
                        }
                        let sent = timeout(Duration::from_secs(2), client.unsubscribe(filter.as_str())).await;
                        let _ = result.send(if matches!(sent, Ok(Ok(()))) { Ok(()) } else { Err(Error::Request) });
                    }
                    Some(Command::Publish { topic, payload, qos, retain, properties, result, _permit }) => {
                        let receipt = timeout(Duration::from_secs(2), client.publish_tracked(topic.as_str(), payload, adapter_qos(qos), retain, properties)).await;
                        let _ = result.send(match receipt {
                            Ok(Ok(receipt)) => Ok(receipt),
                            _ => {
                                status.send_modify(|s| s.request_errors = s.request_errors.saturating_add(1));
                                Err(Error::Request)
                            }
                        });
                    }
                    None => { poller.abort(); break 'session; }
                },
            }
        }
        if let Some((work, _)) = sync.take() {
            work.finish().await;
        }
        if reset_connection {
            poller.abort();
            let _ = poller.await;
            // Rebuilding closes the transport and invalidates old ACK tokens.
            // Broker redelivery depends on session settings and broker behavior.
            match mqtt::build(options.clone()) {
                Ok(pair) => {
                    client = pair.0;
                    driver = pair.1;
                }
                Err(_) => break,
            }
        } else {
            match (&mut poller).await {
                Ok((returned, _)) => driver = returned,
                Err(_) => break,
            }
        }
        ever_connected |= connections.try_recv().is_ok();
        if (!retry_initial_failure && !ever_connected)
            || status.borrow().authentication_rejected
            || status.borrow().persistent_session_unavailable
        {
            break;
        }
        if !first || status.borrow().state != State::Backpressure {
            status.send_modify(|s| s.state = State::Backoff);
        }
        first = false;
        tokio::select! { _ = stop.changed() => break, _ = sleep(backoff) => {} }
        backoff = backoff.saturating_mul(2).min(limits.retry_max);
    }
    status.send_modify(|s| s.state = State::Stopped);
    stop_result
}
