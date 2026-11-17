//! Minimal native rendering diagnostic, independent of core services and storage.
use gpui_kit::*;

struct RenderProbe;
impl Render for RenderProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(0xb52b3a))
            .text_color(rgb(0xffffff))
            .p_8()
            .child("Native rendering probe")
    }
}

fn main() {
    let _ = tracing_subscriber::fmt().with_env_filter("info").try_init();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| RenderProbe)
            })
            .expect("render probe window failed");
        });
}
