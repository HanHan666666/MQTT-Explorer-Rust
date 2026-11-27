//! Selection and result lifetimes for the Topic, History and Value panes.

use app_core::TopicStats;
use domain::{MessageId, TopicId};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct TopicRevision(u64);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct ValueRevision(u64);

struct SelectedTopic {
    id: TopicId,
    path: String,
    stats: Option<TopicStats>,
}

#[derive(Default)]
pub(super) struct Selection {
    topic: Option<SelectedTopic>,
    message: Option<MessageId>,
    paused: bool,
    topic_revision: TopicRevision,
    value_revision: ValueRevision,
}

impl Selection {
    pub(super) fn topic(&self) -> Option<TopicId> {
        self.topic.as_ref().map(|topic| topic.id)
    }

    pub(super) fn topic_path(&self) -> &str {
        self.topic.as_ref().map_or("", |topic| topic.path.as_str())
    }

    pub(super) fn topic_stats(&self) -> Option<TopicStats> {
        self.topic.as_ref().and_then(|topic| topic.stats)
    }

    pub(super) fn set_topic_stats(&mut self, stats: Option<TopicStats>) {
        if let Some(topic) = &mut self.topic {
            topic.stats = stats;
        }
    }

    pub(super) fn select_topic(
        &mut self,
        id: TopicId,
        path: String,
        stats: Option<TopicStats>,
    ) -> bool {
        if self.topic() == Some(id) {
            return false;
        }
        self.topic = Some(SelectedTopic { id, path, stats });
        self.reset_for_topic_change();
        true
    }

    pub(super) fn clear_topic(&mut self) {
        self.topic = None;
        self.reset_for_topic_change();
    }

    fn reset_for_topic_change(&mut self) {
        self.topic_revision.0 = self.topic_revision.0.wrapping_add(1);
        self.paused = false;
        self.set_message(None);
    }

    pub(super) fn topic_revision(&self) -> TopicRevision {
        self.topic_revision
    }

    pub(super) fn message(&self) -> Option<MessageId> {
        self.message
    }

    pub(super) fn show_message(&mut self, id: MessageId) {
        self.set_message(Some(id));
    }

    fn set_message(&mut self, message: Option<MessageId>) {
        self.message = message;
        self.value_revision.0 = self.value_revision.0.wrapping_add(1);
    }

    pub(super) fn value_revision(&self) -> ValueRevision {
        self.value_revision
    }

    pub(super) fn paused(&self) -> bool {
        self.paused
    }

    pub(super) fn pause(&mut self) {
        self.paused = true;
    }

    pub(super) fn toggle_pause(&mut self) {
        if self.paused {
            self.set_message(None);
        }
        self.paused = !self.paused;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revisiting_a_topic_invalidates_the_previous_history_and_value_requests() {
        let mut selection = Selection::default();
        let first = TopicId(1);
        let second = TopicId(2);
        assert!(selection.select_topic(first, "first".into(), None));
        let history_request = selection.topic_revision();
        let message = MessageId::new();
        selection.show_message(message);
        selection.pause();
        let value_request = selection.value_revision();
        assert!(!selection.select_topic(first, "first".into(), None));
        assert_eq!(selection.message(), Some(message));
        assert_eq!(selection.topic_revision(), history_request);
        assert_eq!(selection.value_revision(), value_request);

        assert!(selection.select_topic(second, "second".into(), None));
        assert_eq!(selection.topic_path(), "second");
        assert_eq!(selection.message(), None);
        assert!(!selection.paused());
        assert!(selection.select_topic(first, "first".into(), None));
        selection.show_message(message);
        assert_ne!(selection.topic_revision(), history_request);
        assert_ne!(selection.value_revision(), value_request);

        let history_request = selection.topic_revision();
        selection.clear_topic();
        assert_ne!(selection.topic_revision(), history_request);
        assert_eq!(selection.topic(), None);
        assert_eq!(selection.topic_path(), "");
        assert_eq!(selection.message(), None);
    }

    #[test]
    fn redecoding_and_resuming_invalidate_value_without_changing_topic() {
        let mut selection = Selection::default();
        let topic = TopicId(1);
        let message = MessageId::new();
        assert!(selection.select_topic(topic, "topic".into(), None));
        selection.show_message(message);
        assert!(!selection.paused());

        selection.pause();
        let first = selection.value_revision();
        selection.show_message(message);
        assert!(selection.paused());
        assert_ne!(first, selection.value_revision());
        let reloaded = selection.value_revision();
        selection.show_message(MessageId::new());
        selection.show_message(message);
        assert_ne!(reloaded, selection.value_revision());

        let paused_request = selection.value_revision();
        let topic_revision = selection.topic_revision();
        selection.toggle_pause();
        assert!(!selection.paused());
        assert_eq!(selection.topic(), Some(topic));
        assert_eq!(selection.topic_revision(), topic_revision);
        assert_eq!(selection.message(), None);
        assert_ne!(selection.value_revision(), paused_request);
    }
}
