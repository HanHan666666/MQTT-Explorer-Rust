mod install;
mod release;

use crate::shutdown;
use gpui_kit::{component::WindowExt as _, *};
use install::PreparedInstall;
use release::{Release, UpdateResult};
use ui_gpui::{
    CheckForUpdates, DismissUpdate, DownloadUpdate, InstallUpdate, OpenUpdateRelease, UpdateBanner,
    UpdateButton, UpdateNotice,
};

#[derive(Default)]
struct Updater {
    release: Option<Release>,
    prepared: Option<PreparedInstall>,
    phase: Phase,
    quitting: bool,
}

impl Global for Updater {}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Checking {
        interactive: bool,
    },
    Preparing {
        cancel: async_channel::Sender<()>,
    },
    Cleaning,
    Installing,
}

pub(super) fn install(cx: &mut App) {
    cx.set_global(Updater::default());
    cx.set_global(UpdateBanner::default());
    cx.on_action(|_: &CheckForUpdates, cx| check(true, cx));
    cx.on_action(|_: &DownloadUpdate, cx| download(cx));
    cx.on_action(|_: &InstallUpdate, cx| install_and_quit(cx));
    cx.on_action(|_: &OpenUpdateRelease, cx| {
        if let Some(release) = &cx.global::<Updater>().release {
            cx.open_url(&release.page);
        }
    });
    cx.on_action(|_: &DismissUpdate, cx| {
        let updater = cx.global_mut::<Updater>();
        if matches!(updater.phase, Phase::Idle) {
            updater.release = None;
            discard_prepared(cx);
            cx.global_mut::<UpdateBanner>().0 = None;
        }
    });
}

pub(super) fn check_on_startup(cx: &mut App) {
    check(false, cx);
}

fn check(interactive: bool, cx: &mut App) {
    if shutdown::pending(cx) {
        return;
    }
    let updater = cx.global_mut::<Updater>();
    match &mut updater.phase {
        Phase::Checking {
            interactive: requested,
        } if interactive => {
            *requested = true;
            show(cx, "Checking GitHub for updates…", None, false, true);
            return;
        }
        Phase::Idle if updater.prepared.is_none() => {
            updater.release = None;
            updater.phase = Phase::Checking { interactive };
        }
        _ => return,
    }
    if interactive {
        show(cx, "Checking GitHub for updates…", None, false, true);
    }
    cx.spawn(async move |cx| {
        let result = work(|| runtime()?.block_on(release::check(install::package_suffix()))).await;
        cx.update(|cx| {
            let Phase::Checking { interactive } =
                std::mem::take(&mut cx.global_mut::<Updater>().phase)
            else {
                return;
            };
            match result {
                Ok(Some(release)) => {
                    let message = format!("Version {} is available.", release.version);
                    let can_download = release.package.is_some();
                    let button = if can_download {
                        UpdateButton::Download
                    } else {
                        UpdateButton::ViewRelease
                    };
                    cx.global_mut::<Updater>().release = Some(release);
                    show(cx, message, Some(button), can_download, false);
                }
                Ok(None) if interactive => show(
                    cx,
                    "You are using the latest stable release.",
                    None,
                    false,
                    false,
                ),
                Err(error) => {
                    tracing::debug!(%error, "Update check failed");
                    if interactive {
                        show(
                            cx,
                            "Could not check GitHub for updates. Try again later.",
                            None,
                            false,
                            false,
                        );
                    }
                }
                Ok(None) => {}
            }
        });
    })
    .detach();
}

fn download(cx: &mut App) {
    let updater = cx.global::<Updater>();
    if !matches!(updater.phase, Phase::Idle) || updater.prepared.is_some() || shutdown::pending(cx)
    {
        return;
    }
    let Some(release) = &updater.release else {
        return;
    };
    let Some(package) = release.package.clone() else {
        return;
    };
    let version = release.version.clone();
    let (cancel, canceled) = async_channel::bounded(1);
    cx.global_mut::<Updater>().phase = Phase::Preparing { cancel };
    show(
        cx,
        format!("Downloading and verifying version {version}…"),
        None,
        false,
        true,
    );
    cx.spawn(async move |cx| {
        let result = work(move || {
            let downloaded = runtime()?.block_on(async {
                tokio::select! {
                    biased;
                    _ = canceled.recv() => Ok(None),
                    result = package.download() => result.map(Some),
                }
            })?;
            match downloaded {
                Some(downloaded) if !canceled.is_closed() => {
                    PreparedInstall::prepare(downloaded, &version).map(Some)
                }
                _ => Ok(None),
            }
        })
        .await;
        cx.update(|cx| {
            let updater = cx.global_mut::<Updater>();
            updater.phase = Phase::Idle;
            if updater.quitting {
                if let Ok(prepared) = result {
                    updater.prepared = prepared;
                }
                discard_prepared(cx);
                return;
            }
            match result {
                Ok(Some(prepared)) => {
                    updater.prepared = Some(prepared);
                    show_ready(cx);
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(%error, "Could not prepare update");
                    show(
                        cx,
                        format!("Could not prepare the update: {error}"),
                        Some(UpdateButton::Download),
                        true,
                        false,
                    );
                }
            }
        });
    })
    .detach();
}

