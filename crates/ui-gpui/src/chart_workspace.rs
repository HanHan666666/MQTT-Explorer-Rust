//! Persisted, independently refreshed charts for the active connection.

use crate::{
    chart_data::{self, ChartData},
    chart_ui::{self, ChartIcon, ChartInteraction, ChartOptions, chart_button},
    text_menu, ui_px,
};
use app_core::{
    Compression, CoreHandle,
    config::{
        ChartInterpolation, ChartWidth, MAX_CHART_TIME_RANGE_SECONDS, SavedChart, TimeFormat,
    },
};
use domain::{ConnectionId, MessageId, TopicName};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme, Icon, WindowExt as _,
        input::InputState,
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    },
    prelude::FluentBuilder as _,
    *,
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};

const MAX_ACTIVE_CHARTS: usize = 12;
const MAX_SAVED_CHARTS: usize = 64;

pub(super) enum AddChart {
    Added,
    AlreadyAdded,
    LimitReached,
}

pub(super) enum ChartWorkspaceEvent {
    Changed(Vec<SavedChart>),
}
impl EventEmitter<ChartWorkspaceEvent> for ChartWorkspace {}

enum CardEvent {
    Changed(SavedChart),
    Remove,
    MoveUp,
}
impl EventEmitter<CardEvent> for ChartCard {}

pub(super) struct ChartWorkspace {
    core: Option<CoreHandle>,
    charts: Vec<SavedChart>,
    connection: Option<ConnectionId>,
    cards: Vec<Entity<ChartCard>>,
    time_format: TimeFormat,
    subscriptions: Vec<Subscription>,
    needs_rebuild: bool,
    visible: bool,
    _poll: Task<()>,
}

