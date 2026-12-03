use agent_api::{Code, Error, Mode, Request, Response, ipc};
use app_core::{CoreHandle, agent};
use gpui_kit::*;
use serde_json::Value;
use std::{path::PathBuf, time::Duration};
use tokio::sync::oneshot;
use ui_gpui::{AgentEvent, AgentUi};
use uuid::Uuid;

type UiSender = async_channel::Sender<AgentEvent>;

pub struct Service {
    ui: UiSender,
    events: async_channel::Receiver<AgentEvent>,
    worker: std::thread::JoinHandle<()>,
}

impl Service {
    pub fn start(dir: PathBuf, core: CoreHandle) -> std::io::Result<Self> {
        let (ui, events) = async_channel::bounded(16);
        let sender = ui.clone();
        let worker = std::thread::Builder::new()
            .name("mqtt-agent".into())
            .spawn(move || {
                ipc::clear_stale_endpoint(&dir);
                match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime.block_on(serve(dir, core, sender)),
                    Err(error) => tracing::warn!(%error, "Unable to start local agent runtime"),
                }
            })?;
        Ok(Self { ui, events, worker })
    }

    pub fn events(&self) -> async_channel::Receiver<AgentEvent> {
        self.events.clone()
    }

    pub fn stop(self) {
        self.ui.close();
        if self.worker.join().is_err() {
            tracing::warn!("Local agent service stopped unexpectedly");
        }
    }
}

pub fn install(dir: PathBuf, events: async_channel::Receiver<AgentEvent>, cx: &mut App) {
    cx.set_global(AgentUi::new(dir));
    cx.spawn(async move |cx| {
        while let Ok(event) = events.recv().await {
            cx.update(|cx| AgentUi::dispatch(event, cx));
        }
    })
    .detach();
}

async fn serve(dir: PathBuf, core: CoreHandle, ui: UiSender) {
    let mut interval = tokio::time::interval(Duration::from_millis(250));
    let mut jobs = tokio::task::JoinSet::new();
    let mut listener = None;
    let mut next_bind = tokio::time::Instant::now();
    while !ui.is_closed() {
        tokio::select! {
            _ = interval.tick() => {
                match core.settings().await {
                    Ok(settings) if settings.agent_enabled && listener.is_none() && tokio::time::Instant::now() >= next_bind => {
                        match ipc::Listener::bind(dir.clone()).await {
                            Ok(bound) => listener = Some(bound),
                            Err(error) => { tracing::warn!(%error, "Unable to bind the local agent endpoint"); next_bind = tokio::time::Instant::now() + Duration::from_secs(3); }
                        }
                    }
                    Ok(settings) if !settings.agent_enabled && listener.is_some() => {
                        listener = None;
                        jobs.abort_all();
                        let _ = ui.try_send(AgentEvent::Revoke);
                    }
                    Err(app_core::CoreError::Stopped) => break,
                    _ => {}
                }
            }
            _ = jobs.join_next(), if !jobs.is_empty() => {}
            Ok(mut peer) = accept(listener.as_ref()), if listener.is_some() && jobs.len() < 8 => {
                let core = core.clone();
                let ui = ui.clone();
                let admitted = jobs.len() < 2;
                jobs.spawn(async move {
                    let Ok(request) = peer.request().await else { return; };
                    let result = if admitted {
                        let id = Uuid::new_v4();
                        let command = request.command();
                        let topic = request.target().and_then(|(_, topic)| topic).map(|topic| topic.chars().take(120).collect());
                        let _ = ui.try_send(AgentEvent::Start { id, command, topic });
                        let result = tokio::select! {
                            _ = peer.disconnected() => Err(Error::new(Code::PermissionDenied, "The agent disconnected.")),
                            result = handle(&core, &ui, request) => result,
                        };
                        let _ = ui.try_send(AgentEvent::Finish { id, code: result.as_ref().err().map(|err| err.code) });
                        result
                    } else { Err(Error::new(Code::Busy, "Two agent requests are already in progress; retry shortly.")) };
                    let _ = peer.respond(Response::new(Mode::Online, result)).await;
                });
            }
        }
    }
}

async fn accept(listener: Option<&ipc::Listener>) -> std::io::Result<ipc::Peer> {
    match listener {
        Some(listener) => listener.accept().await,
        None => std::future::pending().await,
    }
}

fn busy() -> Error {
    Error::new(Code::Busy, "The desktop window is unavailable; retry.")
}

async fn ui_call<T>(
    ui: &UiSender,
    event: impl FnOnce(oneshot::Sender<Result<T, Error>>) -> AgentEvent,
    seconds: u64,
) -> Result<T, Error> {
    let (reply, result) = oneshot::channel();
    ui.try_send(event(reply)).map_err(|_| busy())?;
    tokio::time::timeout(Duration::from_secs(seconds), result)
        .await
        .map_err(|_| {
            Error::new(
                Code::PermissionDenied,
                "The desktop did not approve or complete the request in time.",
            )
        })?
        .map_err(|_| busy())?
}

