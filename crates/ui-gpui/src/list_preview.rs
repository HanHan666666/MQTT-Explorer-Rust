//! Bounded caches for the two virtualized payload lists.

use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

use app_core::{LIST_PREVIEW_BATCH, ListPreviewKey};
use gpui_kit::{Context, Task};

use super::Explorer;

#[derive(Default)]
pub(super) struct ListPreviews {
    values: HashMap<ListPreviewKey, Option<String>>,
    order: VecDeque<ListPreviewKey>,
    task: Option<Task<()>>,
    generation: u64,
    retry_after: Option<Instant>,
}

impl ListPreviews {
    const CAPACITY: usize = 512;

    pub(super) fn get(&self, key: ListPreviewKey) -> Option<Option<&str>> {
        self.values.get(&key).map(Option::as_deref)
    }

    pub(super) fn clear(&mut self) {
        let generation = self.generation.wrapping_add(1);
        *self = Self {
            generation,
            ..Self::default()
        };
    }

    pub(super) fn missing(
        &self,
        keys: impl Iterator<Item = ListPreviewKey>,
    ) -> Vec<ListPreviewKey> {
        if self.task.is_some() || self.retry_after.is_some_and(|time| time > Instant::now()) {
            return Vec::new();
        }
        keys.filter(|key| !self.values.contains_key(key))
            .take(LIST_PREVIEW_BATCH)
            .collect()
    }

    pub(super) fn load(
        target: PreviewList,
        owner: &mut Explorer,
        keys: Vec<ListPreviewKey>,
        cx: &mut Context<Explorer>,
    ) {
        let Some(core) = owner.core.clone() else {
            return;
        };
        let previews = target.cache(owner);
        if keys.is_empty() || previews.task.is_some() {
            return;
        }
        let generation = previews.generation;
        previews.task = Some(cx.spawn(async move |entity, cx| {
            let result = match target {
                PreviewList::Topics => core.wide_topic_previews(keys.clone()).await,
                PreviewList::History => core.decoded_list_previews(keys.clone()).await,
            };
            let _ = entity.update(cx, |owner, cx| {
                let previews = target.cache(owner);
                if previews.generation != generation {
                    return;
                }
                previews.task = None;
                match result {
                    Ok(values) => {
                        // The complete key includes the immutable message ID and the mode.
                        // A newer message or another mode can't show a stale result.
                        for (key, value) in keys.into_iter().zip(values) {
                            previews.insert(key, value);
                        }
                    }
                    Err(_) => {
                        previews.retry_after = Some(Instant::now() + Duration::from_millis(500))
                    }
                }
                cx.notify();
            });
        }));
    }

    fn insert(&mut self, key: ListPreviewKey, value: Option<String>) {
        if self.values.insert(key, value).is_none() {
            self.order.push_back(key);
            if self.order.len() > Self::CAPACITY
                && let Some(oldest) = self.order.pop_front()
            {
                self.values.remove(&oldest);
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum PreviewList {
    Topics,
    History,
}

impl PreviewList {
    fn cache(self, owner: &mut Explorer) -> &mut ListPreviews {
        match self {
            Self::Topics => &mut owner.tree_previews,
            Self::History => &mut owner.history.previews,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use app_core::Compression;
    use domain::MessageId;

    #[test]
    fn caches_fallbacks_and_does_not_reuse_a_message_or_mode() {
        let mut cache = ListPreviews::default();
        let message = MessageId::new();
        let auto = ListPreviewKey {
            message,
            compression: Compression::Auto,
        };
        let original = ListPreviewKey {
            compression: Compression::Original,
            ..auto
        };
        let newer = ListPreviewKey {
            message: MessageId::new(),
            ..auto
        };
        cache.insert(auto, Some("decoded".into()));
        cache.insert(original, None);
        assert_eq!(cache.get(auto), Some(Some("decoded")));
        assert_eq!(cache.get(original), Some(None));
        assert_eq!(
            cache.missing([auto, original, newer].into_iter()),
            vec![newer]
        );
        for _ in 0..ListPreviews::CAPACITY {
            cache.insert(
                ListPreviewKey {
                    message: MessageId::new(),
                    ..auto
                },
                None,
            );
        }
        assert_eq!(cache.values.len(), ListPreviews::CAPACITY);
        assert_eq!(cache.get(auto), None);
    }
}
