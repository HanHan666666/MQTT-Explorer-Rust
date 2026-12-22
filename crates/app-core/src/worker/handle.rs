use super::*;

impl CoreHandle {
    pub fn default_directory() -> Result<PathBuf, CoreError> {
        let dirs = directories::ProjectDirs::from("org", crate::APP_SLUG, crate::APP_NAME)
            .ok_or(CoreError::Configuration)?;
        Ok(dirs.data_dir().to_path_buf())
    }
    pub fn open_default() -> Result<Self, CoreError> {
        Self::open(Self::default_directory()?)
    }
    /// Share sessions and storage, but keep each window's filtered tree independent.
    pub fn for_window(&self) -> Self {
        Self {
            view: Arc::new(uuid::Uuid::new_v4()),
            ..self.clone()
        }
    }
    /// Startup opens databases on a newly created worker. Invoke away from the UI thread.
    pub fn open(data_dir: PathBuf) -> Result<Self, CoreError> {
        Self::open_with_profile_setup(data_dir, false)
    }
    pub fn open_desktop(data_dir: PathBuf) -> Result<Self, CoreError> {
        Self::open_with_profile_setup(data_dir, true)
    }
    fn open_with_profile_setup(
        data_dir: PathBuf,
        initialize_profiles: bool,
    ) -> Result<Self, CoreError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|_| CoreError::Stopped)?;
        let decoder =
            decoder::DecoderPool::new(2, 72 * 1024 * 1024).map_err(|_| CoreError::Decode)?;
        let runtime_handle = runtime.handle().clone();
        let export_slot = Arc::new(Semaphore::new(1));
        let worker_export_slot = export_slot.clone();
        let (stop, stop_rx) = tokio::sync::watch::channel(false);
        let (agent_events, _) = tokio::sync::broadcast::channel(128);
        let worker_events = agent_events.clone();
        let (tx, rx) = mpsc::channel(128);
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        let sender = tx.downgrade();
        std::thread::Builder::new()
            .name("mqtt-core".into())
            .spawn(move || {
                let result = Worker::open(
                    data_dir,
                    sender,
                    runtime,
                    worker_export_slot,
                    initialize_profiles,
                    worker_events,
                );
                match result {
                    Ok(mut worker) => {
                        let _ = ready_tx.send(Ok(()));
                        let shutdown = worker.run(rx, stop_rx);
                        // Release SQLite connections and the runtime before
                        // reporting that shutdown is complete.
                        drop(worker);
                        if let Some((reply, result)) = shutdown {
                            let _ = reply.send(result);
                        }
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                }
            })
            .map_err(|_| CoreError::Stopped)?;
        ready_rx.recv().map_err(|_| CoreError::Stopped)??;
        Ok(Self {
            view: Arc::new(uuid::Uuid::new_v4()),
            tx,
            decoder,
            agent_events,
            publish_budget: Arc::new(Semaphore::new(32 * 1024 * 1024)),
            runtime: runtime_handle,
            _owner: Arc::new(Owner { stop }),
            requests: Arc::new(Semaphore::new(128)),
            decode_slots: Arc::new(Semaphore::new(2)),
            chart_sample_slot: Arc::new(Semaphore::new(1)),
            list_preview_slot: Arc::new(Semaphore::new(1)),
            read_budget: Arc::new(Semaphore::new(32 * 1024 * 1024)),
            export_slot,
        })
    }
    fn admission(&self) -> Result<OwnedSemaphorePermit, CoreError> {
        self.requests
            .clone()
            .try_acquire_owned()
            .map_err(|_| CoreError::Busy)
    }
    pub(super) fn send(&self, req: Request) -> Result<(), CoreError> {
        self.tx.try_send(req).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => CoreError::Busy,
            mpsc::error::TrySendError::Closed(_) => CoreError::Stopped,
        })
    }
    pub(crate) async fn agent_call<T>(
        &self,
        request: impl FnOnce(Reply<T>) -> Request,
    ) -> Result<T, CoreError> {
        let _admission = self.admission()?;
        let (send, receive) = oneshot::channel();
        self.send(request(send))?;
        receive.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn profiles(&self) -> Result<Vec<ConnectionProfile>, CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Profiles(tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn upsert_profile_with_password(
        &self,
        p: ConnectionProfile,
        password: Option<String>,
    ) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Upsert(p, password, None, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?.map(|_| ())
    }
    /// Reject a stale editor before touching credentials or persistent configuration.
    pub async fn save_profile_edit(
        &self,
        profile: ConnectionProfile,
        password: Option<String>,
        original: Option<ConnectionProfile>,
        original_filters: Vec<Subscription>,
        filters: Vec<Subscription>,
    ) -> Result<ConnectionProfile, CoreError> {
        self.save_profile_edit_with_password_clear(
            profile,
            password,
            original,
            original_filters,
            filters,
            false,
        )
        .await
    }
    /// Save an editor draft and optionally detach its saved broker password.
    pub async fn save_profile_edit_with_password_clear(
        &self,
        profile: ConnectionProfile,
        password: Option<String>,
        original: Option<ConnectionProfile>,
        original_filters: Vec<Subscription>,
        filters: Vec<Subscription>,
        clear_password: bool,
    ) -> Result<ConnectionProfile, CoreError> {
        let _admission = self.admission()?;
        if clear_password && password.as_ref().is_some_and(|s| !s.is_empty()) {
            return Err(CoreError::Credential);
        }
        for set in [&original_filters, &filters] {
            if set.len() > crate::config::MAX_SUBSCRIPTIONS
                || set
                    .iter()
                    .map(|sub| sub.filter.as_str().len())
                    .sum::<usize>()
                    > crate::config::MAX_JSON_BYTES
            {
                return Err(CoreError::Configuration);
            }
        }
        let (tx, rx) = oneshot::channel();
        self.send(Request::Upsert(
            profile,
            password,
            Some(Box::new(ProfileEdit {
                original,
                original_filters,
                filters,
                clear_password,
            })),
            tx,
        ))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn delete_profile(&self, id: ConnectionId) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Delete(id, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn settings(&self) -> Result<AppSettings, CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Settings(tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn set_settings(&self, s: AppSettings) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::SetSettings(None, s, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?.map(|_| ())
    }
    pub async fn save_preferences(
        &self,
        base: AppSettings,
        edited: AppSettings,
    ) -> Result<AppSettings, CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::SetSettings(Some(base), edited, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn connect(&self, id: ConnectionId) -> Result<(), CoreError> {
        self.request_connect(id, false).await
    }
    /// Start or join a session for the connection editor. A new session does not
    /// retry until it has successfully connected once.
    pub async fn connect_interactive(&self, id: ConnectionId) -> Result<(), CoreError> {
        self.request_connect(id, true).await
    }
    async fn request_connect(&self, id: ConnectionId, interactive: bool) -> Result<(), CoreError> {
        self.connect_guarded(id, interactive, None).await
    }
    pub(crate) async fn connect_guarded(
        &self,
        id: ConnectionId,
        interactive: bool,
        target: Option<crate::agent::Target>,
    ) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Connect(id, interactive, target, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn disconnect(&self, id: ConnectionId) -> Result<(), CoreError> {
        self.disconnect_guarded(id, None).await
    }
    pub(crate) async fn disconnect_guarded(
        &self,
        id: ConnectionId,
        target: Option<crate::agent::Target>,
    ) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Disconnect(id, target, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// List the saved desired subscriptions, including when the profile is disconnected.
    /// Broker acceptance is reported separately in session status.
    pub async fn subscriptions(&self, id: ConnectionId) -> Result<Vec<Subscription>, CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Subscriptions(id, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// Atomically replaces the saved desired subscriptions. An active session
    /// is unchanged. Saved filters are sent on a fresh session. A resumed MQTT
    /// 3.1.1 session also reconciles subscriptions recorded for this profile.
    /// Rejection leaves saved filters unchanged.
    pub async fn replace_subscriptions(
        &self,
        id: ConnectionId,
        subscriptions: Vec<Subscription>,
    ) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        // Bound queued request memory before handing the vector to the worker.
        if subscriptions.len() > crate::config::MAX_SUBSCRIPTIONS {
            return Err(CoreError::Configuration);
        }
        if subscriptions
            .iter()
            .try_fold(0usize, |bytes, sub| {
                bytes.checked_add(sub.filter.as_str().len())
            })
            .is_none_or(|bytes| bytes > crate::config::MAX_JSON_BYTES)
        {
            return Err(CoreError::Configuration);
        }
        let (tx, rx) = oneshot::channel();
        self.send(Request::ReplaceSubscriptions(id, subscriptions, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn subscribe(
        &self,
        id: ConnectionId,
        filter: TopicFilter,
        qos: QoS,
    ) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Subscribe(
            id,
            Subscription { filter, qos },
            self.requests
                .clone()
                .try_acquire_owned()
                .map_err(|_| CoreError::Busy)?,
            tx,
        ))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn unsubscribe(
        &self,
        id: ConnectionId,
        filter: TopicFilter,
    ) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Unsubscribe(
            id,
            filter,
            self.requests
                .clone()
                .try_acquire_owned()
                .map_err(|_| CoreError::Busy)?,
            tx,
        ))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn publish(
        &self,
        id: ConnectionId,
        topic: TopicName,
        payload: Bytes,
        qos: QoS,
        retain: bool,
    ) -> Result<(), CoreError> {
        self.publish_with_properties(id, topic, payload, qos, retain, None)
            .await
    }
    /// Queue a publish with optional MQTT 5 properties through the session actor.
    pub async fn publish_with_properties(
        &self,
        id: ConnectionId,
        topic: TopicName,
        payload: Bytes,
        qos: QoS,
        retain: bool,
        properties: Option<domain::PublishProperties>,
    ) -> Result<(), CoreError> {
        self.publish_tracked(id, topic, payload, qos, retain, properties)
            .await
            .map(|_| ())
    }

    /// Request removal of the retained payload on one exact broker topic.
    /// A receipt distinguishes queue admission from a QoS 1 PUBACK.
    pub async fn clear_retained(
        &self,
        id: ConnectionId,
        topic: TopicName,
    ) -> Result<PublishReceipt, CoreError> {
        self.publish_tracked(id, topic, Bytes::new(), QoS::AtLeastOnce, true, None)
            .await
    }

    pub async fn publish_tracked(
        &self,
        id: ConnectionId,
        topic: TopicName,
        payload: Bytes,
        qos: QoS,
        retain: bool,
        properties: Option<domain::PublishProperties>,
    ) -> Result<PublishReceipt, CoreError> {
        self.publish_guarded(
            id,
            crate::agent::PublishOptions {
                topic,
                payload,
                qos,
                retain,
                properties,
            },
            None,
        )
        .await
    }

    pub(crate) async fn publish_guarded(
        &self,
        id: ConnectionId,
        options: crate::agent::PublishOptions,
        target: Option<crate::agent::Target>,
    ) -> Result<PublishReceipt, CoreError> {
        let crate::agent::PublishOptions {
            topic,
            payload,
            qos,
            retain,
            properties,
        } = options;
        let _admission = self.admission()?;
        if payload.len() > 16 * 1024 * 1024 {
            return Err(CoreError::Storage);
        }
        let permit = self
            .publish_budget
            .clone()
            .try_acquire_many_owned(payload.len() as u32)
            .map_err(|_| CoreError::Busy)?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Publish(
            id,
            topic,
            payload,
            qos,
            retain,
            properties,
            permit,
            self.requests
                .clone()
                .try_acquire_owned()
                .map_err(|_| CoreError::Busy)?,
            target,
            tx,
        ))?;
        Ok(PublishReceipt {
            notice: rx.await.map_err(|_| CoreError::Stopped)??,
            runtime: self.runtime.clone(),
        })
    }
    pub async fn snapshot(
        &self,
        id: Option<ConnectionId>,
        topic: Option<TopicId>,
        search: String,
    ) -> Result<Snapshot, CoreError> {
        self.snapshot_at(id, topic, search, 0).await
    }
    pub async fn snapshot_at(
        &self,
        id: Option<ConnectionId>,
        topic: Option<TopicId>,
        search: String,
        start: usize,
    ) -> Result<Snapshot, CoreError> {
        self.snapshot_with_history(id, topic, search, start, true)
            .await
    }

    /// Refresh a desktop workspace. Without a selected topic, neither Value
    /// nor History uses the broker-wide message page.
    pub async fn workspace_snapshot_at(
        &self,
        id: Option<ConnectionId>,
        topic: Option<TopicId>,
        search: String,
        start: usize,
    ) -> Result<Snapshot, CoreError> {
        self.snapshot_with_history(id, topic, search, start, topic.is_some())
            .await
    }

    async fn snapshot_with_history(
        &self,
        id: Option<ConnectionId>,
        topic: Option<TopicId>,
        search: String,
        start: usize,
        include_history: bool,
    ) -> Result<Snapshot, CoreError> {
        let _admission = self.admission()?;
        if search.len() > 65535 {
            return Err(CoreError::Configuration);
        }
        let (tx, rx) = oneshot::channel();
        self.send(Request::Snapshot(
            self.view.clone(),
            id,
            topic,
            search,
            start,
            include_history,
            tx,
        ))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn topic_window(
        &self,
        id: ConnectionId,
        search: String,
        start: usize,
    ) -> Result<TopicRows, CoreError> {
        let _admission = self.admission()?;
        if search.len() > 65535 {
            return Err(CoreError::Configuration);
        }
        let (tx, rx) = oneshot::channel();
        self.send(Request::TopicWindow(
            self.view.clone(),
            id,
            search,
            start,
            tx,
        ))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn expand_topic(
        &self,
        id: ConnectionId,
        topic: TopicId,
        expanded: bool,
    ) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Expand(self.view.clone(), id, topic, expanded, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// Return the ordinary tree page containing the selected search result.
    pub async fn reveal_topic(
        &self,
        id: ConnectionId,
        topic: TopicId,
    ) -> Result<(usize, TopicRows), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::RevealTopic(self.view.clone(), id, topic, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// Apply an expansion change and return only the bounded tree rows, without
    /// polling profiles, history, or storage statistics again. `None` toggles
    /// the worker's current state rather than using a potentially stale UI row.
    pub async fn expand_topic_rows(
        &self,
        id: ConnectionId,
        topic: TopicId,
        expanded: Option<bool>,
    ) -> Result<TopicRows, CoreError> {
        self.expand_topic_rows_at(id, topic, expanded, 0).await
    }
    pub async fn expand_topic_rows_at(
        &self,
        id: ConnectionId,
        topic: TopicId,
        expanded: Option<bool>,
        start: usize,
    ) -> Result<TopicRows, CoreError> {
        self.expand_filtered_topic_rows_at(id, topic, expanded, start, String::new())
            .await
    }
    pub async fn expand_filtered_topic_rows_at(
        &self,
        id: ConnectionId,
        topic: TopicId,
        expanded: Option<bool>,
        start: usize,
        search: String,
    ) -> Result<TopicRows, CoreError> {
        let _admission = self.admission()?;
        if search.len() > 65535 {
            return Err(CoreError::Configuration);
        }
        let (tx, rx) = oneshot::channel();
        self.send(Request::ExpandAndRead(
            self.view.clone(),
            id,
            topic,
            expanded,
            start,
            search,
            topic_timing_enabled().then(Instant::now),
            tx,
        ))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// Resolve an existing terminal topic, restoring its archive index if needed.
    pub async fn topic_id(&self, id: ConnectionId, topic: TopicName) -> Result<TopicId, CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::TopicId(id, topic, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// Resolve a breadcrumb path without requiring a message at that level.
    pub async fn topic_node(&self, id: ConnectionId, path: String) -> Result<TopicId, CoreError> {
        let _admission = self.admission()?;
        if path.len() > 65_535 {
            return Err(CoreError::Configuration);
        }
        let (tx, rx) = oneshot::channel();
        self.send(Request::TopicNode(id, path, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn history(
        &self,
        id: ConnectionId,
        topic: TopicId,
        cursor: Option<HistoryCursor>,
        limit: usize,
    ) -> Result<HistoryPage, CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::History(id, topic, cursor, limit, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }

    /// Fetch the selected topic's latest value and its comparison reference.
    /// Runtime topic IDs can be reused after a workspace history clear.
    pub async fn topic_head(
        &self,
        connection: ConnectionId,
        topic: TopicId,
        history_generation: u64,
    ) -> Result<HistoryPage, CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::TopicHead(
            connection,
            topic,
            history_generation,
            tx,
        ))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// Read a regular file asynchronously as raw publish bytes, up to 16 MiB.
    /// The shared read budget remains reserved until all returned clones drop.
    pub async fn read_publish_file(&self, path: PathBuf) -> Result<Bytes, CoreError> {
        let admission = self.admission()?;
        let permit = self
            .read_budget
            .clone()
            .try_acquire_many_owned(crate::publish_file::MAX_PUBLISH_FILE_BYTES as u32)
            .map_err(|_| CoreError::Busy)?;
        self.runtime
            .spawn_blocking(move || {
                let _admission = admission;
                let bytes = crate::publish_file::read_publish_file(&path)?;
                Ok(Bytes::from_owner(PayloadOwner {
                    bytes,
                    _permit: permit,
                }))
            })
            .await
            .map_err(|_| CoreError::Stopped)?
    }
    pub async fn payload(&self, id: MessageId) -> Result<PayloadLookup, CoreError> {
        let _admission = self.admission()?;
        // Reserve a full maximum payload before the worker performs a cold read.
        let permit = self
            .read_budget
            .clone()
            .try_acquire_many_owned(16 * 1024 * 1024)
            .map_err(|_| CoreError::Busy)?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Payload(id, tx))?;
        match rx.await.map_err(|_| CoreError::Stopped)?? {
            PayloadLookup::Present(bytes) => {
                Ok(PayloadLookup::Present(Bytes::from_owner(PayloadOwner {
                    bytes,
                    _permit: permit,
                })))
            }
            other => Ok(other),
        }
    }
    /// Fetch small, single-line previews for the visible rows in History.
    /// This is independent of periodic snapshots and never loads a full cold payload.
    pub async fn message_previews(
        &self,
        ids: Vec<MessageId>,
    ) -> Result<Vec<Option<String>>, CoreError> {
        let _admission = self.admission()?;
        if ids.len() > LIST_PREVIEW_BATCH {
            return Err(CoreError::Configuration);
        }
        let (tx, rx) = oneshot::channel();
        self.send(Request::MessagePreviews(ids, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }

    /// Prepare ordered, single-line summaries for a visible slice. All windows
    /// share one lane, separate from Value and charts, with no work in snapshots.
    pub async fn decoded_list_previews(
        &self,
        keys: Vec<ListPreviewKey>,
    ) -> Result<Vec<Option<String>>, CoreError> {
        self.list_previews(keys, ListPreviewSize::Short).await
    }

    /// Longer summaries for visible topic rows, without enlarging snapshot previews.
    pub async fn wide_topic_previews(
        &self,
        keys: Vec<ListPreviewKey>,
    ) -> Result<Vec<Option<String>>, CoreError> {
        self.list_previews(keys, ListPreviewSize::Wide).await
    }

    async fn list_previews(
        &self,
        keys: Vec<ListPreviewKey>,
        size: ListPreviewSize,
    ) -> Result<Vec<Option<String>>, CoreError> {
        if keys.len() > LIST_PREVIEW_BATCH {
            return Err(CoreError::Configuration);
        }
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let _admission = self.admission()?;
        let lane = self
            .list_preview_slot
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| CoreError::Stopped)?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::ListPreviewInputs(keys.clone(), size, tx))?;
        let inputs = rx.await.map_err(|_| CoreError::Stopped)??;
        self.runtime
            .spawn_blocking(move || {
                // Keep the lane until the batch actually finishes, even if its view goes away.
                let _lane = lane;
                inputs
                    .into_iter()
                    .zip(keys)
                    .map(|(input, key)| {
                        input.map(|(bytes, len)| {
                            list_payload_preview(&bytes, len, key.compression, size)
                        })
                    })
                    .collect()
            })
            .await
            .map_err(|_| CoreError::Decode)
    }
    pub async fn decode(
        &self,
        id: MessageId,
        format: decoder::Format,
    ) -> Result<decoder::Preview, CoreError> {
        let slot = self
            .decode_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| CoreError::Busy)?;
        let data = match self.payload(id).await? {
            PayloadLookup::Present(b) => b,
            PayloadLookup::Expired => return Err(CoreError::PayloadExpired),
            PayloadLookup::Unknown => return Err(CoreError::NotFound),
        };
        let pool = self.decoder.clone();
        {
            let _permit = self
                .requests
                .clone()
                .try_acquire_owned()
                .map_err(|_| CoreError::Busy)?;
            self.runtime
                .spawn(async move {
                    let _permit = _permit;
                    let _slot = slot;
                    let bytes = tokio::task::spawn_blocking(move || data.to_vec())
                        .await
                        .map_err(|_| CoreError::Decode)?;
                    pool.decode(
                        bytes,
                        format,
                        decoder::Limits {
                            max_input_bytes: 16 * 1024 * 1024,
                            max_output_bytes: 1024 * 1024,
                        },
                    )
                    .await
                    .map_err(|_| CoreError::Decode)
                })
                .await
                .map_err(|_| CoreError::Stopped)?
        }
    }
    /// Prepare a selected Value view without changing the archived MQTT bytes.
    pub async fn preview_value(
        &self,
        id: MessageId,
        format: decoder::Format,
        compression: decoder::Compression,
    ) -> Result<decoder::ValuePreview, CoreError> {
        let slot = self
            .decode_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| CoreError::Busy)?;
        self.preview_with_limits(
            id,
            format,
            compression,
            decoder::Limits {
                max_input_bytes: 16 * 1024 * 1024,
                max_output_bytes: 1024 * 1024,
            },
            usize::MAX,
            slot,
        )
        .await
    }

    /// Chart samples must fit the same small limit before and after expansion.
    pub async fn preview_chart_sample(
        &self,
        id: MessageId,
        compression: decoder::Compression,
    ) -> Result<decoder::ValuePreview, CoreError> {
        // Share one background lane across all cards and windows. Wait before
        // claiming a payload read permit so a batch of charts cannot fill it.
        let slot = self
            .chart_sample_slot
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| CoreError::Stopped)?;
        self.preview_with_limits(
            id,
            decoder::Format::Utf8,
            compression,
            decoder::Limits {
                max_input_bytes: MAX_CHART_SAMPLE_BYTES,
                max_output_bytes: MAX_CHART_SAMPLE_BYTES,
            },
            MAX_CHART_SAMPLE_BYTES,
            slot,
        )
        .await
    }

    async fn preview_with_limits(
        &self,
        id: MessageId,
        format: decoder::Format,
        compression: decoder::Compression,
        limits: decoder::Limits,
        max_expanded: usize,
        slot: OwnedSemaphorePermit,
    ) -> Result<decoder::ValuePreview, CoreError> {
        let payload = match self.payload(id).await? {
            PayloadLookup::Present(bytes) => bytes,
            PayloadLookup::Expired => return Err(CoreError::PayloadExpired),
            PayloadLookup::Unknown => return Err(CoreError::NotFound),
        };
        let pool = self.decoder.clone();
        self.runtime
            .spawn(async move {
                let _slot = slot;
                pool.preview_bounded_value(payload, format, compression, limits, max_expanded)
                    .await
                    .map_err(|error| match error {
                        decoder::DecodeError::Busy => CoreError::Busy,
                        _ => CoreError::Decode,
                    })
            })
            .await
            .map_err(|_| CoreError::Stopped)?
    }

    /// Exports full payloads to a newly created file; errors may leave a partial file.
    pub async fn export_messages(
        &self,
        connection: ConnectionId,
        topic: Option<TopicId>,
        destination: PathBuf,
        format: ExportFormat,
    ) -> Result<ExportStats, CoreError> {
        self.export_with_compression(
            connection,
            topic,
            destination,
            format,
            decoder::Compression::Original,
        )
        .await
        .map(|stats| stats.export)
    }

    /// Export complete history for one topic using the window's chosen codec.
    pub async fn export_history(
        &self,
        connection: ConnectionId,
        topic: TopicId,
        destination: PathBuf,
        format: ExportFormat,
        compression: decoder::Compression,
    ) -> Result<HistoryExportStats, CoreError> {
        self.export_with_compression(connection, Some(topic), destination, format, compression)
            .await
    }

    async fn export_with_compression(
        &self,
        connection: ConnectionId,
        topic: Option<TopicId>,
        destination: PathBuf,
        format: ExportFormat,
        compression: decoder::Compression,
    ) -> Result<HistoryExportStats, CoreError> {
        let slot = self
            .export_slot
            .clone()
            .try_acquire_owned()
            .map_err(|_| CoreError::Busy)?;
        let handle = self.clone();
        let (tx, rx) = oneshot::channel();
        std::thread::Builder::new()
            .name("mqtt-export".into())
            .spawn(move || {
                let result = export_file(
                    &handle,
                    connection,
                    topic,
                    destination,
                    format,
                    compression,
                    &tx,
                );
                drop(slot);
                let _ = tx.send(result);
            })
            .map_err(|_| CoreError::Export)?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// Clears history already processed by the worker. Connected sessions can
    /// add queued or new messages immediately after this operation.
    pub async fn clear_history(&self, id: ConnectionId) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Clear(id, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// Clears all processed local history and returns the new history generation.
    /// Queued and newly received messages can still arrive on active sessions.
    pub async fn clear_all_history(&self) -> Result<u64, CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::ClearAllHistory(tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn flush(&self) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Flush(tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// Stop reception and flush before releasing the worker. If the archive
    /// refuses a write, the worker and pending messages remain available for
    /// recovery; callers may correct the storage problem and retry.
    pub async fn shutdown(&self) -> Result<(), CoreError> {
        self.request_shutdown(None).await
    }

    /// Reports the pending message count and subsequent committed batches.
    /// The caller can initialize the channel with `None` until shutdown starts.
    pub async fn shutdown_with_progress(
        &self,
        progress: watch::Sender<Option<ShutdownProgress>>,
    ) -> Result<(), CoreError> {
        self.request_shutdown(Some(progress)).await
    }

    async fn request_shutdown(
        &self,
        progress: Option<watch::Sender<Option<ShutdownProgress>>>,
    ) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Shutdown(progress, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
}

fn export_file(
    handle: &CoreHandle,
    connection: ConnectionId,
    topic: Option<TopicId>,
    destination: PathBuf,
    format: ExportFormat,
    compression: decoder::Compression,
    result: &Reply<HistoryExportStats>,
) -> Result<HistoryExportStats, CoreError> {
    let mut writer = history_export::ExportWriter::open(&destination, format, compression)?;
    let mut cursor: Option<HistoryCursor> = None;
    // A maximum cursor excludes messages recorded after the export starts.
    let cutoff = HistoryCursor {
        received_at: SystemTime::now(),
        id: MessageId(uuid::Uuid::from_u128(u128::MAX)),
    };
    loop {
        if result.is_closed() {
            return Err(CoreError::Export);
        }
        let (tx, rx) = oneshot::channel();
        handle.send(Request::ExportPage(
            connection,
            topic,
            Some(cursor.clone().unwrap_or_else(|| cutoff.clone())),
            tx,
        ))?;
        let rows = futures_lite::future::block_on(rx).map_err(|_| CoreError::Stopped)??;
        if rows.is_empty() {
            break;
        }
        for (name, meta) in rows {
            if result.is_closed() {
                return Err(CoreError::Export);
            }
            let payload = match futures_lite::future::block_on(handle.payload(meta.id))? {
                PayloadLookup::Present(bytes) => bytes,
                _ => return Err(CoreError::Export),
            };
            writer.append(&name, &meta, &payload)?;
            cursor = Some(HistoryCursor {
                received_at: meta.received_at,
                id: meta.id,
            });
        }
    }
    writer.finish()
}
