//! Keep the last window alive until the archive has finished writing.

use app_core::{CoreError, CoreHandle};
use gpui_kit::{component::WindowExt, *};

struct Shutdown {
    core: CoreHandle,
    pending: bool,
    complete: bool,
}

impl Global for Shutdown {}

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
    window.open_dialog(cx, |dialog, _, _| {
        dialog
            .title("Saving message history…")
            .child("The application will close when saving is complete.")
            .centered()
            .overlay_closable(false)
            .close_button(false)
            .keyboard(false)
    });
    cx.spawn(async move |cx| {
        let result = core.shutdown().await;
        cx.update(|cx| {
            let saved = result.is_ok();
            if let Err(error) = result {
                cx.global_mut::<Shutdown>().pending = false;
                let _ = handle.update(cx, |_, window, cx| {
                    window.close_dialog(cx);
                    window.open_alert_dialog(cx, move |alert, _, _| {
                        alert
                            .centered()
                            .title("Could not close the application")
                            .description(match error {
                                CoreError::Busy => "Wait for active work, including any exports, to finish. Then try closing again.",
                                _ => "The history archive did not finish saving. Check available disk space and whether the data folder is writable, then try closing again. The application is still open so you can retry.",
                            })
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
