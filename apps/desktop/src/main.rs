// Let Windows launch the release app without allocating a console first.
// Development builds and explicit console builds keep terminal diagnostics.
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions), not(feature = "console")),
    windows_subsystem = "windows"
)]

mod instance;
use app_core::CoreHandle;
use gpui_kit::{
    component::theme::{Theme, ThemeMode},
    *,
};

fn main() {
    let mut args = std::env::args().skip(1);
    let mut smoke_test = false;
    let mut data_dir = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                println!(
                    "MQTT Explorer Next\n\nUsage: desktop [--data-dir PATH] [--smoke-test] [--help] [--version]\n\n  --data-dir PATH  Store application data in PATH\n  --smoke-test     Exit after a short native startup check\n  --help           Show this help\n  --version        Show the application version"
                );
                return;
            }
            "--version" | "-V" => {
                println!("MQTT Explorer Next {}", env!("CARGO_PKG_VERSION"));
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
        eprintln!("Unable to start MQTT Explorer Next: {error}");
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
        ..Default::default()
    };
    let handle = core.for_window();
    let (window_handle, _) = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| ui_gpui::Explorer::new(Ok(handle), window, cx))
    })?;
    window_handle.update(cx, |_, window, cx| {
        window.set_window_title("MQTT Explorer Next");
        window.activate_window();
        cx.activate(true);
    })?;
    Ok(())
}

fn run(
    data_dir: Option<std::path::PathBuf>,
    smoke_test: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = match data_dir {
        Some(path) => path,
        None => CoreHandle::default_directory()?,
    };
    let Some(primary) = instance::launch(&dir, smoke_test)? else {
        return Ok(());
    };
    let controller = CoreHandle::open(dir)?;
    let requests = primary.requests.clone();

    let application = gpui_kit::application()
        // The full catalog includes the workspace's pause, transport and action
        // icons, which are not all part of the component library's default set.
        .with_assets(gpui_kit::assets::AllAssets)
        .with_quit_mode(QuitMode::LastWindowClosed);
    #[cfg(target_os = "macos")]
    {
        let core = controller.clone();
        application.on_reopen(move |cx| {
            if !cx.windows().is_empty()
                && let Err(error) = open_explorer(&core, cx)
            {
                eprintln!("Unable to reopen window: {error}");
            }
        });
    }
    application.run(move |cx| {
        gpui_kit::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        // GPUI waits for quit observers up to its shutdown timeout. Flush
        // and stop the core before the process releases its worker.
        {
            let core = controller.clone();
            cx.on_app_quit(move |_| {
                let core = core.clone();
                async move {
                    if let Err(error) = core.shutdown().await {
                        eprintln!("Application shutdown failed: {error}");
                    }
                }
            })
            .detach();
        }
        if let Err(error) = open_explorer(&controller, cx) {
            eprintln!("Unable to open the main window: {error}");
            cx.quit();
            return;
        }
        let menu_core = controller.clone();
        cx.on_action(move |_: &ui_gpui::NewWindow, cx| {
            if let Err(error) = open_explorer(&menu_core, cx) {
                eprintln!("Unable to open window: {error}");
            }
        });
        cx.spawn(async move |cx| {
            while let Ok(reply) = requests.recv().await {
                let opened = cx.update(|cx| open_explorer(&controller, cx).is_ok());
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
                cx.update(|cx| cx.quit());
            })
            .detach();
        }
    });
    drop(primary);
    Ok(())
}
