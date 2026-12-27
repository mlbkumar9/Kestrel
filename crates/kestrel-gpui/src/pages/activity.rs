//! Activity: what each job did, and the log with the full command lines.

use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, SharedString, Window, div, prelude::*, px,
};

use super::queue::status_kind;
use crate::app::Kestrel;
use crate::state::activity::Level;
use crate::state::format::{format_clock, format_percent, format_size, format_speed};
use crate::state::job_details::{JobRecord, ScoreRow, score_total};
use crate::widgets::{
    BtnKind, Col, TagKind, body_row, button, card, header_row, icon, label, mono, mono_line, tag,
};

const JOB_COLS: [Col; 7] = [
    Col::fixed(80.0),
    Col::grow(1.0),
    Col::fixed(96.0),
    Col::fixed(150.0),
    Col::fixed(90.0),
    Col::fixed(80.0),
    Col::fixed(100.0),
];

const SCORE_COLS: [Col; 7] = [
    Col::grow(1.0),
    Col::fixed(90.0),
    Col::fixed(90.0),
    Col::fixed(80.0),
    Col::fixed(70.0),
    Col::fixed(70.0),
    Col::fixed(70.0),
];

/// Most of the page's height the job list or the details may take from the log.
const TOP_HEIGHT: f32 = 330.0;

