//! Shared actions keep native menus, the compact menu bar and keys consistent.
use super::*;
use gpui_kit::base::actions::{SelectLeft, SelectRight};
use gpui_kit::component::{
    Sizable as _,
    input::{Copy, Cut, Paste, Redo, SelectAll, Undo},
    link::Link,
    menu::{PopupMenu, PopupMenuItem},
};

gpui_kit::actions!(
    explorer,
    [
        AboutApplication,
        NewWindow,
        DeveloperTools,
        QuitApplication,
        DefaultSize,
        IncreaseSize,
        ReduceSize,
        OpenMenuBar,
        OpenApplicationMenu,
        OpenEditMenu,
        OpenViewMenu
    ]
);

pub(super) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-n"
            } else {
                "ctrl-n"
            },
            NewWindow,
            None,
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-0"
            } else {
                "ctrl-0"
            },
            DefaultSize,
            None,
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-+"
            } else {
                "ctrl-+"
            },
            IncreaseSize,
            None,
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-="
            } else {
                "ctrl-="
            },
            IncreaseSize,
            None,
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-shift-="
            } else {
                "ctrl-shift-="
            },
            IncreaseSize,
            None,
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd--"
            } else {
                "ctrl--"
            },
            ReduceSize,
            None,
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-alt-i"
            } else {
                "ctrl-alt-i"
            },
            DeveloperTools,
            None,
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-z"
            } else {
                "ctrl-z"
            },
            Undo,
            None,
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-shift-z"
            } else {
                "ctrl-shift-z"
            },
            Redo,
            None,
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-x"
            } else {
                "ctrl-x"
            },
            Cut,
            None,
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-c"
            } else {
                "ctrl-c"
            },
            Copy,
            None,
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-v"
            } else {
                "ctrl-v"
            },
            Paste,
            None,
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-a"
            } else {
                "ctrl-a"
            },
            SelectAll,
            None,
        ),
    ]);
    if cfg!(target_os = "macos") {
        cx.bind_keys([KeyBinding::new("cmd-q", QuitApplication, None)]);
    } else {
        cx.bind_keys([
            KeyBinding::new("f10", OpenMenuBar, None),
            KeyBinding::new("alt-a", OpenApplicationMenu, None),
            KeyBinding::new("alt-e", OpenEditMenu, None),
            KeyBinding::new("alt-v", OpenViewMenu, None),
        ]);
    }
    let menus = || {
        vec![
            Menu::new("Application").items([
                MenuItem::action("New Window", NewWindow),
                MenuItem::action("About Application", AboutApplication),
                MenuItem::action("Check for Updates…", CheckForUpdates),
                MenuItem::separator(),
                MenuItem::action("Dev Tools", DeveloperTools),
                MenuItem::action("Quit", QuitApplication),
            ]),
            Menu::new("Edit").items([
                MenuItem::action("Undo", Undo),
                MenuItem::action("Redo", Redo),
                MenuItem::separator(),
                MenuItem::action("Cut", Cut),
                MenuItem::action("Copy", Copy),
                MenuItem::action("Paste", Paste),
                MenuItem::action("Select All", SelectAll),
            ]),
            Menu::new("View").items([
                MenuItem::action("Default size", DefaultSize),
                MenuItem::action("Increase size", IncreaseSize),
                MenuItem::action("Reduce size", ReduceSize),
            ]),
        ]
    };
    cx.set_menus(menus());
    gpui_kit::base::GlobalState::global_mut(cx)
        .set_app_menus(menus().into_iter().map(Menu::owned).collect());
}

/// A menu bar with an explicit keyboard entry point and the original focus
/// retained as the target for edit commands.
#[derive(Default)]
pub(super) struct ExplorerMenuBar {
    selected: Option<usize>,
    action_context: Option<FocusHandle>,
    popup: Option<Entity<PopupMenu>>,
    subscription: Option<Subscription>,
}

impl ExplorerMenuBar {
    pub(super) fn toggle_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_some() {
            self.close(window, cx);
        } else {
            self.open(0, window, cx);
        }
    }

    pub(super) fn open(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= 3 {
            return;
        }
        if self.selected.is_none() {
            self.action_context = window.focused(cx);
        }
        self.selected = Some(index);
        let action_context = self.action_context.clone();
        let popup = PopupMenu::build(window, cx, move |menu, _, _| {
            let menu = if let Some(focus) = action_context {
                menu.action_context(focus)
            } else {
                menu
            };
            match index {
                0 => menu
                    .item(PopupMenuItem::new("New Window").action(Box::new(NewWindow)))
                    .item(
                        PopupMenuItem::new("About Application").action(Box::new(AboutApplication)),
                    )
                    .item(
                        PopupMenuItem::new("Check for Updates…").action(Box::new(CheckForUpdates)),
                    )
                    .separator()
                    .item(PopupMenuItem::new("Dev Tools").action(Box::new(DeveloperTools)))
                    .item(PopupMenuItem::new("Quit").action(Box::new(QuitApplication))),
                1 => menu
                    .item(PopupMenuItem::new("Undo").action(Box::new(Undo)))
                    .item(PopupMenuItem::new("Redo").action(Box::new(Redo)))
                    .separator()
                    .item(PopupMenuItem::new("Cut").action(Box::new(Cut)))
                    .item(PopupMenuItem::new("Copy").action(Box::new(Copy)))
                    .item(PopupMenuItem::new("Paste").action(Box::new(Paste)))
                    .item(PopupMenuItem::new("Select All").action(Box::new(SelectAll))),
                _ => menu
                    .item(PopupMenuItem::new("Default size").action(Box::new(DefaultSize)))
                    .item(PopupMenuItem::new("Increase size").action(Box::new(IncreaseSize)))
                    .item(PopupMenuItem::new("Reduce size").action(Box::new(ReduceSize))),
            }
        });
        self.subscription = Some(cx.subscribe_in(&popup, window, |this, _, _, _, cx| {
            this.selected = None;
            this.popup = None;
            this.subscription = None;
            this.action_context = None;
            cx.notify();
        }));
        popup.focus_handle(cx).focus(window, cx);
        self.popup = Some(popup);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = None;
        self.popup = None;
        self.subscription = None;
        if let Some(focus) = self.action_context.take() {
            focus.focus(window, cx);
        }
        cx.notify();
    }
}

