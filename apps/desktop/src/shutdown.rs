//! Keep the last window alive until the archive has finished writing.

use app_core::{CoreError, CoreHandle, ShutdownProgress};
use gpui_kit::{component::WindowExt, *};
use std::time::{Duration, Instant};

struct Shutdown {
    core: CoreHandle,
    pending: bool,
    complete: bool,
}

impl Global for Shutdown {}

struct SavingStatus(Option<ShutdownProgress>);

impl Render for SavingStatus {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let text = match self.0 {
            Some(ShutdownProgress { saved, total }) => format!("Saved {saved} / {total} messages"),
            None => "Preparing to save…".into(),
        };
        div().child(text)
    }
}

pub(super) fn install(core: CoreHandle, cx: &mut App) {
    cx.set_global(Shutdown {
        core,
        pending: false,
        complete: false,
    });
    cx.on_action(|_: &ui_gpui::QuitApplication, cx| quit(cx));
    // Platform or session termination may bypass our regular window and menu
    // actions. GPUI only gives quit observers a short best-effort deadline.
    cx.on_app_quit(|cx| {
        let state = cx.global::<Shutdown>();
        let core = (!state.complete && !state.pending).then(|| state.core.clone());
        async move {
            if let Some(core) = core
                && let Err(error) = core.shutdown().await
            {
                eprintln!("Application shutdown failed: {error}");
            }
        }
    })
    .detach();
}

pub(super) fn pending(cx: &App) -> bool {
    cx.try_global::<Shutdown>()
        .is_some_and(|state| state.pending)
}

pub(super) fn quit(cx: &mut App) {
    let window = cx
        .active_window()
        .or_else(|| cx.windows().into_iter().next());
    if let Some(window) = window {
        // A menu action can be dispatched while GPUI has borrowed the window.
        // Open the shutdown dialog after that action releases the borrow.
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| request(window, cx));
        });
    } else {
        cx.quit();
    }
}

pub(super) fn request(window: &mut Window, cx: &mut App) {
    request_then(window, cx, |saved, cx| {
        if saved {
            super::update::quit(cx);
        }
    });
}

pub(super) fn request_then(
    window: &mut Window,
    cx: &mut App,
    finish: impl FnOnce(bool, &mut App) + 'static,
) {
    let state = cx.global_mut::<Shutdown>();
    if state.pending {
        return;
    }
    state.pending = true;
    let core = state.core.clone();
    let handle = window.window_handle();
    let status = cx.new(|_| SavingStatus(None));
    window.open_dialog(cx, {
        let status = status.clone();
        move |dialog, _, _| {
            dialog
                .title("Saving message history…")
                .child(status.clone())
                .child("The application will close when saving is complete.")
                .centered()
                .overlay_closable(false)
                .close_button(false)
                .keyboard(false)
        }
    });
    cx.spawn(async move |cx| {
        let started = Instant::now();
        let (progress, mut updates) = tokio::sync::watch::channel(None);
        let shutdown = core.shutdown_with_progress(progress);
        tokio::pin!(shutdown);
        let result = loop {
            tokio::select! {
                result = &mut shutdown => break result,
                Ok(()) = updates.changed() => {
                    let latest = *updates.borrow_and_update();
                    cx.update(|cx| status.update(cx, |status, cx| {
                        status.0 = latest;
                        cx.notify();
                    }));
                }
            }
        };
        cx.update(|cx| {
            let saved = result.is_ok();
            if let Err(error) = result {
                cx.global_mut::<Shutdown>().pending = false;
                let description = shutdown_failure(&error, started.elapsed());
                let _ = handle.update(cx, |_, window, cx| {
                    window.close_dialog(cx);
                    window.open_alert_dialog(cx, move |alert, _, _| {
                        alert
                            .centered()
                            .title("Could not close the application")
                            .description(description.clone())
                    });
                });
            } else {
                cx.global_mut::<Shutdown>().complete = true;
            }
            finish(saved, cx);
        });
    })
    .detach();
}

fn shutdown_failure(error: &CoreError, elapsed: Duration) -> SharedString {
    match error {
        CoreError::Busy => "Wait for active work, including any exports, to finish. Then try closing again.".into(),
        CoreError::ArchiveWrite { .. } => format!(
            "{error} Close attempt took {:.1} s. The application is still open. After resolving the problem, try closing again.",
            elapsed.as_secs_f64()
        ).into(),
        _ => "The history archive did not finish saving. The application is still open so you can retry.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::shutdown_failure;
    use app_core::CoreError;
    use std::time::Duration;

    #[test]
    fn archive_write_alert_preserves_the_reason_and_pending_count() {
        let error = CoreError::ArchiveWrite {
            reason: "The history database is busy or locked",
            sqlite_code: 5,
            pending: 42,
        };
        let message = shutdown_failure(&error, Duration::from_millis(5200));
        assert!(message.contains("busy or locked (SQLite code 5)"));
        assert!(message.contains("Pending messages: 42"));
        assert!(message.contains("5.2 s"));
        assert!(message.contains("The application is still open"));
    }
}