async fn handle(core: &CoreHandle, ui: &UiSender, request: Request) -> Result<Value, Error> {
    request.validate()?;
    if !core.settings().await?.agent_enabled {
        return Err(Error::new(
            Code::AgentDisabled,
            "Enable Agent Integration in desktop Settings first.",
        ));
    }
    match request {
        Request::Context => ui_call(ui, AgentEvent::Context, 2).await,
        Request::Watch {
            connection,
            filter,
            count,
            timeout_ms,
        } => agent::watch(core, connection, filter, count, timeout_ms).await,
        Request::Focus {
            connection,
            topic,
            window,
        } => {
            ui_call(
                ui,
                |reply| AgentEvent::Focus {
                    connection,
                    topic,
                    window,
                    reply: Some(reply),
                },
                5,
            )
            .await
        }
        request if request.is_write() => {
            let (id, _) = request
                .target()
                .ok_or_else(|| Error::invalid("Missing control target."))?;
            let target = agent::target(core, id).await?;
            ui_call(
                ui,
                |reply| AgentEvent::Approve {
                    target: target.clone(),
                    request: request.clone(),
                    reply,
                },
                60,
            )
            .await?;
            let result = agent::execute_control(core, target, request.clone()).await?;
            if let Request::Publish {
                connection, topic, ..
            }
            | Request::PublishBytes {
                connection, topic, ..
            } = request
            {
                let _ = ui.try_send(AgentEvent::Focus {
                    connection,
                    topic,
                    window: None,
                    reply: None,
                });
            }
            Ok(result)
        }
        request => agent::online_read(core, request).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_api::Permission;

    #[tokio::test]
    async fn authenticated_cli_requests_stay_read_only_until_desktop_approval() {
        let dir = tempfile::tempdir().unwrap();
        let core = CoreHandle::open(dir.path().into()).unwrap();
        let profile = serde_json::from_value(serde_json::json!({
            "id": Uuid::new_v4(), "name": "Agent test fixture", "protocol": "V311",
            "client_id": "agent-test", "transport": {"Tcp": {"host": "127.0.0.1", "port": 1}},
            "keep_alive_seconds": 30, "clean_start": true
        }))
        .unwrap();
        core.upsert_profile_with_password(profile, None)
            .await
            .unwrap();
        let connection = core.profiles().await.unwrap()[0].id;
        let mut settings = core.settings().await.unwrap();
        let service = Service::start(dir.path().into(), core.clone()).unwrap();
        let events = service.events();
        let error = ipc::call(dir.path(), &Request::Context)
            .await
            .err()
            .unwrap();
        assert_eq!(error.code, Code::AgentDisabled);

        settings.agent_enabled = true;
        core.set_settings(settings.clone()).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !dir.path().join("agent.endpoint").exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        let catalog = ipc::call(dir.path(), &Request::Connections)
            .await
            .unwrap()
            .data
            .unwrap();
        let mut keys = catalog["connections"][0]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>();
        keys.sort_unstable();
        assert_eq!(keys, ["id", "name", "state"]);
        let request = Request::Connect { connection };
        let error = ipc::call(dir.path(), &request)
            .await
            .unwrap()
            .error
            .unwrap();
        assert_eq!(error.code, Code::PermissionDenied);

        settings.agent_permission = Permission::Confirm;
        core.set_settings(settings).await.unwrap();
        let (result, ()) = tokio::join!(ipc::call(dir.path(), &request), async {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if let AgentEvent::Approve { target, request, reply } = events.recv().await.unwrap() {
                        assert_eq!(target.id(), connection);
                        assert!(matches!(request, Request::Connect { connection: id } if id == connection));
                        reply.send(Err(Error::new(Code::PermissionDenied, "Declined in test"))).unwrap();
                        break;
                    }
                }
            }).await.unwrap();
        });
        assert_eq!(result.unwrap().error.unwrap().message, "Declined in test");
        let bytes = vec![0xff, 0x00, 0x80];
        let request = Request::PublishBytes {
            connection,
            topic: serde_json::from_value(serde_json::json!("test/raw")).unwrap(),
            payload: bytes.clone(),
            qos: 1,
            retain: false,
        };
        let (result, ()) = tokio::join!(ipc::call(dir.path(), &request), async {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if let AgentEvent::Approve { target, request, reply } = events.recv().await.unwrap() {
                        assert_eq!(target.id(), connection);
                        assert!(matches!(request, Request::PublishBytes { payload, .. } if payload == bytes));
                        reply.send(Err(Error::new(Code::PermissionDenied, "Binary publish declined"))).unwrap();
                        break;
                    }
                }
            }).await.unwrap();
        });
        assert_eq!(
            result.unwrap().error.unwrap().message,
            "Binary publish declined"
        );
        assert_eq!(agent::connections(&core).await.unwrap()[0].state, "offline");
        core.shutdown().await.unwrap();
        service.stop();
        assert!(!dir.path().join("agent.endpoint").exists());
    }
}
