# Desktop and core source map

## Follow a request

Start at the [application facade](../crates/app-core/src/lib.rs). The [worker](../crates/app-core/src/worker.rs) owns request types and shared state. Its submodules operate on the same worker, not separate threads or copies of that state.

| Change | Entry point | Invariant to check |
| --- | --- | --- |
| Queue a new operation | [Handle](../crates/app-core/src/worker/handle.rs) → [dispatch](../crates/app-core/src/worker/dispatch.rs) | Preserve admission limits and distinguish queue admission from broker acknowledgement. |
| Ingest or flush a message | [Archive](../crates/app-core/src/worker/archive.rs) | Release pending bytes only after commit. Exercise refusal and retry. |
| Change browsing or history | [Topics](../crates/app-core/src/worker/topics.rs), [history](../crates/app-core/src/worker/history.rs) | Preserve per-window expansion, ordering, and hot/archive paging. |
| Change a profile or storage policy | [Connections](../crates/app-core/src/worker/connections.rs), [preferences](../crates/app-core/src/worker/preferences.rs) | Profile deletion commits before cache cleanup. Visual preferences do not restart sessions. |
| Change saved configuration | [Store](../crates/app-core/src/config.rs), [settings](../crates/app-core/src/config/settings.rs), [validation](../crates/app-core/src/config/validation.rs) | Check defaults for existing databases and test reopen. Keep [credentials](../crates/app-core/src/config/credentials.rs) out of the [subscription journal](../crates/app-core/src/config/subscriptions.rs). |
| Add an agent action | [Reads](../crates/app-core/src/agent.rs), [control](../crates/app-core/src/agent/control.rs), [worker authorization](../crates/app-core/src/worker/agent_permissions.rs) | Validate the requested action against the approved connection. Recheck permission, profile revision and session at execution time. |

Run `cargo test --locked -p app-core`. The [workflow tests](../crates/app-core/tests/workflow.rs) cover broker and agent behavior; [topic recovery](../crates/app-core/tests/topic_recovery.rs) covers refusal, reopen and history boundaries.

## Follow a desktop interaction

The [Explorer root](../crates/ui-gpui/src/lib.rs) assembles the window and applies snapshots. Follow the relevant control from its rendering code to its action:

- [Connection dialog](../crates/ui-gpui/src/connection_ui.rs) → [form pages](../crates/ui-gpui/src/connection_ui/pages.rs) → [profile editor](../crates/ui-gpui/src/profile_editor.rs). Saved profile selection and subscription updates live in [connection actions](../crates/ui-gpui/src/connection_actions.rs).
- [Sidebar](../crates/ui-gpui/src/sidebar_ui.rs) → [Topic](../crates/ui-gpui/src/sidebar_ui/topic.rs), [Value](../crates/ui-gpui/src/sidebar_ui/value.rs), [Publish](../crates/ui-gpui/src/sidebar_ui/publish.rs). Keep card ordering consistent with the scroll targets.
- [History actions](../crates/ui-gpui/src/history_actions.rs) handle export, clear and paging. [Republish](../crates/ui-gpui/src/republish.rs) prepares an editable message; the [composer](../crates/ui-gpui/src/composer.rs) guards pending edits and sends only on user action.
- [Preference actions](../crates/ui-gpui/src/preference_actions.rs) coordinate pending edits with incoming settings snapshots.

Run `cargo test --locked -p ui-gpui` and exercise the changed interaction in a disposable data directory. A startup smoke test alone does not exercise a control.