impl ChartWorkspace {
    pub(super) fn new(core: Option<CoreHandle>, cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                if weak
                    .update(cx, |this, cx| {
                        if this.visible && !this.needs_rebuild {
                            for card in &this.cards {
                                card.update(cx, |card, cx| card.refresh(cx));
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            core,
            charts: Vec::new(),
            connection: None,
            cards: Vec::new(),
            time_format: TimeFormat::default(),
            subscriptions: Vec::new(),
            needs_rebuild: false,
            visible: false,
            _poll: poll,
        }
    }

    pub(super) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if !visible || !self.needs_rebuild {
            for card in &self.cards {
                card.update(cx, |card, cx| {
                    if visible {
                        card.refresh(cx);
                    } else {
                        card.cancel();
                    }
                });
            }
        }
        cx.notify();
    }

    pub(super) fn set_charts(&mut self, charts: Vec<SavedChart>, cx: &mut Context<Self>) {
        if self.charts != charts {
            self.charts = charts;
            self.needs_rebuild = true;
            cx.notify();
        }
    }

    pub(super) fn invalidate_history(&mut self, cx: &mut Context<Self>) {
        let visible = self.visible;
        for card in &self.cards {
            card.update(cx, |card, cx| {
                // Paused cards must release old samples as well. Keep the pause
                // and all chart settings, but reject any in-flight old read.
                card.cancel();
                card.data = None;
                card.hover = None;
                card.error = None;
                card.cleared_at = None;
                if visible {
                    card.refresh(cx);
                }
                cx.notify();
            });
        }
    }

    pub(super) fn set_time_format(&mut self, time_format: TimeFormat, cx: &mut Context<Self>) {
        if self.time_format == time_format {
            return;
        }
        self.time_format = time_format;
        // A display change must leave the card's sample data and pause state intact.
        for card in &self.cards {
            card.update(cx, |card, cx| {
                card.time_format = time_format;
                cx.notify();
            });
        }
    }

    pub(super) fn set_connection(
        &mut self,
        connection: Option<ConnectionId>,
        cx: &mut Context<Self>,
    ) {
        if self.connection != connection {
            for card in &self.cards {
                card.update(cx, |card, _| card.cancel());
            }
            self.connection = connection;
            self.needs_rebuild = true;
            cx.notify();
        }
    }

    pub(super) fn add_chart(&mut self, chart: SavedChart, cx: &mut Context<Self>) -> AddChart {
        if self.charts.iter().any(|existing| {
            existing.connection_id == chart.connection_id
                && existing.topic == chart.topic
                && existing.path == chart.path
                && existing.compression == chart.compression
        }) {
            // Repeated clicks must not erase a card's color, ranges or pause state.
            return AddChart::AlreadyAdded;
        }
        if self.charts.len() >= MAX_SAVED_CHARTS {
            return AddChart::LimitReached;
        }
        self.charts.push(chart);
        self.needs_rebuild = true;
        cx.notify();
        cx.emit(ChartWorkspaceEvent::Changed(self.charts.clone()));
        AddChart::Added
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.needs_rebuild = false;
        let mut previous = std::mem::take(&mut self.cards);
        self.subscriptions.clear();
        for (index, config) in self
            .charts
            .iter()
            .enumerate()
            .filter(|(_, chart)| Some(chart.connection_id) == self.connection)
            .take(MAX_ACTIVE_CHARTS)
        {
            let config = config.clone();
            let core = self.core.clone();
            let card = if let Some(position) = previous
                .iter()
                .position(|card| card.read(cx).config == config)
            {
                previous.remove(position)
            } else {
                cx.new(|_| ChartCard::new(config, core, self.time_format))
            };
            self.subscriptions
                .push(cx.subscribe(&card, move |this, _, event, cx| {
                    if this.needs_rebuild {
                        return;
                    }
                    match event {
                        CardEvent::Changed(config) => {
                            if let Some(chart) = this.charts.get_mut(index) {
                                *chart = config.clone();
                            }
                        }
                        CardEvent::Remove => {
                            if index < this.charts.len() {
                                this.charts.remove(index);
                            }
                        }
                        CardEvent::MoveUp => {
                            if let Some(previous) = (0..index)
                                .rev()
                                .find(|&i| Some(this.charts[i].connection_id) == this.connection)
                            {
                                this.charts.swap(previous, index);
                            } else {
                                return;
                            }
                        }
                    }
                    cx.emit(ChartWorkspaceEvent::Changed(this.charts.clone()));
                    // Recalculate card order and keep existing runtime state.
                    if matches!(event, CardEvent::Remove | CardEvent::MoveUp) {
                        this.needs_rebuild = true;
                    }
                    cx.notify();
                }));
            if self.visible {
                card.update(cx, |card, cx| card.refresh(cx));
            }
            self.cards.push(card);
        }
        for card in previous {
            card.update(cx, |card, _| card.cancel());
        }
    }
}

impl Render for ChartWorkspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.needs_rebuild {
            self.rebuild(cx);
        }
        let count = self
            .charts
            .iter()
            .filter(|chart| Some(chart.connection_id) == self.connection)
            .count();
        div()
            .id("saved-charts-workspace")
            .role(Role::Group)
            .aria_label("Saved charts for the selected connection")
            .w_full()
            .p(ui_px(4., cx))
            .flex()
            .flex_wrap()
            .children(self.cards.iter().map(|card| {
                let width = card.read(cx).config.width;
                let fraction = match width {
                    ChartWidth::Big => 1.0,
                    ChartWidth::Medium => 0.5,
                    ChartWidth::Small => 1.0 / 3.0,
                    ChartWidth::Auto if count == 1 => 1.0,
                    ChartWidth::Auto if count < 5 => 0.5,
                    ChartWidth::Auto => 1.0 / 3.0,
                };
                let config = &card.read(cx).config;
                div()
                    .id(SharedString::from(format!(
                        "chart-{}-{}-{:?}-{:?}",
                        config.connection_id.0, config.topic, config.path, config.compression
                    )))
                    .w(relative(fraction))
                    .min_w(ui_px(128., cx))
                    .p(ui_px(4., cx))
                    .child(card.clone())
            }))
            .when(count > MAX_ACTIVE_CHARTS, |d| {
                d.child(
                    div()
                        .w_full()
                        .text_xs()
                        .child(format!("Showing {MAX_ACTIVE_CHARTS} of {count} charts")),
                )
            })
            .when(count == 0, |d| {
                d.child(
                    div()
                        .w_full()
                        .p_2()
                        .text_sm()
                        .child("No charts selected. Add a numeric value from the Value panel."),
                )
            })
    }
}

