use super::*;
use gpui_kit::component::input::Rope;

const MAX_PROPERTIES_INPUT: usize = 16 * 1024;
const MAX_PUBLISH_HISTORY: usize = 20;
const MAX_HISTORY_INPUT_BYTES: usize = 64 * 1024;

fn parse_properties(text: &str) -> Result<Option<PublishProperties>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    if text.len() > MAX_PROPERTIES_INPUT {
        return Err("Publish properties must be at most 16 KiB".into());
    }
    let value: serde_json::Value = serde_json::from_str(text)
        .map_err(|error| format!("Invalid publish properties JSON: {error}"))?;
    let object = value
        .as_object()
        .ok_or("Publish properties must be a JSON object")?;
    let mut defaults =
        serde_json::to_value(PublishProperties::default()).map_err(|error| error.to_string())?;
    let fields = defaults
        .as_object_mut()
        .expect("properties serialize as an object");
    for (key, value) in object {
        if !fields.contains_key(key) {
            return Err(format!("Unknown publish property: {key}"));
        }
        fields.insert(key.clone(), value.clone());
    }
    serde_json::from_value(defaults)
        .map(Some)
        .map_err(|error| format!("Invalid publish properties: {error}"))
}

#[derive(PartialEq, Eq)]
pub(super) struct ComposerSnapshot {
    connection: Option<ConnectionId>,
    pub(super) topic: SharedString,
    pub(super) input: Rope,
    pub(super) properties: SharedString,
    mode: PayloadInputMode,
    encoding: PublishEncoding,
    qos: QoS,
    retain: bool,
}

pub(super) fn format_json(input: &str, max_bytes: usize) -> Result<Option<String>, String> {
    serde_json::from_str::<serde::de::IgnoredAny>(input).map_err(|error| error.to_string())?;
    app_core::pretty_json(input.as_bytes())
        .filter(|output| output.len() <= max_bytes)
        .map(String::from_utf8)
        .transpose()
        .map_err(|error| error.to_string())
}

fn format_editor_json(input: &str, max_bytes: usize) -> Result<String, String> {
    let mut output = format_json(input, max_bytes.saturating_add(1))?
        .ok_or("Formatted JSON exceeds the publish limit")?;
    if output.ends_with('\n') {
        output.pop();
    }
    Ok(output)
}

impl Explorer {
    pub(super) fn composer_snapshot(&self, cx: &App) -> ComposerSnapshot {
        ComposerSnapshot {
            connection: self.selected_connection,
            topic: self.fields.topic.read(cx).value(),
            input: self.fields.payload.read(cx).text().clone(),
            properties: self.fields.publish_properties.read(cx).value(),
            mode: self.payload_mode,
            encoding: self.publish_encoding,
            qos: self.qos,
            retain: self.retain,
        }
    }

