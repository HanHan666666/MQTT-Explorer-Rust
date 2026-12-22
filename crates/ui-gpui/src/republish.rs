use super::*;
use app_core::{Codec, Compression, PayloadLookup};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use bytes::Bytes;

const LIMIT: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct PublishEncoding {
    pub codec: Option<Codec>,
    pub trailing_nul: bool,
}

impl PublishEncoding {
    pub fn label(self) -> String {
        let codec = self.codec.map_or("No compression", |codec| codec.label());
        if self.trailing_nul {
            format!("{codec} + NUL")
        } else {
            codec.into()
        }
    }

    pub fn encode(self, mode: PayloadInputMode, input: &str) -> Result<Bytes, String> {
        let mut bytes = parse_payload(mode, input, LIMIT - usize::from(self.trailing_nul))
            .map_err(|error| error.to_string())?;
        if self.trailing_nul {
            let mut terminated = Vec::from(bytes);
            terminated.push(0);
            bytes = terminated.into();
        }
        if let Some(codec) = self.codec {
            bytes = app_core::compress_publish(codec, &bytes)
                .map_err(|error| format!("{} compression failed: {error}", codec.label()))?
                .into();
            if bytes.len() > LIMIT {
                return Err("Compressed message exceeds the 16 MiB publish limit".into());
            }
        }
        Ok(bytes)
    }
}

struct Draft {
    input: String,
    mode: PayloadInputMode,
    encoding: PublishEncoding,
}

fn prepare(payload: &[u8], compression: Compression) -> Result<Draft, String> {
    let expanded = app_core::expand_for_file(payload, compression).map_err(|error| {
        format!("Cannot decode message: {error}. Select Original to edit wire bytes.")
    })?;
    let bytes = expanded
        .as_ref()
        .map_or(payload, |value| value.bytes.as_slice());
    let encoding = PublishEncoding {
        codec: expanded.as_ref().map(|value| value.codec),
        trailing_nul: expanded
            .as_ref()
            .is_some_and(|value| value.decoded_len > bytes.len()),
    };
    let max = LIMIT - usize::from(encoding.trailing_nul);
    if bytes.len() > max {
        return Err("Message exceeds the 16 MiB publish limit".into());
    }
    let Some(text) = app_core::payload_text(bytes) else {
        return Ok(Draft {
            input: STANDARD.encode(bytes),
            mode: PayloadInputMode::Base64,
            encoding,
        });
    };
    let trimmed = text.trim_start();
    let (mode, input) = if trimmed.starts_with(['{', '['])
        && serde_json::from_slice::<serde::de::IgnoredAny>(bytes).is_ok()
    {
        let formatted = app_core::pretty_json(bytes)
            .filter(|value| value.len() <= max)
            .and_then(|value| String::from_utf8(value).ok());
        (
            PayloadInputMode::Json,
            formatted.unwrap_or_else(|| text.to_owned()),
        )
    } else if trimmed.starts_with('<') && trimmed.trim_end().ends_with('>') {
        (PayloadInputMode::Xml, text.to_owned())
    } else {
        (PayloadInputMode::Utf8, text.to_owned())
    };
    Ok(Draft {
        input,
        mode,
        encoding,
    })
}

fn needs_confirmation(topic: &str, target: &str, payload: &str, properties: &str) -> bool {
    (!topic.is_empty() && topic != target) || !payload.is_empty() || !properties.is_empty()
}

