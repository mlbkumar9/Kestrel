//! Per-frame graph on the Metrics page: one metric, one line per encode. Ctrl and the wheel
//! zoom, dragging moves along the clip, and the legend reads out the frame under the pointer.

use gpui::{
    AnyElement, App, Bounds, ContentMask, Context, DispatchPhase, Entity, FontWeight, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, PathStyle, Pixels, Point, Rgba,
    ScrollWheelEvent, SharedString, TextRun, Window, canvas, div, fill, point, prelude::*, px,
    size,
};
use kestrel_core::metrics::{FrameRow, MetricsOutcome};

use crate::app::Kestrel;
use crate::state::metric_graph::{
    MAX_SERIES, Sample, available, curve, last_frame, ticks, value_at, value_range,
};
use crate::theme::{Theme, hex};
use crate::widgets::{BtnKind, button, card, mono, section_title, segmented, tabular_font};

/// Line colours in fixed order: a file keeps its colour when others are hidden. Chosen to stay
/// apart for colour-blind readers and against the card, separately for each theme.
const SERIES_DARK: [u32; MAX_SERIES] = [
    0x338CED, 0xE76624, 0x00A888, 0xD28E05, 0xE24D8B, 0x0AAC23, 0x9887EF, 0xEB6263,
];
const SERIES_LIGHT: [u32; MAX_SERIES] = [
    0x257DE0, 0xF47230, 0x00B894, 0xF2A600, 0xEE7FAC, 0x008A17, 0x6A4CE2, 0xEC4647,
];

const PLOT_HEIGHT: f32 = 260.0;
const MARGIN_LEFT: f32 = 54.0;
const MARGIN_RIGHT: f32 = 16.0;
const MARGIN_TOP: f32 = 22.0;
const MARGIN_BOTTOM: f32 = 24.0;
/// Range factor of one zoom step.
const ZOOM_STEP: f64 = 0.8;

fn series_color(index: usize, t: &Theme) -> Rgba {
    let colors = if t.light { SERIES_LIGHT } else { SERIES_DARK };
    hex(colors[index % MAX_SERIES])
}

/// The part of the canvas that holds the lines.
fn plot_area(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    Bounds {
        origin: bounds.origin + point(px(MARGIN_LEFT), px(MARGIN_TOP)),
        size: size(
            (bounds.size.width - px(MARGIN_LEFT + MARGIN_RIGHT)).max(px(1.0)),
            (bounds.size.height - px(MARGIN_TOP + MARGIN_BOTTOM)).max(px(1.0)),
        ),
    }
}

/// Where `x` lies across the plot; 0 is the left edge and 1 the right one.
fn fraction(plot: Bounds<Pixels>, x: Pixels) -> f64 {
    f64::from((x - plot.left()) / plot.size.width)
}

impl Kestrel {
    /// The graph card, once a run has per-frame scores.
    pub fn render_metric_graph(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme();
        let outcome = self.metrics.outcome.as_ref()?;
        let metrics = available(outcome);
        let graph = &self.metrics.graph;
        let metric = graph.metric(&metrics)?;
        let last = last_frame(outcome);
        let (start, end) = graph.view(last);
        let zoomed = graph.is_zoomed();
        let cursor = graph.cursor;
        let left_out = outcome.files.len().saturating_sub(MAX_SERIES);

        let legend: Vec<AnyElement> = outcome
            .files
            .iter()
            .enumerate()
            .take(MAX_SERIES)
            .filter_map(|(index, file)| {
                let measured = file.outcome.as_ref().ok()?;
                let value = match cursor {
                    Some(frame) => value_at(&measured.rows, metric, frame)
                        .map_or_else(|| "-".to_owned(), |value| metric.format(value)),
                    None => metric.mean(measured).map_or_else(
                        || "-".to_owned(),
                        |mean| format!("mean {}", metric.format(mean)),
                    ),
                };
                Some(
                    div()
                        .id(("met-graph-file", index))
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .max_w(px(340.0))
                        .cursor_pointer()
                        .when(!graph.is_shown(index), |this| this.opacity(0.4))
                        .child(
                            div()
                                .flex_none()
                                .w(px(14.0))
                                .h(px(3.0))
                                .rounded_full()
                                .bg(series_color(index, &t)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.0))
                                .text_color(t.muted)
                                .child(file.name()),
                        )
                        .child(mono(value).flex_none().text_color(t.text))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.metrics.graph.toggle(index);
                            cx.notify();
                        }))
                        .into_any_element(),
                )
            })
            .collect();

        let selected = metrics.iter().position(|m| *m == metric).unwrap_or(0);
        let labels: Vec<&'static str> = metrics.iter().map(|metric| metric.label()).collect();
        let picker = segmented(
            cx,
            "met-graph-metric",
            labels,
            selected,
            &t,
            move |this: &mut Kestrel, index, cx| {
                this.metrics.graph.set_metric(metrics[index]);
                cx.notify();
            },
        );
        let zoom = |cx: &mut Context<Self>, id: &'static str, text: &'static str, factor: f64| {
            button(id, &t, BtnKind::Default, true)
                .child(text)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.metrics.graph.zoom(last, 0.5, factor);
                    cx.notify();
                }))
        };
        let position = match cursor {
            Some(frame) => format!("Frame {frame}"),
            None => format!("Frames {:.0} to {:.0}", start.ceil(), end.floor()),
        };
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.0))
            .child(section_title("Per frame", &t))
            .child(picker)
            .child(mono(position).text_color(t.muted))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .justify_end()
                    .gap(px(6.0))
                    .child(zoom(cx, "met-graph-in", "Zoom in", 0.5))
                    .child(zoom(cx, "met-graph-out", "Zoom out", 2.0))
                    .child(
                        button("met-graph-reset", &t, BtnKind::Ghost, true)
                            .child("Whole clip")
                            .when(!zoomed, |this| this.opacity(0.5))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.metrics.graph.reset_zoom();
                                cx.notify();
                            })),
                    ),
            );

        let entity = cx.entity();
        let plot = canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                paint(&entity, bounds, &t, window, cx);
                listen(&entity, plot_area(bounds), last, window);
            },
        )
        .w_full()
        .h(px(PLOT_HEIGHT));

        let modifier = if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Ctrl"
        };
        let mut hint = format!(
            "{modifier} and the mouse wheel zoom, dragging moves along the clip, a double click \
             shows all of it. Click a file to hide its line."
        );
        if left_out > 0 {
            hint.push_str(&format!(
                " The graph shows the first {MAX_SERIES} files; {left_out} more are in the table \
                 and the CSV files."
            ));
        }
        Some(
            card(&t)
                .p(px(16.0))
                .gap(px(12.0))
                .child(header)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x(px(18.0))
                        .gap_y(px(6.0))
                        .children(legend),
                )
                .child(plot)
                .child(div().text_size(px(11.0)).text_color(t.faint).child(hint))
                .into_any_element(),
        )
    }
}

