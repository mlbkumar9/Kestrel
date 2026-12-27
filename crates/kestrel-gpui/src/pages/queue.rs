//! Queue: the running job and the table of every job.

use gpui::{
    AnyElement, BoxShadow, Context, FontWeight, MouseButton, SharedString, Window, deferred, div,
    point, prelude::*, px,
};

use super::page_scroll;
use crate::app::{JobAction, Kestrel};
use crate::state::format::{format_clock, format_speed};
use crate::state::job_details::result_lines;
use crate::state::queue::{JobStatus, QueueJob, WHEN_DONE};
use crate::widgets::{
    BtnKind, Col, TagKind, body_row, button, card, header_row, icon, mono, mono_line, one_line,
    progress_bar, tag,
};

const COLS: [Col; 7] = [
    Col::grow(2.2),
    Col::fixed(96.0),
    Col::grow(1.4),
    Col::fixed(130.0),
    Col::fixed(136.0),
    Col::fixed(100.0),
    Col::fixed(48.0),
];

pub fn status_kind(status: &JobStatus) -> TagKind {
    match status {
        JobStatus::Queued | JobStatus::Skipped => TagKind::Plain,
        JobStatus::Encoding => TagKind::Acc,
        JobStatus::Done => TagKind::Ok,
        JobStatus::Failed(_) => TagKind::Bad,
        JobStatus::Cancelled => TagKind::Warn,
    }
}

