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
    // Configuration and service startup can touch disk; do it before GPUI starts.
    let controller = std::thread::spawn(move || match data_dir {
        Some(path) => app_core::CoreHandle::open(path),
        None => app_core::CoreHandle::open_default(),
    })
    .join()
    .expect("application service startup thread failed");

    gpui_kit::application()
        // The full catalog includes the workspace's pause, transport and action
        // icons, which are not all part of the component library's default set.
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(780.), px(520.))),
                ..Default::default()
            };
            // GPUI waits for quit observers up to its shutdown timeout. Flush
            // and stop the core before the process releases its worker.
            if let Ok(core) = &controller {
                let core = core.clone();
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
            let (handle, _) = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| ui_gpui::Explorer::new(controller, window, cx))
            })
            .expect("failed to open desktop window");
            handle
                .update(cx, |_, window, _| {
                    window.set_window_title("MQTT Explorer Next")
                })
                .expect("failed to set window title");
            cx.activate(true);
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
}