/// Mouse handling, registered for the frame being painted.
fn listen(entity: &Entity<Kestrel>, plot: Bounds<Pixels>, last: usize, window: &mut Window) {
    // The page scrolls, so part of the plot may lie outside the visible area.
    let visible = plot.intersect(&window.content_mask().bounds);
    let view = entity.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        let at = fraction(plot, event.position.x);
        let inside = visible.contains(&event.position);
        let held = event.pressed_button == Some(MouseButton::Left);
        view.update(cx, |this, cx| {
            let graph = &mut this.metrics.graph;
            // A release outside the window never arrives, so the button state decides.
            let moved = if held {
                graph.pan_to(last, at)
            } else {
                graph.end_pan()
            };
            let (start, end) = graph.view(last);
            let cursor = inside.then(|| (start + (end - start) * at).round().max(0.0) as usize);
            if moved || graph.cursor != cursor {
                graph.cursor = cursor;
                cx.notify();
            }
        });
    });
    let view = entity.clone();
    window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
        if phase != DispatchPhase::Bubble
            || event.button != MouseButton::Left
            || !visible.contains(&event.position)
        {
            return;
        }
        let at = fraction(plot, event.position.x);
        view.update(cx, |this, cx| {
            if event.click_count == 2 {
                this.metrics.graph.reset_zoom();
                cx.notify();
            } else {
                this.metrics.graph.start_pan(last, at);
            }
        });
    });
    let view = entity.clone();
    window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
        view.update(cx, |this, _| {
            this.metrics.graph.end_pan();
        });
    });
    let view = entity.clone();
    window.on_mouse_event(move |event: &ScrollWheelEvent, phase, _, cx| {
        // Without Ctrl (Cmd on macOS) the wheel scrolls the page as usual.
        if phase != DispatchPhase::Bubble
            || !event.modifiers.secondary()
            || !visible.contains(&event.position)
        {
            return;
        }
        let delta = f32::from(event.delta.pixel_delta(px(20.0)).y);
        if delta != 0.0 {
            let factor = if delta > 0.0 {
                ZOOM_STEP
            } else {
                1.0 / ZOOM_STEP
            };
            let anchor = fraction(plot, event.position.x);
            view.update(cx, |this, cx| {
                this.metrics.graph.zoom(last, anchor, factor);
                cx.notify();
            });
        }
        cx.stop_propagation();
    });
}

