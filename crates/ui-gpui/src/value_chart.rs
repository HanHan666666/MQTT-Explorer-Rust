//! Chart actions next to message values, independent of saved card settings.

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use app_core::{CoreError, config::SavedChart};
use domain::MessageId;
use gpui_kit::{
    component::{
        ActiveTheme as _,
        button::Button,
        diff::{Diff, DiffGutterMarker, DiffLinePosition, DiffSide},
        input::RopeExt as _,
        tooltip::Tooltip,
    },
    prelude::FluentBuilder as _,
    *,
};

use crate::{
    Explorer,
    chart_data::{self, ChartData},
    chart_fields::ChartField,
    chart_ui::{self, ChartIcon, ChartOptions, chart_button, chart_icon},
    chart_workspace::AddChart,
    ui_px,
};

#[derive(Default)]
pub(super) struct ScalarChart {
    pub(super) eligible: bool,
    pub(super) hover: Option<MessageId>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    data: Option<ChartData>,
    newest: Option<MessageId>,
    requested_at: Option<Instant>,
    task: Option<Task<()>>,
    error: Option<String>,
}

pub(super) struct FieldPreview {
    path: String,
    result: Option<Result<ChartData, CoreError>>,
    _task: Task<()>,
}

impl Explorer {
    pub(super) fn sync_scalar_chart(&mut self, cx: &mut Context<Self>) {
        let compression = self.value_comparison.displayed_compression;
        let chart = &mut self.scalar_chart;
        if !(chart.eligible && self.value_open && self.history_open) {
            if chart.task.take().is_some() {
                chart.requested_at = None;
            }
            chart.hover = None;
            return;
        }
        let (Some(core), Some(connection), Some(topic)) = (
            self.core.clone(),
            self.selected_connection,
            self.selection.topic(),
        ) else {
            return;
        };
        let newest = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.messages.first())
            .filter(|message| message.topic_id == topic && message.connection_id == connection)
            .or_else(|| {
                self.history.rows.first().filter(|message| {
                    message.topic_id == topic && message.connection_id == connection
                })
            })
            .map(|message| message.id);
        if newest.is_none()
            || chart.task.is_some()
            || (chart.data.is_some() && chart.newest == newest)
            || chart
                .requested_at
                .is_some_and(|at| at.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        chart.requested_at = Some(Instant::now());
        let previous = chart.data.clone();
        let revision = self.selection.topic_revision();
        chart.task = Some(cx.spawn(async move |view, cx| {
            let result = chart_data::load_chart_cached(
                core,
                connection,
                topic,
                None,
                compression,
                previous,
                Default::default(),
            )
            .await;
            let _ = view.update(cx, |this, cx| {
                if this.selection.topic_revision() != revision
                    || !this.value_open
                    || !this.history_open
                    || !this.scalar_chart.eligible
                {
                    return;
                }
                let chart = &mut this.scalar_chart;
                chart.task = None;
                match result {
                    Ok(data) => {
                        chart.data = Some(data);
                        chart.newest = newest;
                        chart.error = None;
                    }
                    Err(error) => chart.error = Some(format!("Chart history failed: {error}")),
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn scalar_plot(&self, cx: &mut Context<Self>) -> AnyElement {
        let chart = &self.scalar_chart;
        let data = chart
            .data
            .as_ref()
            .map(|data| data.series_since(None))
            .unwrap_or_default();
        div()
            .min_w_0()
            .pt(ui_px(4., cx))
            .when_some(chart.error.clone(), |d, error| {
                d.child(div().text_xs().child(error))
            })
            .child(chart_ui::render_chart(
                data,
                chart.hover,
                chart.bounds.clone(),
                ChartOptions {
                    time_format: self
                        .settings
                        .as_ref()
                        .map(|s| s.time_format)
                        .unwrap_or_default(),
                    ..ChartOptions::default()
                },
                chart.task.is_some() || (chart.data.is_none() && chart.error.is_none()),
                cx,
            ))
            .into_any_element()
    }

    pub(super) fn scalar_chart_button(&self, cx: &mut Context<Self>) -> Button {
        chart_button(
            "pin-scalar-chart",
            "Add to chart panel",
            ChartIcon::Line,
            22.,
            18.,
            cx,
        )
        .on_click(cx.listener(|this, _, _, cx| this.pin_value_chart(None, cx)))
    }

    fn pin_value_chart(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        let (Some(connection_id), Some(_)) = (self.selected_connection, self.selection.topic())
        else {
            return;
        };
        self.chart_preview = None;
        let chart = SavedChart {
            connection_id,
            topic: self.selection.topic_path().to_owned(),
            path,
            compression: self.value_comparison.displayed_compression,
            interpolation: Default::default(),
            color: None,
            y_min: None,
            y_max: None,
            time_range_seconds: None,
            width: Default::default(),
        };
        match self
            .chart_workspace
            .update(cx, |workspace, cx| workspace.add_chart(chart, cx))
        {
            result @ (AddChart::Added | AddChart::AlreadyAdded) => {
                self.error = None;
                self.notice = if matches!(result, AddChart::Added) {
                    "Added to chart panel"
                } else {
                    "Already added to chart panel"
                }
                .into();
                if !self.charts_open {
                    self.toggle_charts(cx);
                }
            }
            AddChart::LimitReached => {
                self.error = Some("The saved chart limit of 64 has been reached".into())
            }
        }
        cx.notify();
    }

    fn begin_field_preview(&mut self, path: String, cx: &mut Context<Self>) {
        if self
            .chart_preview
            .as_ref()
            .is_some_and(|preview| preview.path == path)
        {
            return;
        }
        let (Some(core), Some(connection), Some(topic)) = (
            self.core.clone(),
            self.selected_connection,
            self.selection.topic(),
        ) else {
            return;
        };
        let revision = self.selection.value_revision();
        let compression = self.value_comparison.displayed_compression;
        let query_path = path.clone();
        let task = cx.spawn(async move |view, cx| {
            // Cancel rapid pointer passes before they issue archive queries.
            cx.background_executor()
                .timer(Duration::from_millis(75))
                .await;
            let result = chart_data::load_preview(
                core,
                connection,
                topic,
                Some(query_path.clone()),
                compression,
            )
            .await;
            let _ = view.update(cx, |this, cx| {
                if this.selection.value_revision() == revision
                    && this.value_open
                    && let Some(preview) = &mut this.chart_preview
                    && preview.path == query_path
                {
                    preview.result = Some(result);
                    cx.notify();
                }
            });
        });
        self.chart_preview = Some(FieldPreview {
            path,
            result: None,
            _task: task,
        });
        cx.notify();
    }

    pub(super) fn diff_chart_markers(&self, diff: Diff, cx: &Context<Self>) -> Diff {
        let fields = self.value_comparison.chart_fields.clone();
        if fields.is_empty() {
            return diff;
        }
        let view = cx.weak_entity();
        diff.gutter_markers(fields.iter().map(|field| {
            DiffGutterMarker::new(
                ("chartable-field", field.line),
                DiffLinePosition::new(
                    crate::value_diff::VALUE_DIFF_PATH,
                    DiffSide::Modified,
                    field.line,
                ),
            )
        }))
        .render_gutter_marker(move |marker, _, cx| {
            let line = marker.position().line();
            let (Ok(index), Some(entity)) = (
                fields.binary_search_by_key(&line, |field| field.line),
                view.upgrade(),
            ) else {
                return div().into_any_element();
            };
            entity
                .read(cx)
                .field_chart_button(&fields[index], &view, ui_px(16., cx), cx)
        })
    }

    pub(super) fn preview_chart_markers(&self, cx: &Context<Self>) -> impl IntoElement {
        let fields = self.value_comparison.chart_fields.clone();
        let editor = self.fields.preview.clone();
        let view = cx.weak_entity();
        canvas(
            move |gutter, window, cx| {
                let (Some(view_entity), Some(visible)) =
                    (view.upgrade(), editor.read(cx).visible_row_range())
                else {
                    return Vec::new();
                };
                let viewport = gutter.intersect(&window.content_mask().bounds);
                let mut buttons = Vec::new();
                // The editor reports zero-based rows; chart paths use one-based
                // lines in the formatted JSON. Do not build off-screen buttons.
                let first = fields.partition_point(|field| field.line <= visible.start);
                for field in fields[first..]
                    .iter()
                    .take_while(|field| field.line <= visible.end)
                {
                    let editor = editor.read(cx);
                    let offset = editor.text().line_start_offset(field.line - 1);
                    let Some(row) = editor.range_to_bounds(&(offset..offset)) else {
                        continue;
                    };
                    if row.bottom() <= viewport.top() || row.top() >= viewport.bottom() {
                        continue;
                    }
                    let button_size = ui_px(16., cx).min(row.size.height);
                    let origin = point(gutter.center().x, row.center().y)
                        - point(button_size.half(), button_size.half());
                    let mut button =
                        view_entity
                            .read(cx)
                            .field_chart_button(field, &view, button_size, cx);
                    button.prepaint_as_root(
                        origin,
                        size(button_size, button_size).into(),
                        window,
                        cx,
                    );
                    buttons.push(button);
                }
                buttons
            },
            |_, mut buttons, window, cx| {
                for button in &mut buttons {
                    button.paint(window, cx);
                }
            },
        )
        .size_full()
    }

    fn field_chart_button(
        &self,
        field: &ChartField,
        view: &WeakEntity<Self>,
        button_size: Pixels,
        cx: &App,
    ) -> AnyElement {
        let path = &field.path;
        let revision = self.selection.value_revision();
        let has_history = self.history.rows.len() > 1;
        // Only the marker under the pointer builds the chart overlay.
        let preview = self
            .chart_preview
            .as_ref()
            .filter(|preview| &preview.path == path);
        let result = preview.and_then(|preview| preview.result.as_ref());
        let series = result
            .and_then(|result| result.as_ref().ok())
            .map(|data| data.series_since(None));
        let (can_preview, tooltip) = match result {
            Some(Err(_)) => (false, "Add to chart panel (preview unavailable)"),
            _ if !has_history || series.as_ref().is_some_and(|data| data.points.len() < 2) => {
                (false, "Add to chart panel (not enough data for preview)")
            }
            _ => (true, "Add to chart panel"),
        };
        let ink = if can_preview {
            cx.theme().foreground
        } else {
            cx.theme().muted_foreground
        };
        let popup = series
            .as_ref()
            .filter(|data| data.points.len() > 1)
            .and_then(|data| chart_ui::preview_plot(data, cx));
        let (hover_path, click_path) = (path.clone(), path.clone());
        let hover_view = view.clone();
        let click_view = view.clone();
        let primary = rgb(0x335c67);
        let on_primary = rgb(0xffffff);
        div()
            .id(("field-chart", field.line))
            .role(Role::Button)
            .aria_label(format!("Add {path} to chart panel"))
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .relative()
            .rounded_full()
            .size(button_size)
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .text_color(ink)
            .hover(|d| d.bg(primary).text_color(on_primary))
            .focus(|d| d.bg(primary).text_color(on_primary))
            .child(chart_icon(ChartIcon::Line, button_size * 0.75))
            .tooltip(move |window, cx| {
                Tooltip::new(tooltip)
                    .bg(rgb(0x666666))
                    .text_color(on_primary)
                    .border_0()
                    .rounded_sm()
                    .text_size(ui_px(11., cx))
                    .px(ui_px(7., cx))
                    .py(ui_px(3., cx))
                    .m(ui_px(5., cx))
                    .build(window, cx)
            })
            .on_hover(move |hovered, _, cx| {
                let _ = hover_view.update(cx, |this, cx| {
                    if this.selection.value_revision() != revision {
                        return;
                    }
                    if *hovered && has_history {
                        this.begin_field_preview(hover_path.clone(), cx);
                    } else if this
                        .chart_preview
                        .as_ref()
                        .is_some_and(|preview| preview.path == hover_path)
                    {
                        this.chart_preview = None;
                        cx.notify();
                    }
                });
            })
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                let _ = click_view.update(cx, |this, cx| {
                    if this.selection.value_revision() == revision {
                        this.pin_value_chart(Some(click_path.clone()), cx);
                    }
                });
            })
            .on_scroll({
                let view = view.clone();
                move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if this.chart_preview.take().is_some() {
                            cx.notify();
                        }
                    });
                }
            })
            .when_some(popup, |d, plot| {
                d.child(
                    div().absolute().left_0().bottom_0().size_0().child(
                        deferred(
                            anchored()
                                .anchor(Anchor::BottomRight)
                                .snap_to_window()
                                .offset(point(-ui_px(2., cx), px(0.)))
                                .child(chart_ui::chart_paper(cx).w(ui_px(300., cx)).child(plot)),
                        )
                        .with_priority(1),
                    ),
                )
            })
            .into_any_element()
    }
}
