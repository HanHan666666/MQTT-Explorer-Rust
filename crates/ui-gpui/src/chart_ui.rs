//! Compact time-series display for numeric topic history.

use crate::chart_data::{ChartData, bounds, normalized_with_range};
use gpui_kit::{component::ActiveTheme, *};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Interpolation {
    #[default]
    Curve,
    Linear,
    Basis,
    StepBefore,
    StepAfter,
}

#[derive(Clone, Copy)]
pub struct ChartOptions {
    pub interpolation: Interpolation,
    pub color: Option<Hsla>,
    pub y_min: Option<f64>,
    pub y_max: Option<f64>,
    pub height: Pixels,
}
impl Default for ChartOptions {
    fn default() -> Self {
        Self {
            interpolation: Interpolation::Curve,
            color: None,
            y_min: None,
            y_max: None,
            height: px(110.),
        }
    }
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

/// Render a fixed-height chart using the current theme. The caller owns loading,
/// refreshing, pausing, and clearing chart data.
pub(crate) trait ChartInteraction: 'static {
    fn set_chart_hover(&mut self, hover: Option<f32>);
    fn chart_hover(&self) -> Option<f32>;
}

impl ChartInteraction for crate::Explorer {
    fn set_chart_hover(&mut self, hover: Option<f32>) {
        self.chart_hover = hover;
    }
    fn chart_hover(&self) -> Option<f32> {
        self.chart_hover
    }
}