/// One line of axis text. `align` is the share of its width left of `at`.
fn text(
    content: String,
    at: Point<Pixels>,
    align: f32,
    color: Rgba,
    window: &mut Window,
    cx: &mut App,
) {
    let content = SharedString::from(content);
    let run = TextRun {
        len: content.len(),
        font: tabular_font(FontWeight::MEDIUM),
        color: color.into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(content, px(11.0), &[run], None);
    let origin = point(at.x - line.width * align, at.y);
    let _ = line.paint(origin, px(14.0), window, cx);
}

fn paint(
    entity: &Entity<Kestrel>,
    bounds: Bounds<Pixels>,
    t: &Theme,
    window: &mut Window,
    cx: &mut App,
) {
    let plot = plot_area(bounds);
    let columns = f32::from(plot.size.width).ceil() as usize;
    let app = entity.read(cx);
    let Some(outcome) = app.metrics.outcome.as_ref() else {
        return;
    };
    let graph = &app.metrics.graph;
    let Some(metric) = graph.metric(&available(outcome)) else {
        return;
    };
    let view = graph.view(last_frame(outcome));
    let cursor = graph.cursor;
    let shown = shown_files(outcome, |index| graph.is_shown(index));
    let none_shown = shown.is_empty();
    let lines: Vec<(usize, Vec<Vec<Sample>>)> = shown
        .iter()
        .map(|(index, rows)| (*index, curve(rows, metric, view, columns)))
        .collect();
    let marks: Vec<(usize, f64)> = cursor
        .map(|frame| {
            shown
                .iter()
                .filter_map(|(index, rows)| Some((*index, value_at(rows, metric, frame)?)))
                .collect()
        })
        .unwrap_or_default();
    let values = lines
        .iter()
        .flat_map(|(_, runs)| runs.iter().flatten())
        .filter(|(frame, _)| *frame >= view.0 && *frame <= view.1)
        .map(|(_, value)| *value);
    let Some((low, high)) = value_range(metric, values) else {
        let middle = point(plot.center().x, plot.center().y - px(7.0));
        let message = if none_shown {
            "Every file is hidden"
        } else {
            "No scores in this range"
        };
        text(message.to_owned(), middle, 0.5, t.faint, window, cx);
        return;
    };

    let x =
        |frame: f64| plot.left() + plot.size.width * ((frame - view.0) / (view.1 - view.0)) as f32;
    let y = |value: f64| plot.bottom() - plot.size.height * ((value - low) / (high - low)) as f32;

    text(
        metric.axis().to_owned(),
        bounds.origin,
        0.0,
        t.muted,
        window,
        cx,
    );
    let (levels, decimals) = ticks(low, high, 5);
    for value in levels {
        let at = y(value);
        window.paint_quad(fill(
            Bounds::new(point(plot.left(), at), size(plot.size.width, px(1.0))),
            t.line,
        ));
        text(
            format!("{value:.decimals$}"),
            point(plot.left() - px(8.0), at - px(7.0)),
            1.0,
            t.faint,
            window,
            cx,
        );
    }
    // Frame numbers are whole, so ticks between two frames are dropped.
    for value in ticks(view.0, view.1, 8).0 {
        if (value - value.round()).abs() < 1e-6 {
            text(
                format!("{value:.0}"),
                point(x(value), plot.bottom() + px(7.0)),
                0.5,
                t.faint,
                window,
                cx,
            );
        }
    }

    window.with_content_mask(Some(ContentMask { bounds: plot }), |window| {
        for (index, runs) in &lines {
            let color = series_color(*index, t);
            for run in runs {
                if let [(frame, value)] = run.as_slice() {
                    dot(point(x(*frame), y(*value)), 2.0, color, window);
                    continue;
                }
                // Crowded curves get a thinner line, so their spikes stay apart.
                let width = if run.len() > columns { 1.25 } else { 2.0 };
                let mut path = PathBuilder::stroke(px(width));
                if let PathStyle::Stroke(options) = path.style {
                    // Mitred corners would overshoot the real extremes on sharp spikes.
                    path.style = PathStyle::Stroke(options.with_miter_limit(1.0));
                }
                for (position, (frame, value)) in run.iter().enumerate() {
                    let at = point(x(*frame), y(*value));
                    if position == 0 {
                        path.move_to(at);
                    } else {
                        path.line_to(at);
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }
        }
    });
    if let Some(frame) = cursor.map(|frame| frame as f64)
        && frame >= view.0
        && frame <= view.1
    {
        window.paint_quad(fill(
            Bounds::new(point(x(frame), plot.top()), size(px(1.0), plot.size.height)),
            t.faint,
        ));
        for (index, value) in &marks {
            let at = point(x(frame), y(*value));
            dot(at, 6.0, t.panel, window);
            dot(at, 4.0, series_color(*index, t), window);
        }
    }
}

fn dot(center: Point<Pixels>, radius: f32, color: Rgba, window: &mut Window) {
    let quad = fill(
        Bounds::new(
            center - point(px(radius), px(radius)),
            size(px(radius * 2.0), px(radius * 2.0)),
        ),
        color,
    );
    window.paint_quad(quad.corner_radii(px(radius)));
}

/// Position and rows of every measured file the legend has switched on.
fn shown_files(
    outcome: &MetricsOutcome,
    is_shown: impl Fn(usize) -> bool,
) -> Vec<(usize, &[FrameRow])> {
    outcome
        .files
        .iter()
        .enumerate()
        .filter(|(index, _)| is_shown(*index))
        .filter_map(|(index, file)| Some((index, file.outcome.as_ref().ok()?.rows.as_slice())))
        .collect()
}
