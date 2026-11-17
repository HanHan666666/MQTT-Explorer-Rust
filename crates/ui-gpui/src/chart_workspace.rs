//! Persisted, independently refreshed charts for the active connection.

use crate::{
    chart_data::{self, ChartData},
    chart_ui::{self, ChartInteraction, ChartOptions, Interpolation},
    ui_px,
};
use app_core::{
    CoreHandle,
    config::{ChartInterpolation, ChartWidth, SavedChart},
};
use domain::{ConnectionId, TopicName};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme,
        button::{Button, ButtonVariants as _},
        input::{Input, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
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
                        if this.visible {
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
        for card in &self.cards {
            card.update(cx, |card, cx| {
                if visible {
                    card.refresh(cx);
                } else {
                    card.cancel();
                }
            });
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

    pub(super) fn add_chart(&mut self, chart: SavedChart, cx: &mut Context<Self>) -> bool {
        if let Some(existing) = self.charts.iter_mut().find(|existing| {
            existing.connection_id == chart.connection_id
                && existing.topic == chart.topic
                && existing.path == chart.path
        }) {
            *existing = chart;
            self.needs_rebuild = true;
            cx.notify();
            cx.emit(ChartWorkspaceEvent::Changed(self.charts.clone()));
            return true;
        }
        if self.charts.len() >= MAX_SAVED_CHARTS {
            return false;
        }
        self.charts.push(chart);
        self.needs_rebuild = true;
        cx.notify();
        cx.emit(ChartWorkspaceEvent::Changed(self.charts.clone()));
        true
    }

    fn rebuild(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                cx.new(|cx| ChartCard::new(config, core, window, cx))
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
                            }
                        }
                    }
                    cx.emit(ChartWorkspaceEvent::Changed(this.charts.clone()));
                    // Rebuild on the next parent update, where a Window is available.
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
        cx.notify();
    }
}

impl Render for ChartWorkspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.needs_rebuild {
            self.rebuild(window, cx);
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
                        "chart-{}-{}-{:?}",
                        config.connection_id.0, config.topic, config.path
                    )))
                    .w(relative(fraction))
                    .p_1()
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
                        .child("Pin a topic chart to show it here"),
                )
            })
    }
}

struct ChartCard {
    config: SavedChart,
    core: Option<CoreHandle>,
    data: Option<ChartData>,
    loading: bool,
    revision: u64,
    cancellation: Arc<AtomicBool>,
    paused: bool,
    cleared_at: Option<SystemTime>,
    hover: Option<f32>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    settings_open: bool,
    y_min: Entity<InputState>,
    y_max: Entity<InputState>,
    error: Option<String>,
}

impl Drop for ChartCard {
    fn drop(&mut self) {
        self.cancellation.store(true, Ordering::Relaxed);
    }
}

impl ChartInteraction for ChartCard {
    fn set_chart_hover(&mut self, hover: Option<f32>) {
        self.hover = hover;
    }
    fn chart_hover(&self) -> Option<f32> {
        self.hover
    }
}

