use super::*;

#[derive(Clone, PartialEq, Eq)]
pub struct Target {
    pub(crate) profile: Box<ConnectionProfile>,
    pub(crate) session: Option<u64>,
    pub(crate) revision: Option<Uuid>,
}

impl Target {
    pub fn id(&self) -> ConnectionId {
        self.profile.id
    }
    pub fn name(&self) -> &str {
        &self.profile.name
    }
    pub fn broker(&self) -> String {
        use domain::Transport;
        match &self.profile.transport {
            Transport::Tcp { host, port } => format!("mqtt://{host}:{port}"),
            Transport::Tls { host, port, .. } => format!("mqtts://{host}:{port}"),
            Transport::WebSocket { url } | Transport::SecureWebSocket { url, .. } => {
                url::Url::parse(url).ok().map_or_else(
                    || "WebSocket".into(),
                    |url| format!("{}{}", url.origin().ascii_serialization(), url.path()),
                )
            }
        }
    }
    pub fn same_profile(&self, other: &Self) -> bool {
        self.profile == other.profile && self.revision == other.revision
    }
}

pub(crate) struct PublishOptions {
    pub topic: TopicName,
    pub payload: Bytes,
    pub qos: QoS,
    pub retain: bool,
    pub properties: Option<domain::PublishProperties>,
}

pub async fn target(core: &CoreHandle, id: ConnectionId) -> Result<Target, Error> {
    core.agent_call(|reply| WorkerRequest::AgentTarget(id, reply))
        .await
        .map_err(error)
}

fn validate_target(request: &Request, approved: ConnectionId) -> Result<(), Error> {
    request.validate()?;
    if !request.is_write() || request.target().map(|(id, _)| id) != Some(approved) {
        return Err(Error::invalid(
            "Wrong control action for the approved profile.",
        ));
    }
    Ok(())
}

pub async fn execute_control(
    core: &CoreHandle,
    approved: Target,
    request: Request,
) -> Result<Value, Error> {
    let id = approved.id();
    validate_target(&request, id)?;
    let options = match request {
        Request::Connect { .. } => {
            core.connect_guarded(id, true, Some(approved)).await?;
            return Ok(json!({"status": "session_requested"}));
        }
        Request::Disconnect { .. } => {
            core.disconnect_guarded(id, Some(approved)).await?;
            return Ok(json!({"status": "disconnected"}));
        }
        Request::Publish {
            topic,
            payload,
            qos,
            retain,
            ..
        } => PublishOptions::new(topic, payload, qos, retain),
        Request::PublishBytes {
            topic,
            payload,
            qos,
            retain,
            ..
        } => PublishOptions::new(topic, payload, qos, retain),
        Request::ClearRetained { topic, .. } => PublishOptions::new(topic, Bytes::new(), 1, true),
        _ => return Err(Error::invalid("Unsupported control action.")),
    };
    let receipt = core.publish_guarded(id, options, Some(approved)).await?;
    use crate::PublishOutcome;
    match receipt.wait().await {
        PublishOutcome::Sent => Ok(json!({"status": "sent", "broker_acknowledged": false})),
        PublishOutcome::Acknowledged => {
            Ok(json!({"status": "acknowledged", "broker_acknowledged": true}))
        }
        PublishOutcome::NoMatchingSubscribers => {
            Ok(json!({"status": "no_matching_subscribers", "broker_acknowledged": true}))
        }
        PublishOutcome::BrokerRejected(reason) => Err(Error::new(
            Code::Connection,
            format!("The broker rejected the publish (reason {reason})."),
        )),
        PublishOutcome::TimedOut | PublishOutcome::Unconfirmed => Err(Error::new(
            Code::Connection,
            "The publish outcome is unknown. Do not retry automatically.",
        )),
    }
}

fn publish_qos(qos: u8) -> QoS {
    match qos {
        0 => QoS::AtMostOnce,
        1 => QoS::AtLeastOnce,
        _ => QoS::ExactlyOnce,
    }
}

impl PublishOptions {
    fn new(topic: TopicName, payload: impl Into<Bytes>, qos: u8, retain: bool) -> Self {
        Self {
            topic,
            payload: payload.into(),
            qos: publish_qos(qos),
            retain,
            properties: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_requires_a_write_for_the_approved_connection() {
        let connection = ConnectionId::new();
        let topic = TopicName::new("fixture").unwrap();
        for request in [
            Request::Connect { connection },
            Request::Disconnect { connection },
            Request::Publish {
                connection,
                topic: topic.clone(),
                payload: "test".into(),
                qos: 1,
                retain: false,
            },
            Request::PublishBytes {
                connection,
                topic: topic.clone(),
                payload: vec![0, 255],
                qos: 2,
                retain: false,
            },
            Request::ClearRetained {
                connection,
                topic: topic.clone(),
            },
        ] {
            assert!(validate_target(&request, connection).is_ok());
            assert!(validate_target(&request, ConnectionId::new()).is_err());
        }
        assert!(
            validate_target(
                &Request::Focus {
                    connection,
                    topic,
                    window: None
                },
                connection
            )
            .is_err()
        );
    }
}
