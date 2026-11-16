use gpui_kit::{
    component::theme::{Theme, ThemeMode},
    *,
};

fn main() {
    let smoke_test = std::env::args().any(|arg| arg == "--smoke-test");
    // Prepare the list metadata away from GPUI before entering its event loop.
    // This immutable synthetic data has a fixed height for every row.
    let item_sizes = std::thread::spawn(|| {
        (0..100_000)
            .map(|_| size(px(240.), px(30.)))
            .collect::<Vec<_>>()
    })
    .join()
    .expect("sample data generator failed");

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(780.), px(520.))),
                ..Default::default()
            };
            let (handle, _) = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| ui_gpui::Explorer::new(item_sizes, window, cx))
            })
            .expect("failed to open desktop window");
            handle
                .update(cx, |_, window, _| {
                    window.set_window_title("MQTT Explorer Next — UI Spike")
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