impl Kestrel {
    pub fn render_activity(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme();
        // Newest first, as that is the job one usually comes to look at.
        let ids: Vec<u64> = self
            .activity
            .records
            .iter()
            .rev()
            .map(|job| job.id)
            .collect();
        let mut names = vec!["All jobs".to_owned()];
        names.extend(self.activity.records.iter().rev().map(JobRecord::label));
        let selected = self
            .activity
            .filter
            .and_then(|filter| ids.iter().position(|id| *id == filter))
            .map_or(0, |position| position + 1);
        let filter = self.select(
            cx,
            "act-filter",
            names,
            selected,
            false,
            move |this, index, _| {
                this.activity.filter = index.checked_sub(1).and_then(|i| ids.get(i).copied());
            },
        );
        let scored = self
            .activity
            .records
            .iter()
            .any(|job| job.score().is_some());
        let view = (scored && self.activity.filter.is_none()).then(|| {
            let shown = usize::from(self.activity.show_quality);
            self.seg(
                cx,
                "act-view",
                &["Jobs", "Quality"],
                shown,
                |this, index| {
                    this.activity.show_quality = index == 1;
                },
            )
        });
        let text = self.activity.as_text();
        let export_text = text.clone();
        let toolbar = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().w(px(420.0)).child(filter))
            .children(view)
            .child(
                div()
                    .flex_1()
                    .flex()
                    .justify_end()
                    .flex()
                    .gap(px(6.0))
                    .child(
                        button("act-copy", &t, BtnKind::Default, true)
                            .child(icon("copy", 12.0, t.text))
                            .child("Copy")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                                this.toast("Log copied", TagKind::Ok, cx);
                            })),
                    )
                    .child(
                        button("act-export", &t, BtnKind::Default, true)
                            .child(icon("download", 12.0, t.text))
                            .child("Export...")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.export_text(
                                    "Export log",
                                    "kestrel-activity.log".to_owned(),
                                    export_text.clone(),
                                    cx,
                                );
                            })),
                    )
                    .child(
                        button("act-clear", &t, BtnKind::Ghost, true)
                            .child("Clear")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.activity.clear();
                                cx.notify();
                            })),
                    ),
            );
        let lines = self.activity.visible();
        let empty = lines.is_empty();
        let rows: Vec<AnyElement> = lines
            .into_iter()
            .map(|line| {
                let colour = match line.level {
                    Level::Info => t.info,
                    Level::Cmd => t.accent_text,
                    Level::Done => t.ok,
                    Level::Warn => t.warn,
                    Level::Error => t.bad,
                };
                div()
                    .flex()
                    .items_start()
                    .gap(px(14.0))
                    .py(px(2.0))
                    .font_family(crate::widgets::MONO)
                    .text_size(px(12.0))
                    .child(
                        div()
                            .flex_none()
                            .text_color(t.faint)
                            .child(line.time.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(48.0))
                            .text_color(colour)
                            .child(line.level.label().trim_end().to_owned()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(t.text)
                            .child(self.activity.line_text(line)),
                    )
                    .into_any_element()
            })
            .collect();
        let log = card(&t)
            .id("activity-log")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(14.0))
            .px(px(16.0))
            .children(rows)
            .when(empty, |this| {
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .size_full()
                        .child(icon("activity", 26.0, t.faint))
                        .child(
                            div()
                                .text_color(t.faint)
                                .child("Nothing has run yet. Commands and results appear here."),
                        ),
                )
            });
        let top = match self.activity.shown_job() {
            Some(record) => Some(self.job_details(record)),
            None if self.activity.records.is_empty() => None,
            None if scored && self.activity.show_quality => Some(self.score_list(cx)),
            None => Some(self.job_list(cx)),
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .px(px(24.0))
            .py(px(22.0))
            .gap(px(12.0))
            .child(toolbar)
            .children(top)
            .child(log)
            .into_any_element()
    }

    /// Every job with its result, newest first. A click shows one job.
    fn job_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme();
        let total = self.activity.records.len();
        let rows = self
            .activity
            .records
            .iter()
            .rev()
            .enumerate()
            .map(|(position, record)| {
                let report = record.report.as_ref();
                let size = report.and_then(|report| {
                    let size = format_size(report.output_bytes?);
                    Some(match report.size_ratio() {
                        Some(ratio) => format!("{size} - {}", format_percent(ratio)),
                        None => size,
                    })
                });
                let time = report.map(|report| format_clock(report.elapsed_seconds));
                let speed = report.and_then(|report| report.average_speed.map(format_speed));
                let figure = |text: Option<String>| {
                    mono(text.unwrap_or_else(|| "-".to_owned()))
                        .whitespace_nowrap()
                        .into_any_element()
                };
                let cells = vec![
                    mono(record.started.clone())
                        .text_color(t.faint)
                        .into_any_element(),
                    div()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(record.name.clone())
                        .into_any_element(),
                    tag(record.kind.label(), TagKind::Plain, &t).into_any_element(),
                    figure(size),
                    figure(time),
                    figure(speed),
                    tag(record.status.label(), status_kind(&record.status), &t).into_any_element(),
                ];
                let id = record.id;
                body_row(&t, &JOB_COLS, cells, position + 1 == total)
                    .id(SharedString::from(format!("act-job-{id}")))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.activity.filter = Some(id);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        card(&t)
            .flex_none()
            .max_h(px(TOP_HEIGHT))
            .child(
                header_row(
                    &t,
                    &JOB_COLS,
                    &[
                        "Started",
                        "Job",
                        "Type",
                        "Size (of original)",
                        "Time",
                        "Speed",
                        "Status",
                    ],
                )
                .flex_none(),
            )
            .child(
                div()
                    .id("act-jobs")
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }

    /// The VMAF of every scored encode, in the order they ran. A click shows one job.
    fn score_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme();
        let rows = self
            .activity
            .records
            .iter()
            .filter_map(|record| {
                let row = record.score()?;
                let cells = row
                    .cells()
                    .into_iter()
                    .enumerate()
                    .map(|(column, text)| match column {
                        0 => div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(text.to_owned())
                            .into_any_element(),
                        _ => mono(text.to_owned()).whitespace_nowrap().into_any_element(),
                    })
                    .collect();
                let id = record.id;
                Some(
                    body_row(&t, &SCORE_COLS, cells, false)
                        .id(SharedString::from(format!("act-score-{id}")))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.activity.filter = Some(id);
                            cx.notify();
                        }))
                        .into_any_element(),
                )
            })
            .collect::<Vec<_>>();
        card(&t)
            .flex_none()
            .max_h(px(TOP_HEIGHT))
            .child(header_row(&t, &SCORE_COLS, &ScoreRow::HEADINGS).flex_none())
            .child(
                div()
                    .id("act-scores")
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows),
            )
            .child(
                mono(score_total(&self.activity.records))
                    .flex_none()
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_size(px(12.0))
                    .text_color(t.muted),
            )
            .into_any_element()
    }

    /// One job in full: headline figures, both files side by side and the remaining facts.
    fn job_details(&self, record: &JobRecord) -> AnyElement {
        let t = self.theme();
        let headline = record.headline().into_iter().map(|(name, value, context)| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .flex_1()
                .min_w(px(130.0))
                .child(label(name, &t))
                .child(
                    div()
                        .text_size(px(20.0))
                        .font(crate::widgets::tabular_font(FontWeight::SEMIBOLD))
                        .child(value),
                )
                .child(mono(context).text_size(px(11.0)).text_color(t.faint))
        });
        let line = |name: &'static str, cells: Vec<AnyElement>| {
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .h(px(22.0))
                .text_size(px(12.0))
                .child(
                    div()
                        .flex_none()
                        .w(px(84.0))
                        .text_color(t.muted)
                        .child(name),
                )
                .children(cells)
        };
        let comparisons = record.comparisons();
        let compared = (!comparisons.is_empty()).then(|| {
            let heading = |text: &'static str| {
                div()
                    .flex_1()
                    .min_w_0()
                    .child(label(text, &t))
                    .into_any_element()
            };
            div()
                .flex()
                .flex_col()
                .child(line("", vec![heading("Source"), heading("Output")]))
                .children(comparisons.into_iter().map(|row| {
                    line(
                        row.label,
                        vec![
                            mono_line(row.source).text_color(t.muted).into_any_element(),
                            mono_line(row.output).into_any_element(),
                        ],
                    )
                }))
        });
        let facts = div()
            .flex()
            .flex_col()
            .children(record.facts().into_iter().map(|(name, value)| {
                let bad = name == "Error";
                // Errors can take several lines; everything else is a single one.
                if bad {
                    line(name, Vec::new())
                        .h_auto()
                        .items_start()
                        .child(div().flex_1().min_w_0().text_color(t.bad).child(value))
                } else {
                    line(name, vec![mono_line(value).into_any_element()])
                }
            }));
        card(&t)
            .id("act-details")
            .flex_none()
            .max_h(px(TOP_HEIGHT + 110.0))
            .overflow_y_scroll()
            .p(px(16.0))
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(record.name.clone()),
                    )
                    .child(tag(record.kind.label(), TagKind::Plain, &t))
                    .child(tag(record.status.label(), status_kind(&record.status), &t)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_wrap()
                    .gap(px(16.0))
                    .children(headline),
            )
            .children(compared.map(|table| table.flex_none()))
            .child(facts.flex_none())
            .into_any_element()
    }
}
