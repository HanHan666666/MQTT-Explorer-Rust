//! Compact time-series display for numeric topic history.

use crate::{
    button_ui::ButtonPalette,
    chart_data::{ChartPoint, ChartSeries, bounds, normalized_in_domain, value_fraction},
    time_ui::{chart_tick, display_chart_time},
    ui_px,
};
use app_core::config::{ChartInterpolation, TimeFormat};
use domain::MessageId;
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme, Icon, button::Button},
    prelude::FluentBuilder as _,
    *,
};
use std::{cell::Cell, rc::Rc, time::SystemTime};

const HEIGHT: f32 = 150.;

#[derive(Clone, Copy, Default)]
pub struct ChartOptions {
    pub interpolation: ChartInterpolation,
    pub color: Option<Hsla>,
    pub y_min: Option<f64>,
    pub y_max: Option<f64>,
    pub time_start: Option<SystemTime>,
    pub time_format: TimeFormat,
}
impl ChartOptions {
    pub(super) fn for_card(
        config: &app_core::config::SavedChart,
        now: SystemTime,
        time_format: TimeFormat,
    ) -> Self {
        Self {
            interpolation: config.interpolation,
            color: config.color.map(|color| rgb(color).into()),
            y_min: config.y_min,
            y_max: config.y_max,
            time_start: config
                .time_range_seconds
                .and_then(|seconds| now.checked_sub(std::time::Duration::from_secs(seconds))),
            time_format,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum ChartIcon {
    Line,
    Pause,
    Resume,
    Settings,
    Close,
}

pub(super) fn chart_icon(kind: ChartIcon, size: Pixels) -> Icon {
    // Small, independently drawn silhouettes. The line stays legible in the
    // Value gutter, where axes on a generic chart icon would take most of the space.
    let svg: &[u8] = match kind {
        ChartIcon::Line => br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M3 17l6-6 4 4 8-9" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
        ChartIcon::Pause => br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="currentColor" fill-rule="evenodd" d="M12 1a11 11 0 1 0 0 22 11 11 0 1 0 0-22ZM8.5 7h2.2v10H8.5zm4.8 0h2.2v10h-2.2z"/></svg>"#,
        ChartIcon::Resume => br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="currentColor" d="M7 4.5v15l12-7.5z"/></svg>"#,
        ChartIcon::Settings => br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">
            <defs><rect id="tooth" x="9.4" y="1.5" width="5.2" height="5.8" rx="1"/></defs>
            <g fill="currentColor">
                <use href="#tooth"/><use href="#tooth" transform="rotate(60 12 12)"/>
                <use href="#tooth" transform="rotate(120 12 12)"/><use href="#tooth" transform="rotate(180 12 12)"/>
                <use href="#tooth" transform="rotate(240 12 12)"/><use href="#tooth" transform="rotate(300 12 12)"/>
                <path fill-rule="evenodd" d="M12 3.8a8.2 8.2 0 1 0 0 16.4 8.2 8.2 0 1 0 0-16.4Zm0 4.8a3.4 3.4 0 1 1 0 6.8 3.4 3.4 0 1 1 0-6.8Z"/>
            </g></svg>"##,
        ChartIcon::Close => return Icon::new(IconName::X).size(size),
    };
    Icon::default().data(svg).size(size)
}

pub(super) fn chart_button(
    id: &'static str,
    label: &'static str,
    kind: ChartIcon,
    button_size: f32,
    icon_size: f32,
    cx: &App,
) -> Button {
    let ink = if cx.theme().is_dark() {
        cx.theme().muted_foreground
    } else {
        rgb(0x757575).into()
    };
    ButtonPalette::overlay(ink)
        .button(id, cx)
        .rounded_full()
        .size(ui_px(button_size, cx))
        // Custom children get text-button padding, which clips the icon slot.
        .px_0()
        .flex_shrink_0()
        .child(chart_icon(kind, ui_px(icon_size, cx)))
        .accessibility_label(label)
        .tooltip(label)
}

pub(super) fn chart_paper(cx: &App) -> Div {
    div()
        .bg(cx.theme().background)
        .border_1()
        .border_color(cx.theme().border.opacity(0.65))
        .rounded_md()
        .shadow_sm()
}

/// Build monotone cubic controls. Duplicate timestamps fall back to straight
/// segments, while slope limiting keeps each curve within its endpoints.
type ControlPair = ((f32, f32), (f32, f32));
fn monotone_controls(points: &[(f32, f32)]) -> Vec<Option<ControlPair>> {
    if points.len() < 2 {
        return Vec::new();
    }
    let slopes: Vec<_> = points
        .windows(2)
        .map(|w| {
            let dx = w[1].0 - w[0].0;
            if dx > 0.0 {
                (w[1].1 - w[0].1) / dx
            } else {
                0.0
            }
        })
        .collect();
    let mut tangents = vec![0.0; points.len()];
    tangents[0] = slopes[0];
    tangents[points.len() - 1] = slopes[slopes.len() - 1];
    for i in 1..points.len() - 1 {
        let (a, b) = (slopes[i - 1], slopes[i]);
        if a.is_finite() && b.is_finite() && a.signum() == b.signum() && a != 0.0 && b != 0.0 {
            tangents[i] = a.signum() * a.abs().min(b.abs()).min((a + b).abs() * 0.5);
        }
    }
    points
        .windows(2)
        .enumerate()
        .map(|(i, w)| {
            let dx = w[1].0 - w[0].0;
            if dx <= 0.0
                || !slopes[i].is_finite()
                || !tangents[i].is_finite()
                || !tangents[i + 1].is_finite()
            {
                return None;
            }
            Some((
                (
                    w[0].0 + dx / 3.0,
                    (w[0].1 + tangents[i] * dx / 3.0).clamp(w[0].1.min(w[1].1), w[0].1.max(w[1].1)),
                ),
                (
                    w[1].0 - dx / 3.0,
                    (w[1].1 - tangents[i + 1] * dx / 3.0)
                        .clamp(w[0].1.min(w[1].1), w[0].1.max(w[1].1)),
                ),
            ))
        })
        .collect()
}

/// Keep selection by message ID, including when several samples share a time.
pub(crate) trait ChartInteraction: 'static {
    fn set_chart_hover(&mut self, hover: Option<MessageId>);
    fn chart_hover(&self) -> Option<MessageId>;
}

impl ChartInteraction for crate::Explorer {
    fn set_chart_hover(&mut self, hover: Option<MessageId>) {
        self.scalar_chart.hover = hover;
    }
    fn chart_hover(&self) -> Option<MessageId> {
        self.scalar_chart.hover
    }
}

fn nearest_index(positions: &[f32], x: f32) -> Option<usize> {
    positions
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| (**a - x).abs().total_cmp(&(**b - x).abs()))
        .map(|(index, _)| index)
}

fn value_ticks(min: f64, max: f64) -> Vec<f64> {
    let rough = (max - min) / 5.0;
    if !rough.is_normal() {
        return vec![min, max];
    }
    let unit = 10f64.powf(rough.log10().floor());
    let relative = rough / unit;
    let step = unit
        * if relative < 1.42 {
            1.0
        } else if relative < 3.16 {
            2.0
        } else if relative < 7.07 {
            5.0
        } else {
            10.0
        };
    let first = (min / step).ceil();
    let last = (max / step).floor();
    // Avoid integer conversion and duplicates when the domain spans just a
    // few representable floats near a very large value.
    if !first.is_finite() || first.abs().max(last.abs()) >= (1u64 << 52) as f64 {
        return vec![min, max];
    }
    let ticks: Vec<_> = (0..9)
        .map(|ix| first + f64::from(ix))
        .take_while(|index| *index <= last)
        .map(|index| index * step)
        .filter(|tick| tick.is_finite())
        .collect();
    if ticks.len() < 2 {
        vec![min, max]
    } else {
        ticks
    }
}

fn short_value(value: f64) -> String {
    for (scale, suffix) in [(1e12, "t"), (1e9, "b"), (1e6, "m"), (1e3, "k"), (1.0, "")] {
        if value.abs() >= scale || suffix.is_empty() {
            let scaled = value / scale;
            if scaled.abs() > 1e4 || (scaled != 0.0 && scaled.abs() < 0.001) {
                return format!("{value:.2e}");
            }
            let decimal = format!("{scaled:.3}");
            return format!(
                "{}{suffix}",
                decimal.trim_end_matches('0').trim_end_matches('.')
            );
        }
    }
    unreachable!("the unscaled branch handles all remaining finite values")
}

/// Increase precision only when compact labels would hide distinct ticks.
fn axis_labels(ticks: &[f64]) -> Vec<String> {
    let distinct = |labels: &[String]| labels.windows(2).all(|pair| pair[0] != pair[1]);
    let compact: Vec<_> = ticks.iter().map(|&value| short_value(value)).collect();
    if distinct(&compact) {
        return compact;
    }
    for precision in 4..=15 {
        let labels: Vec<_> = ticks
            .iter()
            .map(|&value| {
                let (scale, suffix) = [(1e12, "t"), (1e9, "b"), (1e6, "m"), (1e3, "k"), (1.0, "")]
                    .into_iter()
                    .find(|(scale, suffix)| value.abs() >= *scale || suffix.is_empty())
                    .unwrap_or((1.0, ""));
                let decimal = format!("{:.*}", precision, value / scale);
                format!(
                    "{}{suffix}",
                    decimal.trim_end_matches('0').trim_end_matches('.')
                )
            })
            .collect();
        if distinct(&labels) {
            return labels;
        }
    }
    ticks.iter().map(f64::to_string).collect()
}

struct Plot {
    start: SystemTime,
    end: SystemTime,
    min: f64,
    max: f64,
    positions: Vec<(f32, f32)>,
    interpolation: ChartInterpolation,
}

impl Plot {
    fn new(data: &[ChartPoint], options: ChartOptions) -> Option<Self> {
        let (first, end, low, high) = bounds(data)?;
        let start = options
            .time_start
            .filter(|from| *from <= first)
            .unwrap_or(first);
        let min = options
            .y_min
            .filter(|value| value.is_finite())
            .unwrap_or(low);
        let max = options
            .y_max
            .filter(|value| value.is_finite())
            .unwrap_or(high);
        let (min, max) = if min < max { (min, max) } else { (low, high) };
        Some(Self {
            start,
            end,
            min,
            max,
            positions: normalized_in_domain(data, (start, end, min, max)),
            interpolation: options.interpolation,
        })
    }