impl Kestrel {
    /// Menu for one queue row: its details, stop, retry, remove and reveal the output.
    fn job_menu(&self, cx: &mut Context<Self>, id: u64, status: &JobStatus) -> AnyElement {
        let t = self.theme();
        let key = SharedString::from(format!("q-menu-{id}"));
        let open = self.open_menu.as_ref() == Some(&key);
        let toggle = key.clone();
        let trigger = button(
            SharedString::from(format!("q-more-{id}")),
            &t,
            BtnKind::Ghost,
            true,
        )
        .child(icon("more", 14.0, t.muted))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                this.open_menu = if this.open_menu.as_ref() == Some(&toggle) {
                    None
                } else {
                    Some(toggle.clone())
                };
                cx.stop_propagation();
                cx.notify();
            }),
        );
        let can_stop = matches!(status, JobStatus::Queued | JobStatus::Encoding);
        let can_retry = matches!(
            status,
            JobStatus::Failed(_) | JobStatus::Cancelled | JobStatus::Skipped
        );
        let can_remove = !matches!(status, JobStatus::Encoding);
        let has_details = self.activity.job(id).is_some();
        let entries = [
            ("activity", "Show details", has_details, JobAction::Details),
            ("stop", "Stop", can_stop, JobAction::Stop),
            ("refresh", "Retry", can_retry, JobAction::Retry),
            ("trash", "Remove", can_remove, JobAction::Remove),
            ("folder", "Reveal output", true, JobAction::Reveal),
        ];
        let menu = open.then(|| {
            let items = entries.into_iter().map(|(glyph, text, enabled, action)| {
                div()
                    .id(SharedString::from(format!("q-item-{id}-{action:?}")))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(30.0))
                    .px(px(10.0))
                    .rounded(px(6.0))
                    .text_size(px(13.0))
                    .whitespace_nowrap()
                    .when(enabled, |this| {
                        this.cursor_pointer()
                            .text_color(t.text)
                            .hover(move |s| s.bg(t.raised))
                    })
                    .when(!enabled, |this| this.text_color(t.faint))
                    .child(icon(glyph, 13.0, if enabled { t.muted } else { t.faint }))
                    .child(text)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if !enabled {
                                return;
                            }
                            this.open_menu = None;
                            this.job_action(id, action, cx);
                            cx.notify();
                        }),
                    )
            });
            deferred(
                div()
                    .absolute()
                    .top(px(30.0))
                    .right_0()
                    .w(px(168.0))
                    .flex()
                    .flex_col()
                    .p(px(4.0))
                    .rounded(px(10.0))
                    .bg(t.panel)
                    .border_1()
                    .border_color(t.line2)
                    .shadow(vec![BoxShadow {
                        color: t.shadow.into(),
                        offset: point(px(0.0), px(12.0)),
                        blur_radius: px(32.0),
                        spread_radius: px(0.0),
                    }])
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(items),
            )
            .with_priority(10)
        });
        div()
            .relative()
            .child(trigger)
            .children(menu)
            .into_any_element()
    }

    /// Output size and its share of the original, over the time taken or left.
    fn result_cell(&self, job: &QueueJob) -> AnyElement {
        let t = self.theme();
        let (size, time) = result_lines(job).unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(mono(size).text_color(t.text).whitespace_nowrap())
            .child(
                mono(time)
                    .text_size(px(11.0))
                    .text_color(t.faint)
                    .whitespace_nowrap(),
            )
            .into_any_element()
    }

    /// The figures under the running job's progress bar.
    fn live_figures(&self, job: &QueueJob) -> Vec<String> {
        let live = self.queue.live();
        let mut figures = Vec::new();
        figures.extend(job.note.clone());
        if let Some(progress) = job.progress.filter(|progress| progress.passes > 1) {
            figures.push(format!("pass {} of {}", progress.pass, progress.passes));
        }
        if let Some(fps) = live.fps {
            figures.push(format!("{fps:.1} fps"));
        }
        if let Some(speed) = live.speed {
            figures.push(format!("{} realtime", format_speed(speed)));
        }
        if let Some(eta) = live.eta_seconds {
            figures.push(format!("ETA {}", format_clock(eta)));
        }
        figures.push(format!(
            "elapsed {}",
            format_clock(self.queue.elapsed_seconds())
        ));
        if let Some((size, _)) = result_lines(job).filter(|(size, _)| !size.is_empty()) {
            figures.push(format!("size {size}"));
        }
        figures
    }

    pub fn render_queue(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme();
        let running = self.queue.running;
        let paused = self.queue.paused;
        let current = self.queue.current().cloned();

        let hero = match current {
            Some(job) => {
                let position = self
                    .queue
                    .position()
                    .map_or(String::new(), |(index, total)| {
                        format!(" {index} of {total}")
                    });
                let stats = self.live_figures(&job).into_iter().map(mono);
                let left = div()
                    .flex_1()
                    .min_w(px(260.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("Encoding{position}")),
                            )
                            .child(tag(job.summary.clone(), TagKind::Acc, &t))
                            .child(
                                mono(format!("{}%", job.percent))
                                    .flex_1()
                                    .flex()
                                    .justify_end()
                                    .text_color(t.muted),
                            ),
                    )
                    .child(div().mt(px(10.0)).child(progress_bar(
                        job.percent as f32,
                        false,
                        8.0,
                        &t,
                    )))
                    .child(
                        div()
                            .mt(px(10.0))
                            .flex()
                            .flex_wrap()
                            .gap(px(18.0))
                            .text_color(t.muted)
                            .children(stats),
                    )
                    .child(
                        div()
                            .mt(px(6.0))
                            .text_size(px(12.0))
                            .text_color(t.faint)
                            .truncate()
                            .child(job.name.clone()),
                    );
                Some(left)
            }
            None => None,
        };
        let when_done = self.select(
            cx,
            "q-when-done",
            WHEN_DONE.map(|text| format!("When done: {text}")),
            self.queue.when_done,
            false,
            |this, index, _| this.queue.when_done = index,
        );
        let controls = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                button("q-pause", &t, BtnKind::Default, false)
                    .child(icon(
                        if paused || !running { "play" } else { "pause" },
                        13.0,
                        t.text,
                    ))
                    .child(if !running {
                        "Start"
                    } else if paused {
                        "Resume"
                    } else {
                        "Pause"
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_pause(cx))),
            )
            .child(
                button("q-stop", &t, BtnKind::Default, false)
                    .child(icon("stop", 13.0, t.text))
                    .child("Stop")
                    .on_click(cx.listener(|this, _, _, cx| this.stop_queue(cx))),
            )
            .child(div().w(px(200.0)).child(when_done));
        let hero_card = card(&t)
            .p(px(18.0))
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(22.0))
            .child(match hero {
                Some(body) => body,
                None => div()
                    .flex_1()
                    .min_w(px(260.0))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Nothing is encoding"),
                    )
                    .child(div().mt(px(4.0)).text_color(t.muted).child(
                        if self.queue.active_count() > 0 {
                            format!(
                                "{} job(s) waiting. Press Start to run them.",
                                self.queue.active_count()
                            )
                        } else {
                            "Queue a remux or an encode from their pages.".to_owned()
                        },
                    )),
            })
            .child(controls);

        let total = self.queue.jobs.len();
        let rows: Vec<AnyElement> = self
            .queue
            .jobs
            .iter()
            .enumerate()
            .map(|(position, job)| {
                let finished = job.status == JobStatus::Done;
                let cells = vec![
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .font_weight(FontWeight::MEDIUM)
                                .child(one_line(job.name.clone())),
                        )
                        .child(match &job.status {
                            // The reason matters more than the path of a file that is not there.
                            JobStatus::Failed(error) => {
                                div().flex().text_size(px(11.0)).text_color(t.bad).child(
                                    one_line(error.lines().next().unwrap_or_default().to_owned())
                                        .h(px(16.0)),
                                )
                            }
                            _ => div().flex().text_color(t.faint).child(
                                mono_line(job.output_path().display().to_string())
                                    .text_size(px(11.0))
                                    .h(px(16.0)),
                            ),
                        })
                        .into_any_element(),
                    tag(job.kind.label(), TagKind::Plain, &t).into_any_element(),
                    div()
                        .flex()
                        .w_full()
                        .text_color(t.muted)
                        .child(mono_line(job.summary.clone()))
                        .into_any_element(),
                    div()
                        .w_full()
                        .child(progress_bar(
                            if finished { 100.0 } else { job.percent as f32 },
                            finished,
                            6.0,
                            &t,
                        ))
                        .into_any_element(),
                    self.result_cell(job),
                    tag(job.status.label(), status_kind(&job.status), &t).into_any_element(),
                    self.job_menu(cx, job.id, &job.status),
                ];
                body_row(&t, &COLS, cells, position + 1 == total).into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        let table = card(&t)
            .child(header_row(
                &t,
                &COLS,
                &[
                    "Job",
                    "Type",
                    "Settings",
                    "Progress",
                    "Size and time",
                    "Status",
                    "",
                ],
            ))
            .children(rows)
            .when(empty, |this| {
                this.child(
                    div()
                        .py(px(36.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.0))
                        .child(icon("queue", 26.0, t.faint))
                        .child(div().text_color(t.muted).child("The queue is empty")),
                )
            });
        let clear = (self.queue.jobs.iter().any(|job| !job.status.is_active())).then(|| {
            div().flex().justify_end().child(
                button("q-clear", &t, BtnKind::Ghost, true)
                    .child("Clear finished")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.queue.clear_finished();
                        cx.notify();
                    })),
            )
        });
        page_scroll("queue-page")
            .child(hero_card)
            .child(table)
            .children(clear)
            .into_any_element()
    }
}
