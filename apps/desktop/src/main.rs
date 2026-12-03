// Let Windows launch the release app without allocating a console first.
// Development builds and explicit console builds keep terminal diagnostics.
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions), not(feature = "console")),
    windows_subsystem = "windows"
)]

mod agent;
mod external_values;
mod instance;
mod shutdown;
mod update;
use app_core::{APP_NAME, CoreHandle};
use gpui_kit::{
    component::theme::{Theme, ThemeMode},
    *,
};

const APP_ID: &str = "io.github.hanhan666666.MQTTExplorerRust";

fn main() {
    #[cfg(target_os = "macos")]
    if update::handle_install_helper() {
        return;
    }
    let mut args = std::env::args().skip(1);
    let mut smoke_test = false;
    let mut data_dir = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                println!(
                    "{APP_NAME}\n\nUsage: {} [--data-dir PATH] [--smoke-test] [--help] [--version]\n\n  --data-dir PATH  Store application data in PATH\n  --smoke-test     Exit after a short native startup check\n  --help           Show this help\n  --version        Show the application version",
                    env!("CARGO_BIN_NAME")
                );
                return;
            }
            "--version" | "-V" => {
                println!("{APP_NAME} {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--smoke-test" => smoke_test = true,
            "--data-dir" => {
                let Some(path) = args.next() else {
                    eprintln!("--data-dir requires a path. Use --help for usage.");
                    std::process::exit(2);
                };
                data_dir = Some(std::path::PathBuf::from(path));
            }
            _ => {
                eprintln!("Unknown argument: {arg}. Use --help for usage.");
                std::process::exit(2);
            }
        }
    }
    // Surface renderer and platform failures that would otherwise leave a
    // blank native window without diagnostics. Keep normal output quiet.
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .try_init();
    if let Err(error) = run(data_dir, smoke_test) {
        eprintln!("Unable to start {APP_NAME}: {error}");
        std::process::exit(1);
    }
}

fn open_explorer(core: &CoreHandle, cx: &mut App) -> Result<(), Box<dyn std::error::Error>> {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1280.), px(800.)),
            cx,
        ))),
        window_min_size: Some(size(px(780.), px(520.))),
        app_id: Some(APP_ID.to_owned()),
        ..Default::default()
    };
    let handle = core.for_window();
    let (window_handle, explorer) = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| ui_gpui::Explorer::new(Ok(handle), window, cx))
    })?;
    ui_gpui::AgentUi::register(window_handle, &explorer, cx);
    window_handle.update(cx, |_, window, cx| {
        window.set_window_title(APP_NAME);
        window.on_window_should_close(cx, |window, cx| {
            if shutdown::pending(cx) {
                return false;
            }
            if cx.windows().len() > 1 {
                return true;
            }
            shutdown::request(window, cx);
            false
        });
        window.activate_window();
        cx.activate(true);
    })?;
    Ok(())
}

fn run(
    data_dir: Option<std::path::PathBuf>,
    smoke_test: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "macos")]
    let _bundle_lock = update::lock_running_bundle()?;
    let initialize_profiles = !smoke_test && data_dir.is_none();
    let dir = match data_dir {
        Some(path) => path,
        None => CoreHandle::default_directory()?,
    };
    let Some(primary) = instance::launch(&dir, smoke_test)? else {
        return Ok(());
    };
    let controller = if initialize_profiles {
        CoreHandle::open_desktop(dir.clone())?
    } else {
        CoreHandle::open(dir.clone())?
    };
    let requests = primary.requests.clone();
    let agent_service = if smoke_test {
        None
    } else {
        match agent::Service::start(dir.clone(), controller.clone()) {
            Ok(service) => Some(service),
            Err(error) => {
                tracing::warn!(%error, "Could not start Agent Integration");
                None
            }
        }
    };

    let application = gpui_kit::application()
        // The full catalog includes the workspace's pause, transport and action
        // icons, which are not all part of the component library's default set.
        .with_assets(gpui_kit::assets::AllAssets)
        .with_quit_mode(QuitMode::LastWindowClosed);
    #[cfg(target_os = "macos")]
    {
        let core = controller.clone();
        application.on_reopen(move |cx| {
            if !shutdown::pending(cx)
                && !cx.windows().is_empty()
                && let Err(error) = open_explorer(&core, cx)
            {
                eprintln!("Unable to reopen window: {error}");
            }
        });
    }
    let agent_ui = agent_service.as_ref().map(agent::Service::events);
    application.run(move |cx| {
        cx.set_app_identity(APP_ID, APP_NAME);
        gpui_kit::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        external_values::install(cx);
        shutdown::install(controller.clone(), cx);
        update::install(cx);
        if let Some(events) = agent_ui {
            agent::install(dir, events, cx);
        }
        if let Err(error) = open_explorer(&controller, cx) {
            eprintln!("Unable to open the main window: {error}");
            cx.quit();
            return;
        }
        let menu_core = controller.clone();
        cx.on_action(move |_: &ui_gpui::NewWindow, cx| {
            if !shutdown::pending(cx)
                && let Err(error) = open_explorer(&menu_core, cx)
            {
                eprintln!("Unable to open window: {error}");
            }
        });
        cx.spawn(async move |cx| {
            while let Ok(reply) = requests.recv().await {
                let opened = cx
                    .update(|cx| !shutdown::pending(cx) && open_explorer(&controller, cx).is_ok());
                let _ = reply.send(opened);
            }
        })
        .detach();
        // Exercise a real native window and normal app shutdown in a bounded run.
        // This is a lifecycle probe, not a substitute for interaction testing.
        if smoke_test {
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                cx.update(shutdown::quit);
            })
            .detach();
        } else {
            update::check_on_startup(cx);
        }
    });
    if let Some(service) = agent_service {
        service.stop();
    }
    drop(primary);
    Ok(())
}