impl Render for ExplorerMenuBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.selected;
        let popup = self.popup.clone();
        div()
            .id("explorer-menu-bar")
            .role(Role::MenuBar)
            .key_context("AppMenuBar")
            .on_action(cx.listener(|this, _: &SelectLeft, window, cx| {
                if let Some(index) = this.selected {
                    this.open((index + 2) % 3, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SelectRight, window, cx| {
                if let Some(index) = this.selected {
                    this.open((index + 1) % 3, window, cx);
                }
            }))
            .flex()
            .items_center()
            .size_full()
            .children(["Application", "Edit", "View"].into_iter().enumerate().map(
                |(index, label)| {
                    div()
                        .id(index)
                        .relative()
                        .on_hover(cx.listener(move |this, hovered, window, cx| {
                            if *hovered && this.selected.is_some() && this.selected != Some(index) {
                                this.open(index, window, cx);
                            }
                        }))
                        .child(
                            Button::new("menu-button")
                                .small()
                                .py_0p5()
                                .compact()
                                .ghost()
                                .label(label)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
                                        window.prevent_default();
                                        cx.stop_propagation();
                                        if this.selected == Some(index) {
                                            this.close(window, cx);
                                        } else {
                                            this.open(index, window, cx);
                                        }
                                    }),
                                )
                                .on_click(cx.listener(move |this, event, window, cx| {
                                    if !matches!(event, ClickEvent::Mouse(_)) {
                                        if this.selected == Some(index) {
                                            this.close(window, cx);
                                        } else {
                                            this.open(index, window, cx);
                                        }
                                    }
                                })),
                        )
                        .when(selected == Some(index), |d| {
                            d.when_some(popup.clone(), |d, popup| {
                                d.child(deferred(
                                    anchored()
                                        .anchor(Anchor::TopLeft)
                                        .snap_to_window_with_margin(px(8.))
                                        .child(div().size_full().occlude().top_1().child(popup)),
                                ))
                            })
                        })
                },
            ))
    }
}

impl Explorer {
    pub(super) fn change_zoom(&mut self, steps: u8, window: &mut Window, cx: &mut Context<Self>) {
        self.zoom_steps = steps.clamp(5, 20);
        let scale = f32::from(self.zoom_steps) / 10.;
        gpui_kit::component::theme::Theme::update(cx, |theme| {
            theme.font_size = px(16. * scale);
            theme.mono_font_size = px(13. * scale);
        });
        window.refresh();
        cx.notify();
    }
    pub(super) fn show_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.open_alert_dialog(cx, |alert, _, _| {
            alert
                .title(app_core::APP_NAME)
                .description(concat!(
                    "Independent native MQTT client built with Rust and GPUI. Version ",
                    env!("CARGO_PKG_VERSION"),
                    ". Layout and interactions follow MQTT Explorer."
                ))
                .child(
                    div().flex().child(
                        Link::new("about-github")
                            .href("https://github.com/HanHan666666/MQTT-Explorer-Rust")
                            .child("GitHub project page"),
                    ),
                )
        });
    }
    pub(super) fn show_dev_tools(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A native client has no browser DOM or JavaScript console. Show real
        // service diagnostics in the equivalent developer-tools entry.
        let diagnostics = self.snapshot.as_ref().map(|s| format!(
            "Native renderer: GPUI\nProfiles: {}\nHot payloads: {} bytes\nArchive: {} bytes\nArchive batches: {}\nFailed batches: {}\nZoom: {}%\nStorage degraded: {}",
            s.profiles.len(),s.hot_bytes,s.archive_bytes,s.archive_metrics.batches,s.archive_metrics.failed_batches,self.zoom_steps*10,s.degraded
        )).unwrap_or_else(||"Application service is starting".into());
        window.open_alert_dialog(cx, move |alert, _, _| {
            alert.title("Dev Tools").description(diagnostics.clone())
        });
    }
    pub(super) fn menu_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .h(ui_px(22., cx))
            .flex_shrink_0()
            .bg(cx.theme().muted)
            .child(self.app_menu.clone())
            .into_any_element()
    }
}
