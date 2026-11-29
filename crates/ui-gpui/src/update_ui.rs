use super::*;

gpui_kit::actions!(
    desktop_update,
    [
        CheckForUpdates,
        DownloadUpdate,
        InstallUpdate,
        OpenUpdateRelease,
        DismissUpdate
    ]
);

#[derive(Clone, Copy)]
pub enum UpdateButton {
    Download,
    Install,
    ViewRelease,
}

pub struct UpdateNotice {
    pub message: SharedString,
    pub primary: Option<UpdateButton>,
    pub show_release_link: bool,
    pub busy: bool,
}

#[derive(Default)]
pub struct UpdateBanner(pub Option<UpdateNotice>);

impl Global for UpdateBanner {}

pub(super) fn banner(cx: &App) -> Option<impl IntoElement> {
    let notice = cx.try_global::<UpdateBanner>()?.0.as_ref()?;
    Some(
        div()
            .id("desktop-update")
            .flex()
            .flex_wrap()
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .bg(cx.theme().muted)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .id("desktop-update-status")
                    .role(Role::Status)
                    .a11y_synthetic_children(|builder| {
                        builder
                            .parent_node()
                            .set_live(gpui_kit::accesskit::Live::Polite);
                    })
                    .flex_1()
                    .min_w(px(150.))
                    .text_sm()
                    .child(notice.message.clone()),
            )
            .when_some(notice.primary, |row, primary| {
                let (label, action): (_, Box<dyn Action>) = match primary {
                    UpdateButton::Download => ("Download", Box::new(DownloadUpdate)),
                    UpdateButton::Install => ("Install and Quit", Box::new(InstallUpdate)),
                    UpdateButton::ViewRelease => ("View Release", Box::new(OpenUpdateRelease)),
                };
                row.child(
                    Button::new("desktop-update-primary")
                        .primary()
                        .label(label)
                        .on_click(move |_, window, cx| {
                            window.dispatch_action(action.boxed_clone(), cx)
                        }),
                )
            })
            .when(notice.show_release_link, |row| {
                row.child(
                    Button::new("desktop-update-release")
                        .label("View Release")
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(OpenUpdateRelease), cx)
                        }),
                )
            })
            .when(!notice.busy, |row| {
                row.child(
                    Button::new("desktop-update-dismiss")
                        .label("Dismiss")
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(DismissUpdate), cx)
                        }),
                )
            }),
    )
}