    fn trace(
        &self,
        project: impl Fn((f32, f32)) -> Point<Pixels>,
        stroke: Pixels,
        window: &mut Window,
        line: Hsla,
    ) {
        use ChartInterpolation::*;
        let Some(&first) = self.positions.first() else {
            return;
        };
        if self.positions.len() < 2 {
            return;
        }
        let mut path = PathBuilder::stroke(stroke);
        path.move_to(project(first));
        if self.interpolation == Basis && self.positions.len() >= 3 {
            let mix = |a: (f32, f32), b: (f32, f32), t: f32| {
                (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
            };
            path.line_to(project(mix(first, self.positions[1], 1.0 / 6.0)));
            for (ix, pair) in self.positions.windows(2).enumerate() {
                let (a, b) = (pair[0], pair[1]);
                let c = self.positions.get(ix + 2).copied().unwrap_or(b);
                let end = mix(b, mix(a, c, 0.5), 1.0 / 3.0);
                path.cubic_bezier_to(
                    project(end),
                    project(mix(a, b, 1.0 / 3.0)),
                    project(mix(a, b, 2.0 / 3.0)),
                );
            }
            if let Some(&last) = self.positions.last() {
                path.line_to(project(last));
            }
        } else {
            let controls =
                (self.interpolation == Curve).then(|| monotone_controls(&self.positions));
            for (ix, pair) in self.positions.windows(2).enumerate() {
                let [previous, next] = [pair[0], pair[1]];
                match self.interpolation {
                    StepBefore => path.line_to(project((previous.0, next.1))),
                    StepAfter => path.line_to(project((next.0, previous.1))),
                    Curve
                        if let Some((a, b)) =
                            controls.as_ref().and_then(|controls| controls[ix]) =>
                    {
                        path.cubic_bezier_to(project(next), project(a), project(b));
                        continue;
                    }
                    _ => {}
                }
                path.line_to(project(next));
            }
        }
        if let Ok(trace) = path.build() {
            window.paint_path(trace, line);
        }
    }
}

fn plot_frame(
    bounds: Bounds<Pixels>,
    miniature: bool,
    label_width: Pixels,
    cx: &App,
) -> Bounds<Pixels> {
    let left = ui_px(if miniature { 44. } else { 45. }, cx)
        .max(label_width + ui_px(9., cx))
        .min(bounds.size.width * 0.40);
    let right = ui_px(11., cx);
    let top = ui_px(10., cx);
    let bottom = ui_px(if miniature { 10. } else { 17. }, cx);
    Bounds::new(
        point(bounds.left() + left, bounds.top() + top),
        size(
            (bounds.size.width - left - right).max(px(1.)),
            (bounds.size.height - top - bottom).max(px(1.)),
        ),
    )
}

struct PlotLayout {
    frame: Bounds<Pixels>,
    area: Bounds<Pixels>,
    miniature: bool,
}

fn series_color(options: ChartOptions, cx: &App) -> Hsla {
    options.color.unwrap_or_else(|| {
        rgb(if cx.theme().is_dark() {
            0x90cadd
        } else {
            0xffa500
        })
        .into()
    })
}

fn paint_plot(
    plot: Plot,
    layout: PlotLayout,
    line: Hsla,
    selected: Option<usize>,
    window: &mut Window,
    cx: &mut App,
) {
    let PlotLayout {
        frame,
        area,
        miniature,
    } = layout;
    let theme = cx.theme();
    let font = font(theme.font_family.clone());
    let text_color = if theme.is_dark() {
        theme.muted_foreground
    } else {
        rgb(0x545967).into()
    };
    let grid = if theme.is_dark() {
        theme.border
    } else {
        rgb(0xe0e1e5).into()
    };
    let axis = if theme.is_dark() {
        theme.muted_foreground.opacity(0.65)
    } else {
        rgb(0xcfd1d8).into()
    };
    let font_size = ui_px(10., cx);
    let line_height = ui_px(13., cx);
    let dot = ui_px(3.5, cx);
    let stroke = ui_px(1., cx);
    let left = frame.left();
    let top = frame.top();
    let bottom = frame.bottom();
    let plot_width = frame.size.width;
    let plot_height = frame.size.height;
    let project = |(x, y): (f32, f32)| point(left + plot_width * x, top + plot_height * (1.0 - y));
    let rect = |x, y, w, h| Bounds::new(point(x, y), size(w, h));

    let shape = |text: String, window: &Window| {
        let run = TextRun {
            len: text.len(),
            font: font.clone(),
            color: text_color,
            ..Default::default()
        };
        window
            .text_system()
            .shape_line(text.into(), font_size, &[run], None)
    };
    let ticks = value_ticks(plot.min, plot.max);
    let labels = axis_labels(&ticks);
    let mut previous_y: Option<Pixels> = None;
    let mut previous_label = String::new();
    for (value, text) in ticks.into_iter().zip(labels) {
        let y = project((
            0.0,
            value_fraction(value, plot.min, plot.max).clamp(0.0, 1.0) as f32,
        ))
        .y;
        if previous_y.is_some_and(|last| (last - y).abs() < line_height) {
            continue;
        }
        previous_y = Some(y);
        window.paint_quad(fill(
            rect(left - ui_px(4., cx), y, plot_width + ui_px(4., cx), stroke),
            grid,
        ));
        // Keep the grid even if two values cannot be represented distinctly.
        if text == previous_label {
            continue;
        }
        previous_label.clone_from(&text);
        let label = shape(text, window);
        let x = left - ui_px(9., cx) - label.width();
        if x >= area.left() {
            let _ = label.paint(
                point(x, y - line_height * 0.5),
                line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    }
    window.paint_quad(fill(rect(left, top, stroke, plot_height), axis));

    if !miniature
        && let Ok(duration) = plot.end.duration_since(plot.start)
        && duration.as_secs() >= 1
    {
        window.paint_quad(fill(rect(left, bottom, plot_width, stroke), axis));
        let tick_count =
            ((f32::from(plot_width) / f32::from(ui_px(60., cx))) as u32 + 1).clamp(2, 4);
        let mut previous_right = area.left();
        let mut previous_text = String::new();
        for ix in 0..tick_count {
            let ratio = f64::from(ix) / f64::from(tick_count - 1);
            let Some(at) = plot.start.checked_add(duration.mul_f64(ratio)) else {
                continue;
            };
            let text = chart_tick(at);
            if text == previous_text {
                continue;
            }
            let label = shape(text.clone(), window);
            if label.width() > area.size.width {
                break;
            }
            let x = project((ratio as f32, 0.0)).x;
            let label_x =
                (x - label.width() * 0.5).clamp(area.left(), area.right() - label.width());
            if label_x < previous_right {
                continue;
            }
            previous_right = label_x + label.width() + ui_px(6., cx);
            previous_text = text;
            let _ = label.paint(
                point(label_x, bottom + ui_px(4., cx)),
                line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    }

    // Preserve the true slope across a user-specified Y bound. Clip the trace
    // to the plot; allow markers at the exact limits to keep their full radius.
    let trace_clip = rect(left - dot, top, plot_width + dot * 2.0, plot_height);
    window.with_content_mask(Some(ContentMask { bounds: trace_clip }), |window| {
        plot.trace(project, stroke * 2.0, window, line);
    });
    for (ix, &(x, y)) in plot.positions.iter().enumerate() {
        if !(0.0..=1.0).contains(&y) {
            continue;
        }
        let at = project((x, y));
        if selected == Some(ix) {
            let halo = dot + ui_px(2., cx);
            window.paint_quad(
                fill(
                    rect(at.x - halo, at.y - halo, halo * 2.0, halo * 2.0),
                    text_color,
                )
                .corner_radii(Corners::all(halo)),
            );
        }
        window.paint_quad(
            fill(rect(at.x - dot, at.y - dot, dot * 2.0, dot * 2.0), line)
                .corner_radii(Corners::all(dot)),
        );
    }
}

fn plot_canvas(
    plot: Plot,
    options: ChartOptions,
    miniature: bool,
    selected: Option<usize>,
    measured: Option<Rc<Cell<Option<Bounds<Pixels>>>>>,
    cx: &App,
) -> impl IntoElement {
    let line = series_color(options, cx);
    let labels = axis_labels(&value_ticks(plot.min, plot.max));
    canvas(
        move |bounds, window, cx| {
            let font = font(cx.theme().font_family.clone());
            let font_size = ui_px(10., cx);
            let label_width = labels
                .iter()
                .map(|text| {
                    let run = TextRun {
                        len: text.len(),
                        font: font.clone(),
                        ..Default::default()
                    };
                    window
                        .text_system()
                        .shape_line(text.clone().into(), font_size, &[run], None)
                        .width()
                })
                .fold(px(0.), Pixels::max);
            let frame = plot_frame(bounds, miniature, label_width, cx);
            if let Some(measured) = measured {
                measured.set(Some(frame));
            }
            PlotLayout {
                frame,
                area: bounds,
                miniature,
            }
        },
        move |_, layout, window, cx| paint_plot(plot, layout, line, selected, window, cx),
    )
    .w_full()
    .h(ui_px(HEIGHT, cx))
    .flex_shrink_0()
}

pub(super) fn preview_plot(data: &ChartSeries<'_>, cx: &App) -> Option<AnyElement> {
    let options = ChartOptions::default();
    let plot = Plot::new(data.points, options)?;
    Some(plot_canvas(plot, options, true, None, None, cx).into_any_element())
}

fn sample_label(sample: &ChartPoint, time_format: TimeFormat) -> String {
    format!(
        "{}: {}",
        display_chart_time(sample.received_at, time_format),
        sample.value
    )
}

fn sample_tooltip(sample: &ChartPoint, time_format: TimeFormat, cx: &App) -> impl IntoElement {
    let rows = [
        ("Time", display_chart_time(sample.received_at, time_format)),
        ("Value", short_value(sample.value)),
        ("Raw", sample.value.to_string()),
    ];
    // Anchor to the chart's current layout, including after a resize or scroll.
    div()
        .absolute()
        .right(ui_px(11., cx))
        .top_0()
        .size_0()
        .child(
            deferred(
                anchored()
                    .anchor(Anchor::BottomRight)
                    .offset(point(px(0.), -ui_px(4., cx)))
                    .child(
                        chart_paper(cx)
                            .max_w(ui_px(320., cx))
                            .text_size(ui_px(11., cx))
                            .px_2()
                            .py_1()
                            .children(rows.map(|(label, value)| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .w(ui_px(38., cx))
                                            .flex_shrink_0()
                                            .whitespace_nowrap()
                                            .child(label),
                                    )
                                    .child(div().min_w_0().truncate().child(value))
                            })),
                    ),
            )
            .with_priority(1),
        )
}

pub fn render_chart<V: ChartInteraction>(
    data: ChartSeries<'_>,
    hover: Option<MessageId>,
    plot_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    options: ChartOptions,
    loading: bool,
    cx: &mut Context<V>,
) -> AnyElement {
    let (Some(last), Some(plot)) = (data.points.last(), Plot::new(data.points, options)) else {
        let label = if loading {
            "Loading chart…"
        } else {
            "No numeric data"
        };
        return div()
            .id("chart-empty")
            .role(Role::Label)
            .aria_label(label)
            .h(ui_px(HEIGHT, cx))
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(label)
            .into_any_element();
    };
    let time_format = options.time_format;
    let count = data.points.len();
    let summary = format!(
        "Numeric chart. {count} samples. Y axis from {} to {}. Latest {}. {} messages omitted.{}",
        plot.min,
        plot.max,
        sample_label(last, time_format),
        data.skipped,
        if data.truncated {
            " Showing the most recent 500 messages."
        } else {
            ""
        }
    );
    let ids: Rc<[_]> = data.points.iter().map(|sample| sample.id).collect();
    let mouse_ids = ids.clone();
    let x_positions: Vec<_> = plot.positions.iter().map(|(x, _)| *x).collect();
    let selected = hover.and_then(|id| ids.iter().position(|sample| *sample == id));
    let clear_sample = |this: &mut V, cx: &mut Context<V>| {
        if this.chart_hover().is_some() {
            this.set_chart_hover(None);
            cx.notify();
        }
    };
    let plot = plot_canvas(
        plot,
        options,
        false,
        selected,
        Some(plot_bounds.clone()),
        cx,
    );
    let focus_color = cx.theme().ring;
    div().id("numeric-chart").role(Role::GraphicsObject)
        .aria_label(summary)
        .aria_description("Use Left and Right to inspect samples, Home for the first sample and End for the latest. Tab leaves the chart.")
        .when_some(selected, |d, ix| d.aria_value(sample_label(&data.points[ix], time_format)))
        .a11y_synthetic_children({
            // Supply semantic children for canvas points without re-creating a
            // control for every archived point in the card.
            let samples: Vec<_> = data.points.iter().rev().take(50).map(|p| (p.id, sample_label(p, time_format))).collect();
            move |builder| for (id, label) in samples {
                let mut node = gpui_kit::accesskit::Node::new(Role::Label);
                node.set_label(label);
                builder.push_child(builder.synthetic_node_id(id.0), node);
            }
        })
        .relative().focusable().tab_stop(true).border_1().border_color(transparent_black())
        .focus(|style| style.border_color(focus_color))
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            let current = this.chart_hover().and_then(|id| ids.iter().position(|sample| *sample == id));
            let index = match event.keystroke.key.as_str() {
                "left" => current.map_or(count - 1, |ix| ix.saturating_sub(1)),
                "right" => current.map_or(count - 1, |ix| (ix + 1).min(count - 1)),
                "home" => 0,
                "end" => count - 1,
                "escape" if this.chart_hover().is_some() => {
                    clear_sample(this, cx);
                    window.prevent_default(); cx.stop_propagation(); return;
                }
                _ => return,
            };
            this.set_chart_hover(Some(ids[index]));
            window.prevent_default(); cx.stop_propagation(); cx.notify();
        }))
        .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
            let Some(frame) = plot_bounds.get() else { return };
            let x = ((event.position.x - frame.left()) / frame.size.width).clamp(0.0, 1.0);
            let next = nearest_index(&x_positions, x).map(|ix| mouse_ids[ix]);
            if this.chart_hover() != next { this.set_chart_hover(next); cx.notify(); }
        }))
        // A window mouse-exit event does not fire when moving onto a sibling
        // card. Track this chart's hover region, including layout changes.
        .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
        .on_hover(cx.listener(move |this, hovered, _, cx| {
            if !hovered { clear_sample(this, cx); }
        }))
        .on_scroll(cx.listener(move |this, _, _, cx| clear_sample(this, cx)))
        .on_mouse_down_out(cx.listener(move |this, _, _, cx| clear_sample(this, cx)))
        .child(plot)
        .when_some(selected, |d, ix| d.child(sample_tooltip(&data.points[ix], time_format, cx)))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{
        ChartOptions, ChartPoint, MessageId, Plot, SystemTime, axis_labels, monotone_controls,
        nearest_index, short_value, value_ticks,
    };

    #[test]
    fn axis_uses_readable_ticks_and_does_not_flatten_clipped_values() {
        assert_eq!(value_ticks(11.0, 13.0), [11.0, 11.5, 12.0, 12.5, 13.0]);
        assert_eq!(short_value(200_000_000_000.0), "200b");
        assert_eq!(short_value(-0.125), "-0.125");
        assert_eq!(value_ticks(-f64::MAX, f64::MAX), [-f64::MAX, f64::MAX]);

        let start = SystemTime::UNIX_EPOCH;
        let points = [(1, -6.), (2, -2.), (4, 3.)].map(|(seconds, value)| ChartPoint {
            id: MessageId::new(),
            received_at: start + std::time::Duration::from_secs(seconds),
            value,
        });
        let plot = Plot::new(
            &points,
            ChartOptions {
                y_min: Some(-4.),
                y_max: Some(0.),
                time_start: Some(start),
                ..ChartOptions::default()
            },
        )
        .unwrap();
        assert_eq!(plot.positions, [(0.25, -0.5), (0.5, 0.5), (1.0, 1.75)]);
    }

    #[test]
    fn close_large_ticks_keep_distinct_labels_without_changing_compact_labels() {
        assert_eq!(
            axis_labels(&[1250.0, 1260.0, 1270.0, 1280.0, 1290.0, 1300.0]),
            ["1.25k", "1.26k", "1.27k", "1.28k", "1.29k", "1.3k"]
        );
        assert_eq!(
            axis_labels(&[1250.1, 1250.2, 1250.3]),
            ["1.2501k", "1.2502k", "1.2503k"]
        );
    }

    #[test]
    fn nearest_sample_keeps_first_on_ties() {
        assert_eq!(nearest_index(&[], 0.5), None);
        assert_eq!(nearest_index(&[0.0, 0.5, 0.5, 1.0], 0.55), Some(1));
        assert_eq!(nearest_index(&[0.0, 1.0], 0.5), Some(0));
    }
    #[test]
    fn monotone_controls_stay_finite_and_within_segment_bounds() {
        let points = [(0.0, 0.1), (0.3, 0.9), (0.5, 0.3), (0.5, 0.5), (1.0, 1.0)];
        for (segment, controls) in points.windows(2).zip(monotone_controls(&points)) {
            if let Some((a, b)) = controls {
                for (x, y) in [a, b] {
                    assert!(x.is_finite() && y.is_finite());
                    assert!((segment[0].0..=segment[1].0).contains(&x));
                    assert!(
                        (segment[0].1.min(segment[1].1)..=segment[0].1.max(segment[1].1))
                            .contains(&y)
                    );
                }
            } else {
                assert_eq!(segment[0].0, segment[1].0);
            }
        }
    }
}
