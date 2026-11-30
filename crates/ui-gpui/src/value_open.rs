use std::{io, sync::Arc};

use app_core::{Compression, PayloadLookup};
use domain::MessageId;
use gpui_kit::{Context, Global, Window};

use super::Explorer;

type OpenPayload = dyn Fn(&[u8], Compression) -> io::Result<()> + Send + Sync;

#[derive(Clone)]
pub struct ExternalValueOpener(Arc<OpenPayload>);

impl Global for ExternalValueOpener {}

impl ExternalValueOpener {
    pub fn new(
        open: impl Fn(&[u8], Compression) -> io::Result<()> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(open))
    }
}

impl Explorer {
    pub(super) fn open_external_value(
        &mut self,
        message: MessageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.opening_value || self.value_comparison.displayed != Some(message) {
            return;
        }
        let (Some(core), Some(opener)) = (
            self.core.clone(),
            cx.try_global::<ExternalValueOpener>().cloned(),
        ) else {
            return;
        };
        let compression = self.value_comparison.displayed_compression;
        let connection = self.selected_connection;
        let topic_revision = self.selection.topic_revision();
        let history_message = self.selection.paused().then(|| self.selection.message());
        self.opening_value = true;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = match core.payload(message).await {
                Ok(PayloadLookup::Present(payload)) => cx
                    .background_executor()
                    .spawn(async move { (opener.0)(&payload, compression) })
                    .await
                    .map_err(|error| error.to_string()),
                Ok(PayloadLookup::Expired | PayloadLookup::Unknown) => {
                    Err("The selected message is no longer available".into())
                }
                Err(error) => Err(error.to_string()),
            };
            let _ = view.update_in(cx, |this, _, cx| {
                this.opening_value = false;
                if this.selected_connection == connection
                    && this.selection.topic_revision() == topic_revision
                    && this.selection.paused().then(|| this.selection.message()) == history_message
                {
                    match result {
                        Ok(()) => {
                            this.error = None;
                            this.notice = "Sent value to the system’s default application".into();
                        }
                        Err(error) => this.error = Some(format!("Open value failed: {error}")),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