impl Explorer {
    pub(super) fn edit_message(
        &mut self,
        message: MessageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.import_pending
            || self.value_comparison.displayed != Some(message)
            || self.value_comparison.loading()
        {
            return;
        }
        let Some(core) = self.core.clone() else {
            return;
        };
        let Some(meta) = self.history.rows.iter().find(|meta| {
            meta.id == message
                && Some(meta.connection_id) == self.selected_connection
                && Some(meta.topic_id) == self.selection.topic()
        }) else {
            return;
        };
        let connection = meta.connection_id;
        let qos = meta.qos;
        let topic = self.selection.topic_path().to_owned();
        let revision = self.selection.topic_revision();
        let history = self.selection.paused().then(|| self.selection.message());
        let compression = self.value_comparison.displayed_compression;
        let snapshot = |view: &Self, cx: &App| {
            (
                view.fields.topic.read(cx).value(),
                view.fields.payload.read(cx).value(),
                view.fields.publish_properties.read(cx).value(),
                view.payload_mode,
                view.publish_encoding,
                view.qos,
                view.retain,
            )
        };
        let prior = snapshot(self, cx);
        let confirm = needs_confirmation(&prior.0, &topic, &prior.1, &prior.2).then(|| {
            window.prompt(
                PromptLevel::Warning,
                "Replace the current publish draft?",
                Some("The selected message will be loaded for editing, not sent."),
                &["Cancel", "Replace"],
                cx,
            )
        });
        self.import_pending = true;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = if let Some(answer) = confirm
                && answer.await != Ok(1)
            {
                None
            } else {
                Some(match core.payload(message).await {
                    Ok(PayloadLookup::Present(payload)) => {
                        cx.background_executor()
                            .spawn(async move { prepare(&payload, compression) })
                            .await
                    }
                    Ok(PayloadLookup::Expired | PayloadLookup::Unknown) => {
                        Err("The selected message is no longer available".into())
                    }
                    Err(error) => Err(error.to_string()),
                })
            };
            let _ = view.update_in(cx, |this, window, cx| {
                this.import_pending = false;
                cx.notify();
                let Some(result) = result else { return };
                if this.selected_connection != Some(connection)
                    || this.selection.topic_revision() != revision
                    || this.selection.paused().then(|| this.selection.message()) != history
                    || snapshot(this, cx) != prior
                {
                    this.notice =
                        "Draft not replaced because the selection or composer changed".into();
                    return;
                }
                match result {
                    Err(error) => this.error = Some(error),
                    Ok(draft) => {
                        this.fields
                            .topic
                            .update(cx, |state, cx| state.set_value(topic, window, cx));
                        this.fields
                            .payload
                            .update(cx, |state, cx| state.set_value(draft.input, window, cx));
                        this.fields
                            .publish_properties
                            .update(cx, |state, cx| state.set_value("", window, cx));
                        this.payload_mode = draft.mode;
                        this.publish_encoding = draft.encoding;
                        this.qos = qos;
                        this.retain = false;
                        this.error = None;
                        this.notice = "Message loaded for editing. Not sent.".into();
                        this.publish_open = true;
                        this.detail_scroll
                            .scroll_to_top_of_item(sidebar_ui::PUBLISH_CARD_INDEX);
                        cx.on_next_frame(window, |this, window, cx| {
                            this.fields
                                .payload
                                .update(cx, |state, cx| state.focus(window, cx));
                        });
                    }
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Codec, Compression, PayloadInputMode, PublishEncoding, prepare};

    #[test]
    fn prefilled_topic_is_not_an_unsent_draft() {
        assert!(!super::needs_confirmation("a", "a", "", ""));
        assert!(super::needs_confirmation("b", "a", "", ""));
        assert!(super::needs_confirmation("a", "a", "draft", ""));
        assert!(super::needs_confirmation("a", "a", "", "{}"));
    }

    #[test]
    fn edit_and_republish_all_codecs_with_and_without_terminator() {
        for codec in app_core::codecs() {
            for trailing_nul in [false, true] {
                let encoding = PublishEncoding {
                    codec: Some(codec),
                    trailing_nul,
                };
                let original = r#"{"Temp":2E+1,"n":123456789012345678901234,"n":1.00}"#;
                let wire = encoding.encode(PayloadInputMode::Json, original).unwrap();
                let draft = prepare(&wire, Compression::Auto).unwrap();
                assert_eq!(draft.mode, PayloadInputMode::Json);
                assert_eq!(draft.encoding.codec, Some(codec));
                assert_eq!(draft.encoding.trailing_nul, trailing_nul);
                assert_eq!(
                    draft.input,
                    "{\n  \"Temp\": 2E+1,\n  \"n\": 123456789012345678901234,\n  \"n\": 1.00\n}\n"
                );
                let edited = draft.input.replace("2E+1", "21");
                let sent = draft.encoding.encode(draft.mode, &edited).unwrap();
                let decoded = app_core::expand_for_file(&sent, Compression::Codec(codec))
                    .unwrap()
                    .unwrap();
                assert_eq!(decoded.bytes, edited.as_bytes());
                assert_eq!(
                    decoded.decoded_len,
                    edited.len() + usize::from(trailing_nul)
                );
            }
        }
    }

    #[test]
    fn full_text_binary_and_manual_decode() {
        for bytes in [
            vec![0, 255, 1],
            vec![b'x'; 512 * 1024],
            Vec::new(),
            b"{invalid".to_vec(),
        ] {
            let draft = prepare(&bytes, Compression::Original).unwrap();
            assert_eq!(
                draft.encoding.encode(draft.mode, &draft.input).unwrap(),
                bytes
            );
        }
        assert!(prepare(b"not gzip", Compression::Codec(Codec::Gzip)).is_err());
        let wire = app_core::compress_publish(Codec::Lz4Block, b"plain text").unwrap();
        let draft = prepare(&wire, Compression::Codec(Codec::Lz4Block)).unwrap();
        assert_eq!(draft.input, "plain text");
    }
}