fn install_and_quit(cx: &mut App) {
    let Some(window) = cx
        .active_window()
        .or_else(|| cx.windows().into_iter().next())
    else {
        return;
    };
    cx.defer(move |cx| {
        let _ = window.update(cx, |_, window, cx| {
            let updater = cx.global::<Updater>();
            if !matches!(updater.phase, Phase::Idle)
                || updater.prepared.is_none()
                || shutdown::pending(cx)
            {
                return;
            }
            cx.global_mut::<Updater>().phase = Phase::Installing;
            show(cx, "Saving history before installation…", None, false, true);
            let handle = window.window_handle();
            shutdown::request_then(window, cx, move |saved, cx| {
                if saved {
                    start_installer(handle, cx);
                } else {
                    cx.global_mut::<Updater>().phase = Phase::Idle;
                    show_ready(cx);
                }
            });
        });
    });
}

fn start_installer(window: AnyWindowHandle, cx: &mut App) {
    let Some(prepared) = cx.global_mut::<Updater>().prepared.take() else {
        cx.quit();
        return;
    };
    cx.spawn(async move |cx| {
        let result = work(move || prepared.launch()).await;
        cx.update(|cx| match result {
            Ok(()) => cx.quit(),
            Err(error) => {
                tracing::error!(%error, "Could not start the update installer");
                let message = format!("{error}. Your history was saved. Reopen the app to retry or install from GitHub Releases.");
                let shown = window.update(cx, |_, window, cx| {
                        window.close_dialog(cx);
                        window.open_alert_dialog(cx, move |alert, _, _| {
                            alert.centered()
                                .title("Could not start the update installer")
                                .description(message.clone())
                                .keyboard(false)
                                .ok_text("Close Application")
                                .on_ok(|_, _, cx| { cx.quit(); true })
                        });
                    }).is_ok();
                if !shown { cx.quit(); }
            }
        });
    }).detach();
}

async fn work<T: Send + 'static>(
    operation: impl FnOnce() -> UpdateResult<T> + Send + 'static,
) -> UpdateResult<T> {
    let (sender, receiver) = async_channel::bounded(1);
    std::thread::Builder::new()
        .name("desktop-update".into())
        .spawn(move || {
            let result = operation();
            let _ = sender.try_send(result);
        })?;
    receiver.recv().await?
}

fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

fn show_ready(cx: &mut App) {
    if let Some(release) = &cx.global::<Updater>().release {
        let effect = if cfg!(target_os = "windows") {
            "Setup updates or installs the per-user copy, not a portable EXE."
        } else {
            "The installer replaces the installed app bundle."
        };
        let message = format!("Version {} is ready. {effect}", release.version);
        show(cx, message, Some(UpdateButton::Install), true, false);
    }
}

fn show(
    cx: &mut App,
    message: impl Into<SharedString>,
    primary: Option<UpdateButton>,
    show_release_link: bool,
    busy: bool,
) {
    cx.global_mut::<UpdateBanner>().0 = Some(UpdateNotice {
        message: message.into(),
        primary,
        show_release_link,
        busy,
    });
}

fn discard_prepared(cx: &mut App) {
    if let Some(prepared) = cx.global_mut::<Updater>().prepared.take() {
        cx.global_mut::<Updater>().phase = Phase::Cleaning;
        let clean = cx.background_executor().spawn(async move {
            let _prepared = prepared;
        });
        cx.spawn(async move |cx| {
            clean.await;
            cx.update(|cx| {
                let updater = cx.global_mut::<Updater>();
                updater.phase = Phase::Idle;
                if updater.quitting {
                    cx.quit();
                }
            });
        })
        .detach();
    } else if cx.global::<Updater>().quitting {
        cx.quit();
    }
}

pub(super) fn quit(cx: &mut App) {
    let updater = cx.global_mut::<Updater>();
    updater.quitting = true;
    match &updater.phase {
        Phase::Preparing { cancel } => {
            cancel.close();
        }
        Phase::Cleaning => {}
        _ => discard_prepared(cx),
    }
}

#[cfg(target_os = "macos")]
pub(super) use install::lock_running_bundle;

#[cfg(target_os = "macos")]
pub(super) fn handle_install_helper() -> bool {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--apply-staged-update")) {
        return false;
    }
    if let Err(error) = install::run_helper(args) {
        eprintln!("Could not install the update: {error}");
        let _ = std::process::Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(r#"display alert "Could not finish the update" message "Check that the app is installed in a writable folder, or install the new version from GitHub Releases." as critical"#)
            .status();
        std::process::exit(1);
    }
    true
}