struct ChartCard {
    config: SavedChart,
    core: Option<CoreHandle>,
    time_format: TimeFormat,
    data: Option<ChartData>,
    loading: bool,
    revision: u64,
    cancellation: Arc<AtomicBool>,
    paused_at: Option<SystemTime>,
    cleared_at: Option<SystemTime>,
    hover: Option<MessageId>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    error: Option<String>,
}

impl Drop for ChartCard {
    fn drop(&mut self) {
        self.cancellation.store(true, Ordering::Relaxed);
    }
}

impl ChartInteraction for ChartCard {
    fn set_chart_hover(&mut self, hover: Option<MessageId>) {
        self.hover = hover;
    }
    fn chart_hover(&self) -> Option<MessageId> {
        self.hover
    }
}

impl ChartCard {
    fn new(config: SavedChart, core: Option<CoreHandle>, time_format: TimeFormat) -> Self {
        Self {
            config,
            core,
            time_format,
            data: None,
            loading: false,
            revision: 0,
            cancellation: Arc::new(AtomicBool::new(false)),
            paused_at: None,
            cleared_at: None,
            hover: None,
            bounds: Rc::new(Cell::new(None)),
            error: None,
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(CardEvent::Changed(self.config.clone()));
        cx.notify();
    }

    fn cancel(&mut self) {
        self.cancellation.store(true, Ordering::Relaxed);
        self.revision = self.revision.wrapping_add(1);
        self.loading = false;
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.paused_at.is_some() {
            return;
        }
        let Some(core) = self.core.clone() else {
            return;
        };
        let Ok(topic) = TopicName::new(self.config.topic.clone()) else {
            return;
        };
        self.loading = true;
        self.revision = self.revision.wrapping_add(1);
        let revision = self.revision;
        let connection = self.config.connection_id;
        let path = self.config.path.clone();
        let compression = self.config.compression;
        let previous = self.data.clone();
        self.cancellation.store(true, Ordering::Relaxed);
        self.cancellation = Arc::new(AtomicBool::new(false));
        let cancellation = self.cancellation.clone();
        cx.spawn(async move |weak, cx| {
            let result = match core.topic_id(connection, topic).await {
                Ok(id) => {
                    chart_data::load_chart_cached(
                        core,
                        connection,
                        id,
                        path,
                        compression,
                        previous,
                        cancellation,
                    )
                    .await
                }
                Err(app_core::CoreError::NotFound) => Ok(ChartData::default()),
                Err(error) => Err(error),
            };
            let _ = weak.update(cx, |this, cx| {
                if this.revision != revision {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(mut data) => {
                        if let Some(after) = this.cleared_at {
                            data.points.retain(|point| point.received_at > after);
                        }
                        this.data = Some(data);
                        this.error = None;
                    }
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ChartCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Freeze the time window as well as the samples when this card is paused.
        let options = ChartOptions::for_card(
            &self.config,
            self.paused_at.unwrap_or_else(SystemTime::now),
            self.time_format,
        );
        let data = self
            .data
            .as_ref()
            .map(|data| data.series_since(options.time_start))
            .unwrap_or_default();
        let topic = self.config.topic.clone();
        let field = self.config.path.clone();
        let decode_label = match self.config.compression {
            Compression::Auto => None,
            Compression::Original => Some("Original"),
            Compression::Codec(codec) => Some(codec.label()),
        };
        let label = field.as_ref().map_or_else(
            || format!("Chart: {topic}"),
            |path| format!("Chart: {path} on {topic}"),
        );
        let paused = self.paused_at.is_some();
        let (pause, glyph) = if paused {
            ("Resume chart", ChartIcon::Resume)
        } else {
            ("Pause chart", ChartIcon::Pause)
        };
        let tool = |id, label, glyph| chart_button(id, label, glyph, 32., 22., cx);
        let settings = tool("chart-options", "Chart settings", ChartIcon::Settings);
        let pause = tool("pause-chart", pause, glyph);
        let remove = tool("remove-chart", "Remove chart", ChartIcon::Close);
        let view = cx.weak_entity();
        let config = self.config.clone();
        let ink = cx.theme().foreground;
        chart_ui::chart_paper(cx)
            .id("saved-chart")
            .role(Role::Group)
            .aria_label(label)
            .w_full()
            .min_w_0()
            .p(ui_px(8., cx))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_start()
                    .min_w_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(ui_px(12., cx))
                            .line_height(ui_px(20., cx))
                            .text_color(ink)
                            .child(div().truncate().child({
                                let name = field.clone().unwrap_or_else(|| topic.clone());
                                match decode_label {
                                    Some(label) => format!("{name} · {label}"),
                                    None => name,
                                }
                            }))
                            .child(div().truncate().child(if field.is_some() {
                                topic
                            } else {
                                "\u{a0}".to_owned()
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .child(
                                pause
                                    .toggled(paused)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.paused_at.take().is_some() {
                                            this.refresh(cx);
                                        } else {
                                            this.paused_at = Some(SystemTime::now());
                                            this.cancel();
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(settings.dropdown_menu_with_anchor(
                                Anchor::TopRight,
                                move |menu, window, cx| {
                                    settings_menu(menu, &config, view.clone(), window, cx)
                                },
                            ))
                            .child(
                                remove.on_click(
                                    cx.listener(|_, _, _, cx| cx.emit(CardEvent::Remove)),
                                ),
                            ),
                    ),
            )
            .when_some(self.error.clone(), |d, error| {
                d.child(div().text_xs().child(error))
            })
            .child(chart_ui::render_chart(
                data,
                self.hover,
                self.bounds.clone(),
                options,
                self.loading,
                cx,
            ))
    }
}

fn config_choice<T: Copy + PartialEq + 'static>(
    name: &'static str,
    current: T,
    value: T,
    card: WeakEntity<ChartCard>,
    set: fn(&mut SavedChart, T),
) -> PopupMenuItem {
    PopupMenuItem::new(name)
        .checked(current == value)
        .on_click(move |_, _, cx| {
            let _ = card.update(cx, |card, cx| {
                set(&mut card.config, value);
                card.changed(cx);
            });
        })
}

fn settings_menu(
    menu: PopupMenu,
    config: &SavedChart,
    card: WeakEntity<ChartCard>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let y_card = card.clone();
    let time_card = card.clone();
    let curve_card = card.clone();
    let size_card = card.clone();
    let color_card = card.clone();
    let clear_card = card.clone();
    let (time, curve, width, color) = (
        config.time_range_seconds,
        config.interpolation,
        config.width,
        config.color,
    );
    let axis_icon = || Some(Icon::new(IconName::ChartNoAxesColumn));
    menu.item(
        PopupMenuItem::new(AxisSetting::Y.title())
            .icon(IconName::ChartNoAxesColumn)
            .on_click(move |_, window, cx| edit_axis(AxisSetting::Y, y_card.clone(), window, cx)),
    )
    .submenu_with_icon(
        axis_icon(),
        AxisSetting::Time.title(),
        window,
        cx,
        move |menu, _, _| {
            let menu = [
                ("All", None),
                ("10s", Some(10)),
                ("30s", Some(30)),
                ("1m", Some(60)),
                ("5m", Some(300)),
                ("15m", Some(900)),
                ("1h", Some(3600)),
                ("6h", Some(21600)),
                ("1d", Some(86400)),
            ]
            .into_iter()
            .fold(menu, |menu, (name, seconds)| {
                menu.item(config_choice(
                    name,
                    time,
                    seconds,
                    time_card.clone(),
                    |chart, seconds| chart.time_range_seconds = seconds,
                ))
            });
            let card = time_card.clone();
            menu.separator()
                .item(
                    PopupMenuItem::new("Custom interval…").on_click(move |_, window, cx| {
                        edit_axis(AxisSetting::Time, card.clone(), window, cx);
                    }),
                )
        },
    )
    .submenu_with_icon(
        Some(Icon::new(IconName::ChartSpline)),
        "Curve interpolation",
        window,
        cx,
        move |menu, _, _| {
            use ChartInterpolation::*;
            [
                ("Curve", Curve),
                ("Linear", Linear),
                ("Cubic basis spline", Basis),
                ("Step before", StepBefore),
                ("Step after", StepAfter),
            ]
            .into_iter()
            .fold(menu, |menu, (name, interpolation)| {
                menu.item(config_choice(
                    name,
                    curve,
                    interpolation,
                    curve_card.clone(),
                    |chart, value| chart.interpolation = value,
                ))
            })
        },
    )
    .submenu_with_icon(
        Some(Icon::new(IconName::ListFilter)),
        "Size",
        window,
        cx,
        move |menu, _, _| {
            use ChartWidth::*;
            [
                ("Auto", Auto),
                ("100% width", Big),
                ("50% width", Medium),
                ("33% width", Small),
            ]
            .into_iter()
            .fold(menu, |menu, (name, size)| {
                menu.item(config_choice(
                    name,
                    width,
                    size,
                    size_card.clone(),
                    |chart, value| chart.width = value,
                ))
            })
        },
    )
    .submenu_with_icon(
        Some(Icon::new(IconName::Palette)),
        "Color",
        window,
        cx,
        move |menu, _, _| {
            [
                ("Default", None),
                ("Teal", Some(0x335c67)),
                ("Blue", Some(0x1976d2)),
                ("Orange", Some(0xffa500)),
                ("Green", Some(0x2e7d32)),
                ("Purple", Some(0x9c27b0)),
                ("Red", Some(0xd32f2f)),
            ]
            .into_iter()
            .fold(menu, |menu, (name, swatch)| {
                let item =
                    config_choice(name, color, swatch, color_card.clone(), |chart, value| {
                        chart.color = value
                    });
                menu.item(item.when_some(swatch, |item, hex| {
                    item.icon(Icon::new(IconName::Circle).text_color(rgb(hex)))
                }))
            })
        },
    )
    .item(
        PopupMenuItem::new("Clear data")
            .icon(IconName::RefreshCw)
            .on_click(move |_, _, cx| {
                let _ = clear_card.update(cx, |this, cx| {
                    this.cleared_at = Some(SystemTime::now());
                    if let Some(data) = &mut this.data {
                        data.points.clear();
                    }
                    this.hover = None;
                    cx.notify();
                });
            }),
    )
    .item(
        PopupMenuItem::new("Move up")
            .icon(IconName::ArrowUp)
            .on_click(move |_, _, cx| {
                let _ = card.update(cx, |_, cx| cx.emit(CardEvent::MoveUp));
            }),
    )
}

#[derive(Clone, Copy)]
enum AxisSetting {
    Y,
    Time,
}

impl AxisSetting {
    fn title(self) -> &'static str {
        match self {
            Self::Y => "Y-Axis range (Values)",
            Self::Time => "X-Axis range (Time)",
        }
    }
}

fn optional_bound(text: &str) -> Result<Option<f64>, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    text.parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .map(Some)
        .ok_or("Enter a finite number, or leave a bound blank for automatic sizing.")
}

fn optional_interval(text: &str) -> Result<Option<u64>, &'static str> {
    let text = text.trim();
    if text.is_empty() || text.eq_ignore_ascii_case("all") {
        return Ok(None);
    }
    let suffix = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(suffix);
    let scale = match unit.trim() {
        "" | "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86400,
        _ => 0,
    };
    number.parse::<u64>().ok().and_then(|n| n.checked_mul(scale))
        .filter(|seconds| (1..=MAX_CHART_TIME_RANGE_SECONDS).contains(seconds)).map(Some)
        .ok_or("Enter a positive interval in s, m, h or d (for example, 45m), or leave it blank for all time.")
}

fn edit_axis(kind: AxisSetting, card: WeakEntity<ChartCard>, window: &mut Window, cx: &mut App) {
    // Wait until the popup has dismissed and restored focus to its trigger.
    window.defer(cx, move |window, cx| {
        let Some(config) = card.upgrade().map(|view| view.read(cx).config.clone()) else {
            return;
        };
        let (first, second, initial, auto) = match kind {
            AxisSetting::Y => (
                "Minimum",
                Some("Maximum"),
                config.y_min.map(|v| v.to_string()),
                "Auto",
            ),
            AxisSetting::Time => (
                "Custom interval",
                None,
                config.time_range_seconds.map(|s| format!("{s}s")),
                "All",
            ),
        };
        let lower = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(auto)
                .default_value(initial.unwrap_or_default())
        });
        let upper = second.map(|_| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Auto")
                    .default_value(config.y_max.map(|v| v.to_string()).unwrap_or_default())
            })
        });
        let error = Rc::new(Cell::<Option<&'static str>>::new(None));
        window.open_alert_dialog(cx, move |dialog, _, cx| {
            let row = |label, input| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().child(label))
                    .child(text_menu::input(input, |input| input.aria_label(label)))
            };
            let text = if second.is_some() {
                "Leave either bound blank to use the data range."
            } else {
                "Enter an interval such as 45m. Limited to 500 recent messages."
            };
            let form = div()
                .flex()
                .flex_col()
                .gap_2()
                .child(text)
                .child(row(first, &lower))
                .when_some(second.zip(upper.as_ref()), |d, (label, input)| {
                    d.child(row(label, input))
                })
                .when_some(error.get(), |d, error| {
                    d.child(
                        div()
                            .id("chart-axis-error")
                            .role(Role::Alert)
                            .text_color(cx.theme().danger)
                            .child(error),
                    )
                });
            let (lower, upper, card, error) =
                (lower.clone(), upper.clone(), card.clone(), error.clone());
            dialog
                .confirm()
                .centered()
                .width(ui_px(352., cx))
                .title(kind.title())
                .description(form)
                .ok_text("Apply")
                .on_ok(move |_, window, cx| {
                    let low = lower.read(cx).value();
                    let result = if let Some(upper) = &upper {
                        optional_bound(&low).and_then(|min| {
                            let max = optional_bound(&upper.read(cx).value())?;
                            if min.zip(max).is_some_and(|(a, b)| a >= b) {
                                return Err("Minimum must be below maximum.");
                            }
                            let _ = card.update(cx, |view, cx| {
                                view.config.y_min = min;
                                view.config.y_max = max;
                                view.changed(cx);
                            });
                            Ok(())
                        })
                    } else {
                        optional_interval(&low).map(|seconds| {
                            let _ = card.update(cx, |view, cx| {
                                view.config.time_range_seconds = seconds;
                                view.changed(cx);
                            });
                        })
                    };
                    match result {
                        Ok(()) => true,
                        Err(message) => {
                            error.set(Some(message));
                            window.refresh();
                            false
                        }
                    }
                })
        });
    });
}

#[cfg(test)]
mod tests {
    use super::{optional_bound, optional_interval};

    #[test]
    fn chart_interval_accepts_presets_and_rejects_invalid_or_unbounded_values() {
        assert_eq!(optional_interval("All"), Ok(None));
        assert_eq!(optional_interval(" 45m "), Ok(Some(2700)));
        assert_eq!(optional_interval("2 h"), Ok(Some(7200)));
        assert!(optional_interval("0m").is_err());
        assert!(optional_interval("15ms").is_err());
        assert!(optional_interval("18446744073709551615d").is_err());
        assert!(optional_interval("4000d").is_err());
        assert_eq!(optional_bound(" -2.5 "), Ok(Some(-2.5)));
        assert!(optional_bound("NaN").is_err());
    }
}
