//! Compact application menus. Editing actions target the previously focused
//! input through the component menu's action context and focus restoration.
use super::*;
use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};

impl Explorer {
    pub(super) fn menu_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let reset = cx.weak_entity();
        let settings = cx.weak_entity();
        let clear = cx.weak_entity();
        let can_clear = self.selected_connection.is_some();
        let edit_view = cx.weak_entity();
        div()
            .h(px(22.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .bg(cx.theme().muted)
            .child(
                Button::new("application-menu")
                    .ghost()
                    .h(px(22.))
                    .label("Application")
                    .dropdown_menu(|menu, _, _| {
                        menu.item(PopupMenuItem::new("About Application").on_click(
                            |_, window, cx| {
                                window.open_alert_dialog(cx, |alert, _, _| {
                                    alert.title("MQTT Explorer Next").description(
                                        "An independent native MQTT client built with Rust and GPUI. Version 0.1.0 — experimental local evaluation build.",
                                    )
                                });
                            },
                        ))
                        .separator()
                        .item(PopupMenuItem::new("Quit").on_click(|_, _, cx| cx.quit()))
                    }),
            )
            .child(
                Button::new("edit-menu")
                    .ghost()
                    .h(px(22.))
                    .label("Edit")
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| {
                        if this.last_edit_focus.as_ref().is_some_and(|focus| !focus.is_focused(window)) {
                            this.last_edit_focus = None;
                        }
                        cx.notify();
                    }))
                    .dropdown_menu(move |menu, _, cx| {
                        let editing_focus = edit_view.upgrade().and_then(|view| view.read(cx).last_edit_focus.clone());
                        let enabled = editing_focus.is_some();
                        menu.when_some(editing_focus.clone(), |menu, focus| menu.action_context(focus))
                            .item(PopupMenuItem::new("Undo").disabled(!enabled).action(Box::new(Undo)))
                            .item(PopupMenuItem::new("Redo").disabled(!enabled).action(Box::new(Redo)))
                            .separator()
                            .item(PopupMenuItem::new("Cut").disabled(!enabled).action(Box::new(Cut)))
                            .item(PopupMenuItem::new("Copy").disabled(!enabled).action(Box::new(Copy)))
                            .item(PopupMenuItem::new("Paste").disabled(!enabled).action(Box::new(Paste)))
                            .item(PopupMenuItem::new("Select All").disabled(!enabled).action(Box::new(SelectAll)))
                    }),
            )
            .child(
                Button::new("view-menu")
                    .ghost()
                    .h(px(22.))
                    .label("View")
                    .dropdown_menu(move |menu, _, _| {
                        let reset = reset.clone();
                        let settings = settings.clone();
                        let clear = clear.clone();
                        menu.item(PopupMenuItem::new("Reset pane sizes").on_click(move |_, _, cx| {
                            let _ = reset.update(cx, |this, cx| {
                                this.split_fraction = 0.6;
                                cx.notify();
                            });
                        }))
                        .item(PopupMenuItem::new("Settings").on_click(move |_, window, cx| {
                            let _ = settings.update(cx, |this, cx| this.open_settings(window, cx));
                        }))
                        .separator()
                        .item(PopupMenuItem::new("Clear connection history").disabled(!can_clear).on_click(move |_, window, cx| {
                            let _ = clear.update(cx, |this, cx| this.confirm_clear(false, window, cx));
                        }))
                    }),
            )
            .into_any_element()
    }
}