impl ChartCard {
    fn new(
        config: SavedChart,
        core: Option<CoreHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let min = config.y_min.map(|v| v.to_string()).unwrap_or_default();
        let max = config.y_max.map(|v| v.to_string()).unwrap_or_default();
        Self {
            config,
            core,
            data: None,
            loading: false,
            revision: 0,
            cancellation: Arc::new(AtomicBool::new(false)),
            paused: false,
            cleared_at: None,
            hover: None,
            bounds: Rc::new(Cell::new(None)),
            settings_open: false,
            y_min: cx.new(|cx| InputState::new(window, cx).default_value(min)),
            y_max: cx.new(|cx| InputState::new(window, cx).default_value(max)),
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
        if self.loading || self.paused {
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
                        previous,
                        cancellation,
                    )
                    .await
                }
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
        let curve_view = cx.weak_entity();
        let color_view = cx.weak_entity();
        let width_view = cx.weak_entity();
        let interpolation = match self.config.interpolation {
            ChartInterpolation::Curve => Interpolation::Curve,
            ChartInterpolation::Linear => Interpolation::Linear,
            ChartInterpolation::Basis => Interpolation::Basis,
            ChartInterpolation::StepBefore => Interpolation::StepBefore,
            ChartInterpolation::StepAfter => Interpolation::StepAfter,
        };
        let options = ChartOptions {
            interpolation,
            color: self.config.color.map(|color| rgb(color).into()),
            y_min: self.config.y_min,
            y_max: self.config.y_max,
            height: ui_px(110., cx),
        };
        let data = self.data.clone().unwrap_or_default();
        let title = if let Some(path) = &self.config.path {
            format!("{} · {path}", self.config.topic)
        } else {
            self.config.topic.clone()
        };
        let border = cx.theme().border;
        div().id("saved-chart").role(Role::Group).aria_label(format!("Chart: {title}")).w_full().min_w_0().border_1().border_color(border).rounded_md().p_2().flex().flex_col().gap_1()
            .child(div().w_full().min_w_0().truncate().text_sm().child(title))
            .child(div().w_full().flex().flex_wrap().items_center().gap_1()
                .child(Button::new("pause-chart").ghost().toggled(self.paused).icon(if self.paused { IconName::Play } else { IconName::Pause }).accessibility_label(if self.paused { "Resume chart" } else { "Pause chart" }).on_click(cx.listener(|this, _, _, cx| {
                    this.paused = !this.paused;
                    if this.paused { this.cancel(); }
                    else { this.refresh(cx); }
                    cx.notify();
                })))
                .child(Button::new("reset-chart").ghost().label("Reset").on_click(cx.listener(|this, _, _, cx| {
                    this.cleared_at = Some(SystemTime::now());
                    if let Some(data) = &mut this.data { data.points.clear(); }
                    cx.notify();
                })))
                .child(Button::new("move-chart").ghost().label("↑").accessibility_label("Move chart up").on_click(cx.listener(|_, _, _, cx| cx.emit(CardEvent::MoveUp))))
                .child(Button::new("chart-options").ghost().icon(IconName::Settings).accessibility_label("Chart options").on_click(cx.listener(|this, _, _, cx| { this.settings_open = !this.settings_open; cx.notify(); })))
                .child(Button::new("remove-chart").ghost().icon(IconName::Trash).accessibility_label("Remove chart").on_click(cx.listener(|_, _, _, cx| cx.emit(CardEvent::Remove)))))
            .when(self.settings_open, |d| d.child(div().flex().flex_col().gap_1()
                .child(div().flex().flex_wrap().gap_1()
                    .child(Button::new("interpolation").ghost().label(format!("{:?} ▾", self.config.interpolation)).dropdown_menu(move |menu, _, _| {
                        [("Curve", ChartInterpolation::Curve), ("Linear", ChartInterpolation::Linear), ("Basis", ChartInterpolation::Basis), ("Step before", ChartInterpolation::StepBefore), ("Step after", ChartInterpolation::StepAfter)].into_iter().fold(menu, |menu, (name, value)| { let view = curve_view.clone(); menu.item(PopupMenuItem::new(name).on_click(move |_, _, cx| { let _ = view.update(cx, |this, cx| { this.config.interpolation = value; this.changed(cx); }); })) })
                    }))
                    .child(Button::new("color").ghost().label("Color ▾").dropdown_menu(move |menu, _, _| {
                        [("Default", None), ("Teal", Some(0x335c67)), ("Blue", Some(0x1976d2)), ("Orange", Some(0xed6c02)), ("Green", Some(0x2e7d32)), ("Purple", Some(0x9c27b0))].into_iter().fold(menu, |menu, (name, value)| { let view = color_view.clone(); menu.item(PopupMenuItem::new(name).on_click(move |_, _, cx| { let _ = view.update(cx, |this, cx| { this.config.color = value; this.changed(cx); }); })) })
                    }))
                    .child(Button::new("width").ghost().label(format!("{:?} ▾", self.config.width)).dropdown_menu(move |menu, _, _| {
                        [("Auto", ChartWidth::Auto), ("Big", ChartWidth::Big), ("Medium", ChartWidth::Medium), ("Small", ChartWidth::Small)].into_iter().fold(menu, |menu, (name, value)| { let view = width_view.clone(); menu.item(PopupMenuItem::new(name).on_click(move |_, _, cx| { let _ = view.update(cx, |this, cx| { this.config.width = value; this.changed(cx); }); })) })
                    })))
                .child(div().flex().flex_wrap().items_center().gap_1()
                    .child(div().text_xs().child("Y min"))
                    .child(div().w(ui_px(86., cx)).min_w_0().child(Input::new(&self.y_min).aria_label("Chart Y minimum")))
                    .child(div().text_xs().child("Y max"))
                    .child(div().w(ui_px(86., cx)).min_w_0().child(Input::new(&self.y_max).aria_label("Chart Y maximum")))
                    .child(Button::new("apply-bounds").ghost().label("Apply").on_click(cx.listener(|this, _, _, cx| {
                        let parse = |text: SharedString| -> Result<Option<f64>, ()> { if text.trim().is_empty() { Ok(None) } else { text.parse::<f64>().ok().filter(|v| v.is_finite()).map(Some).ok_or(()) } };
                        match (parse(this.y_min.read(cx).value()), parse(this.y_max.read(cx).value())) {
                            (Ok(min), Ok(max)) if min.zip(max).is_none_or(|(min, max)| min < max) => { this.config.y_min = min; this.config.y_max = max; this.error = None; this.changed(cx); }
                            _ => { this.error = Some("Bounds must be finite with minimum below maximum".into()); cx.notify(); }
                        }
                    }))))))
            .when_some(self.error.clone(), |d, error| d.child(div().text_xs().child(error)))
            .when(self.loading && self.data.is_none(), |d| d.child(div().text_xs().child("Loading chart…")))
            .child(chart_ui::render_chart(&data, self.hover, self.bounds.clone(), options, cx))
    }
}