    fn publish_action(
        &mut self,
        payload: Task<Result<bytes::Bytes, String>>,
        send: impl AsyncFnOnce(bytes::Bytes) -> Result<app_core::PublishReceipt, app_core::CoreError>
        + 'static,
        mut entry: PublishedEntry,
        cx: &mut Context<Self>,
    ) {
        let connection = entry.connection;
        let id = entry.id;
        let generation = *self.publish_generation.get(&connection).unwrap_or(&0);
        self.preparing_publish = true;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = match payload.await {
                Ok(bytes) => {
                    let current = view.update(cx, |this, cx| {
                        if this.selected_connection != Some(connection)
                            || *this.publish_generation.get(&connection).unwrap_or(&0) != generation
                        {
                            this.preparing_publish = false;
                            this.notice = "Publish cancelled because the connection changed".into();
                            cx.notify();
                            return false;
                        }
                        true
                    });
                    if !matches!(current, Ok(true)) {
                        return;
                    }
                    entry.bytes = bytes.len();
                    send(bytes).await.map_err(|error| error.to_string())
                }
                Err(error) => Err(error),
            };
            let Ok(Some(receipt)) = view.update(cx, |this, cx| {
                this.preparing_publish = false;
                cx.notify();
                // A delete invalidates pending publishes for that profile.
                if *this.publish_generation.get(&connection).unwrap_or(&0) != generation {
                    return None;
                }
                match result {
                    Ok(receipt) => {
                        if this.selected_connection == Some(connection) {
                            this.notice = entry.status();
                            this.error = None;
                        }
                        this.published.insert(0, entry);
                        this.published.truncate(MAX_PUBLISH_HISTORY);
                        Some(receipt)
                    }
                    Err(error) => {
                        if this.selected_connection == Some(connection) {
                            this.error = Some(error);
                        }
                        None
                    }
                }
            }) else {
                return;
            };

            let outcome = receipt.wait().await;
            let _ = view.update(cx, |this, cx| {
                let Some(index) = this.published.iter().position(|entry| entry.id == id) else {
                    return;
                };
                let entry = &mut this.published[index];
                let update_notice = index == 0
                    && this.selected_connection == Some(connection)
                    && this.notice == entry.status();
                entry.outcome = Some(outcome);
                if update_notice {
                    this.notice = entry.status();
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn publish_composer(&mut self, cx: &mut Context<Self>) {
        if self.preparing_publish {
            return;
        }
        if self.draft_load_pending {
            self.notice = "Wait for the payload to finish loading".into();
            cx.notify();
            return;
        }
        let topic = self.fields.topic.read(cx).value().to_string();
        let input = self.fields.payload.read(cx).text().clone();
        let mode = self.payload_mode;
        let encoding = self.publish_encoding;
        let properties_text = self.fields.publish_properties.read(cx).value().to_string();
        let properties = match parse_properties(&properties_text) {
            Ok(properties) => properties,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        let protocol = self
            .snapshot
            .as_ref()
            .and_then(|s| {
                self.selected_connection
                    .and_then(|id| s.profiles.iter().find(|p| p.id == id))
            })
            .map(|p| p.protocol);
        if properties.is_some() && protocol == Some(ProtocolVersion::V311) {
            self.error = Some(
                "MQTT 3.1.1 does not support publish properties; clear the properties field".into(),
            );
            cx.notify();
            return;
        }
        match TopicName::new(topic) {
            Ok(topic) => {
                if let (Some(core), Some(id)) = (self.core.clone(), self.selected_connection) {
                    let qos = self.qos;
                    let retain = self.retain;
                    let entry = PublishedEntry {
                        id: MessageId::new(),
                        connection: id,
                        topic: topic.as_str().to_owned(),
                        bytes: 0,
                        qos,
                        retain,
                        input: (input.len() <= MAX_HISTORY_INPUT_BYTES).then(|| input.to_string()),
                        properties: properties_text,
                        mode,
                        encoding,
                        outcome: None,
                    };
                    let payload = cx
                        .background_executor()
                        .spawn(async move { encoding.encode(mode, &input.to_string()) });
                    self.publish_action(
                        payload,
                        async move |payload| {
                            core.publish_tracked(id, topic, payload, qos, retain, properties)
                                .await
                        },
                        entry,
                        cx,
                    );
                }
            }
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
            }
        }
    }

    pub(super) fn import_publish_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        if self.draft_load_pending {
            return;
        }
        let response = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open payload file".into()),
        });
        self.draft_load_pending = true;
        let prior = self.composer_snapshot(cx);
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let path = match response.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) | Err(_) => None,
                Ok(Err(error)) => {
                    let _ = view.update(cx, |this, cx| {
                        this.draft_load_pending = false;
                        this.error = Some(format!("Open dialog failed: {error}"));
                        cx.notify();
                    });
                    return;
                }
            };
            let result = if let Some(path) = path {
                Some(core.read_publish_file(path).await)
            } else {
                None
            };
            // Hex doubles binary size; keep byte-to-text conversion
            // off the UI executor as well as the bounded file read itself.
            let result = if let Some(result) = result {
                Some(
                    cx.background_executor()
                        .spawn(async move {
                            result.map(|bytes| match std::str::from_utf8(&bytes) {
                                Ok(text) => (text.to_owned(), PayloadInputMode::Utf8),
                                Err(_) => {
                                    const HEX: &[u8; 16] = b"0123456789abcdef";
                                    let mut text = String::with_capacity(bytes.len() * 2);
                                    for byte in bytes {
                                        text.push(HEX[usize::from(byte >> 4)] as char);
                                        text.push(HEX[usize::from(byte & 15)] as char);
                                    }
                                    (text, PayloadInputMode::Hex)
                                }
                            })
                        })
                        .await,
                )
            } else {
                None
            };
            let _ = view.update_in(cx, |this, window, cx| {
                this.draft_load_pending = false;
                if result.is_some() && this.composer_snapshot(cx) != prior {
                    this.notice = "File import discarded because the composer changed".into();
                } else if let Some(result) = result {
                    match result {
                        Ok((text, mode)) => {
                            this.fields
                                .payload
                                .update(cx, |state, cx| state.set_value(text, window, cx));
                            this.payload_mode = mode;
                            this.publish_encoding = PublishEncoding::default();
                            this.error = None;
                            this.notice = "Payload file loaded".into();
                        }
                        Err(error) => this.error = Some(error.to_string()),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn format_composer_json(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft_load_pending || self.payload_mode != PayloadInputMode::Json {
            return;
        }
        if self.fields.payload.read(cx).text().len() > 1024 * 1024 {
            self.error = Some(
                "JSON formatting is limited to 1 MiB; publishing keeps the 16 MiB limit".into(),
            );
            cx.notify();
            return;
        }
        let prior = self.composer_snapshot(cx);
        let input = prior.input.clone();
        let max_bytes = prior.encoding.input_limit();
        let task = cx
            .background_executor()
            .spawn(async move { format_editor_json(&input.to_string(), max_bytes) });
        self.draft_load_pending = true;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.draft_load_pending = false;
                cx.notify();
                if this.composer_snapshot(cx) != prior {
                    this.notice = "Formatting discarded because the composer changed".into();
                    return;
                }
                match result {
                    Ok(value) => {
                        this.error = None;
                        this.fields
                            .payload
                            .update(cx, |state, cx| state.set_value(value, window, cx));
                    }
                    Err(error) => this.error = Some(format!("Format error: {error}")),
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ComposerSnapshot, PayloadInputMode, PublishEncoding, QoS, Rope, format_editor_json,
    };

    #[test]
    fn pending_draft_detects_changes_even_with_identical_text() {
        let snapshot = || ComposerSnapshot {
            connection: None,
            topic: "sensor".into(),
            input: Rope::from_str("{}"),
            properties: "".into(),
            mode: PayloadInputMode::Json,
            encoding: PublishEncoding::default(),
            qos: QoS::AtLeastOnce,
            retain: false,
        };
        let prior = snapshot();
        let mut current = snapshot();
        assert!(current == prior);
        current.encoding.trailing_nul = true;
        assert!(current != prior);
        current = snapshot();
        current.encoding.codec = Some(app_core::Codec::Gzip);
        assert!(current != prior);
        current = snapshot();
        current.topic = "other".into();
        assert!(current != prior);
    }

    #[test]
    fn formatting_preserves_wire_tokens_and_duplicate_keys() {
        let input = r#"{"z":2E+1,"n":123456789012345678901234,"n":1.00}"#;
        let formatted = format_editor_json(input, 1024).unwrap();
        assert_eq!(
            formatted,
            "{\n  \"z\": 2E+1,\n  \"n\": 123456789012345678901234,\n  \"n\": 1.00\n}"
        );
        assert_eq!(
            format_editor_json(&formatted, formatted.len()).unwrap(),
            formatted
        );
        assert!(format_editor_json(input, formatted.len() - 1).is_err());
        assert!(format_editor_json("[1,]", 1024).is_err());
    }
}