pub fn render_chart<V: ChartInteraction>(
    data: &ChartData,
    hover: Option<f32>,
    plot_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    options: ChartOptions,
    cx: &mut Context<V>,
) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let grid = theme.border;
    let line = options.color.unwrap_or(theme.primary);
    let Some((start, end, min, max)) = bounds(&data.points) else {
        return div()
            .id("chart-empty")
            .role(Role::Label)
            .aria_label("Chart: no numeric data in recent messages")
            .h(options.height)
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(muted)
            .child("No numeric data in recent messages")
            .into_any_element();
    };
    let custom_min = options
        .y_min
        .filter(|value| value.is_finite())
        .unwrap_or(min);
    let custom_max = options
        .y_max
        .filter(|value| value.is_finite())
        .unwrap_or(max);
    let (min, max) = if custom_min < custom_max {
        (custom_min, custom_max)
    } else {
        (min, max)
    };
    let positions = normalized_with_range(&data.points, Some((min, max)));
    let controls = monotone_controls(&positions);
    let time = |value: std::time::SystemTime| {
        let date: chrono::DateTime<chrono::Utc> = value.into();
        date.format("%H:%M:%S UTC").to_string()
    };
    let count = data.points.len();
    let summary = format!(
        "Numeric chart. {count} samples. Minimum {min}, maximum {max}. Latest value {} at {}. {} messages omitted.",
        data.points.last().unwrap().value,
        time(end),
        data.skipped
    );
    let keyboard_points: Vec<f32> = positions.iter().map(|p| p.0).collect();
    let note = if let Some(sample) = hover.and_then(|x| data.nearest(x)) {
        format!("{} · {}", time(sample.received_at), sample.value)
    } else if data.truncated {
        format!("{count} points · recent 500 messages")
    } else {
        format!("{count} points")
    };
    let prepaint_bounds = plot_bounds.clone();
    let hover_bounds = plot_bounds.clone();
    let canvas = canvas(
        move |bounds, _, _| {
            prepaint_bounds.set(Some(bounds));
        },
        move |bounds, _, window, _| {
            let left = bounds.origin.x + px(4.);
            let top = bounds.origin.y + px(4.);
            let width = (bounds.size.width - px(8.)).max(px(1.));
            let height = (bounds.size.height - px(8.)).max(px(1.));
            let mut grid_path = PathBuilder::stroke(px(0.5));
            for fraction in [0.0, 0.25, 0.5, 0.75, 1.0] {
                let y = top + height * fraction;
                grid_path.move_to(point(left, y));
                grid_path.line_to(point(left + width, y));
            }
            if let Ok(path) = grid_path.build() {
                window.paint_path(path, grid);
            }
            if let Some(x) = hover {
                let mut crosshair = PathBuilder::stroke(px(1.));
                let x = left + width * x.clamp(0.0, 1.0);
                crosshair.move_to(point(x, top));
                crosshair.line_to(point(x, top + height));
                if let Ok(path) = crosshair.build() {
                    window.paint_path(path, muted);
                }
            }
            let project = |(x, y): (f32, f32)| point(left + width * x, top + height * (1.0 - y));
            let mut path = PathBuilder::stroke(px(2.));
            if options.interpolation == Interpolation::Basis && positions.len() >= 3 {
                let first = positions[0];
                let second = positions[1];
                path.move_to(project(first));
                path.line_to(project((
                    (5.0 * first.0 + second.0) / 6.0,
                    (5.0 * first.1 + second.1) / 6.0,
                )));
                for index in 1..positions.len() {
                    let previous = positions[index - 1];
                    let current = positions[index];
                    let next = positions.get(index + 1).copied().unwrap_or(current);
                    let a = (
                        (2.0 * previous.0 + current.0) / 3.0,
                        (2.0 * previous.1 + current.1) / 3.0,
                    );
                    let b = (
                        (previous.0 + 2.0 * current.0) / 3.0,
                        (previous.1 + 2.0 * current.1) / 3.0,
                    );
                    let end = (
                        (previous.0 + 4.0 * current.0 + next.0) / 6.0,
                        (previous.1 + 4.0 * current.1 + next.1) / 6.0,
                    );
                    path.cubic_bezier_to(project(end), project(a), project(b));
                }
                path.line_to(project(*positions.last().unwrap()));
            } else {
                for (index, (x, y)) in positions.iter().enumerate() {
                    let position = project((*x, *y));
                    if index == 0 {
                        path.move_to(position);
                    } else {
                        let previous = positions[index - 1];
                        match options.interpolation {
                            Interpolation::Linear => path.line_to(position),
                            Interpolation::StepBefore => {
                                path.line_to(project((previous.0, *y)));
                                path.line_to(position);
                            }
                            Interpolation::StepAfter => {
                                path.line_to(project((*x, previous.1)));
                                path.line_to(position);
                            }
                            Interpolation::Curve => {
                                if let Some((a, b)) = controls[index - 1] {
                                    path.cubic_bezier_to(position, project(a), project(b));
                                } else {
                                    path.line_to(position);
                                }
                            }
                            Interpolation::Basis => path.line_to(position),
                        }
                    }
                }
            }
            if positions.len() == 1 {
                let (x, y) = positions[0];
                let position = point(left + width * x, top + height * (1.0 - y));
                path.move_to(point(position.x - px(2.), position.y));
                path.line_to(point(position.x + px(2.), position.y));
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, line);
            }
        },
    )
    .size_full();
    div()
        .id("numeric-chart")
        .role(Role::GraphicsObject)
        .aria_label(summary)
        .aria_description("Use Left and Right to inspect samples, Home for the first sample and End for the latest. Tab leaves the chart.")
        .aria_value(note.clone())
        .a11y_synthetic_children({
            // Canvas paths carry no text. Provide recent samples as semantic
            // children so a screen reader can inspect actual values and times.
            let samples:Vec<_>=data.points.iter().rev().take(50).map(|p|(p.id,format!("{}: {}",time(p.received_at),p.value))).collect();
            move|builder|for (id,label) in samples {
                let mut node=gpui_kit::accesskit::Node::new(Role::Label);
                node.set_label(label);
                let node_id=builder.synthetic_node_id(id.0);
                builder.push_child(node_id,node);
            }
        })
        .focusable()
        .tab_stop(true)
        .focus(|style|style.border_1().border_color(line))
        .on_key_down(cx.listener(move|this,event:&KeyDownEvent,window,cx|{
            if matches!(event.keystroke.key.as_str(),"left"|"right"|"home"|"end") {
                let current=this.chart_hover().and_then(|x|keyboard_points.iter().enumerate().min_by(|(_,a),(_,b)|(**a-x).abs().total_cmp(&(**b-x).abs())).map(|(i,_)|i)).unwrap_or(keyboard_points.len()-1);
                let index=match event.keystroke.key.as_str(){"left"=>current.saturating_sub(1),"right"=>(current+1).min(keyboard_points.len()-1),"home"=>0,_=>keyboard_points.len()-1};
                this.set_chart_hover(Some(keyboard_points[index]));
                window.prevent_default();cx.stop_propagation();cx.notify();
            }
        }))
        .w_full()
        .flex()
        .flex_col()
        .gap_1()
        .text_xs()
        .text_color(muted)
        .child(
            div()
                .flex()
                .justify_between()
                .child(format!("{max:.4}"))
                .child(note),
        )
        .child(
            div()
                .w_full()
                .h(options.height.max(px(40.)).min(px(500.)))
                .child(canvas)
                .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                    if let Some(bounds) = hover_bounds.get() {
                        let width = (bounds.size.width - px(8.)).max(px(1.));
                        let x =
                            ((event.position.x - bounds.origin.x - px(4.)) / width).clamp(0.0, 1.0);
                        this.set_chart_hover(Some(x));
                        cx.notify();
                    }
                }))
                .on_mouse_exit(cx.listener(|this, _, _, cx| {
                    this.set_chart_hover(None);
                    cx.notify();
                })),
        )
        .child(
            div()
                .flex()
                .justify_between()
                .child(format!("{min:.4} · {}", time(start)))
                .child(time(end)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::monotone_controls;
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
