//! The pages of the setup window.

use std::sync::LazyLock;

use gpui::{AnyElement, Context, Div, FontWeight, SharedString, div, prelude::*, px, relative};

use crate::engine::{self, Job};
use crate::theme::Theme;
use crate::view::{Page, Setup};
use crate::widgets::{
    BtnKind, button, card, checkbox, dot, field_label, icon, label, mono, progress_bar,
};

const LICENCE: &str = include_str!("../../../LICENSE");
const NOTICES: &str = include_str!("../../../THIRD_PARTY_NOTICES.md");

/// One paragraph of the licence page.
struct Paragraph {
    heading: bool,
    text: SharedString,
}

/// LICENSE and THIRD_PARTY_NOTICES.md with the lines of each paragraph joined.
static LICENCE_TEXT: LazyLock<Vec<Paragraph>> = LazyLock::new(|| {
    let mut list = vec![Paragraph {
        heading: true,
        text: "Kestrel".into(),
    }];
    for document in [LICENCE, NOTICES] {
        let mut lines: Vec<String> = Vec::new();
        let mut open = false;
        for line in document.lines().map(str::trim) {
            if line.is_empty() {
                open = false;
            } else if open && !line.starts_with("- ") && !line.starts_with('#') {
                let last = lines.last_mut().expect("a paragraph is open");
                last.push(' ');
                last.push_str(line);
            } else {
                lines.push(line.to_owned());
                open = !line.starts_with('#');
            }
        }
        list.extend(lines.into_iter().map(|line| {
            Paragraph {
                heading: line.starts_with('#'),
                text: line
                    .trim_start_matches(['#', ' '])
                    .replace(['`', '<', '>'], "")
                    .into(),
            }
        }));
    }
    list
});

/// Version of a bundled tool, from THIRD_PARTY_NOTICES.md.
fn tool_version(tool: &str) -> &'static str {
    NOTICES
        .lines()
        .skip_while(|line| line.strip_prefix("## ") != Some(tool))
        .find_map(|line| line.strip_prefix("- Version: `"))
        .and_then(|version| version.split('`').next())
        .unwrap_or_default()
}

fn size_text(bytes: u64) -> String {
    let megabytes = bytes as f64 / 1e6;
    if megabytes < 1000.0 {
        format!("{megabytes:.0} MB")
    } else {
        format!("{:.0} GB", megabytes / 1000.0)
    }
}

fn heading(title: impl Into<SharedString>, text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(6.0))
        .pb(px(20.0))
        .child(
            div()
                .text_size(px(24.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.into()),
        )
        .child(
            div()
                .text_size(px(14.0))
                .line_height(relative(1.5))
                .text_color(t.muted)
                .child(text.into()),
        )
}

fn column() -> Div {
    div().flex().flex_col().flex_1().min_h_0()
}

impl Setup {
    pub fn render_page(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        match self.page.clone() {
            Page::Welcome => self.welcome(t),
            Page::Licence => self.licence(t, cx),
            Page::Options => self.options(t, cx),
            Page::Maintain => self.maintain(t, cx),
            Page::Working => self.working(t),
            Page::Finished => self.finished(t, cx),
            Page::Stopped(title, text) => {
                Self::result("alert", t.bad, t.bad_soft, title.into(), text, t).into_any_element()
            }
        }
    }

    fn welcome(&self, t: &Theme) -> AnyElement {
        let version = self.info().version;
        let (title, text) = match &self.installed {
            Some(installed) if self.updating() => (
                format!("Update Kestrel to {version}"),
                format!(
                    "Version {} is installed. Setup replaces it and keeps your settings, presets and folder.",
                    installed.version
                ),
            ),
            _ => (
                format!("Install Kestrel {version}"),
                "Remux, transcode and compare video on your own computer.".into(),
            ),
        };
        let feature = |glyph, name: &'static str, text: &'static str| {
            card(t)
                .flex_1()
                .min_w_0()
                .p(px(16.0))
                .gap(px(5.0))
                .child(icon(glyph, 18.0, t.accent))
                .child(
                    div()
                        .pt(px(5.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .line_height(relative(1.45))
                        .text_color(t.muted)
                        .child(text),
                )
        };
        let row = || div().flex().flex_none().gap(px(12.0)).pb(px(12.0));
        let part = |name: &'static str, version: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(dot(t.ok))
                .child(name)
                .child(mono(version).text_color(t.faint))
        };
        column()
            .child(heading(title, text, t))
            .child(
                row()
                    .child(feature(
                        "remux",
                        "Remux without re-encoding",
                        "Change container, tracks, languages and titles in MKV, MP4, MOV and WebM.",
                    ))
                    .child(feature(
                        "transcode",
                        "Transcode",
                        "x264, x265 and SVT-AV1, or the encoder of your graphics card.",
                    )),
            )
            .child(
                row()
                    .child(feature(
                        "metrics",
                        "Aim for quality",
                        "Encode to a VMAF score, or compare files with their source.",
                    ))
                    .child(feature(
                        "queue",
                        "Queue whole folders",
                        "Use your own presets and see size, time and quality of every file.",
                    )),
            )
            .child(
                card(t)
                    .flex_none()
                    .p(px(16.0))
                    .gap(px(10.0))
                    .child(label("Included, nothing else to download", t))
                    .child(
                        div()
                            .flex()
                            .gap(px(28.0))
                            .child(part("FFmpeg", tool_version("FFmpeg")))
                            .child(part("MKVToolNix", tool_version("MKVToolNix"))),
                    ),
            )
            .into_any_element()
    }

    fn licence(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        column()
            .child(heading(
                "Licence",
                "Kestrel is free under the MIT licence. The included tools have licences of their own.",
                t,
            ))
            .child(
                card(t).flex_1().min_h_0().overflow_hidden().child(
                    div()
                        .id("licence-text")
                        .flex()
                        .flex_col()
                        .size_full()
                        .overflow_y_scroll()
                        .p(px(18.0))
                        .gap(px(10.0))
                        .text_size(px(12.5))
                        .line_height(relative(1.55))
                        .text_color(t.muted)
                        .children(LICENCE_TEXT.iter().map(|paragraph| {
                            div()
                                .flex_none()
                                .when(paragraph.heading, |this| {
                                    this.pt(px(4.0))
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text)
                                })
                                .child(paragraph.text.clone())
                        })),
                ),
            )
            .child(
                div().flex().flex_none().pt(px(14.0)).child(checkbox(
                    cx,
                    "accept",
                    self.accepted,
                    Some("I accept the licence terms".into()),
                    t,
                    |this: &mut Self, on, _| this.accepted = on,
                )),
            )
            .into_any_element()
    }

    fn options(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let target = self.target(cx);
        let hint = match &target {
            None => (
                "Enter a full path, such as C:\\Program Files\\Kestrel.".to_owned(),
                t.bad,
            ),
            Some(target) => {
                let space = engine::free_space(target)
                    .map_or(String::new(), |free| format!(", {} free", size_text(free)));
                (
                    format!(
                        "Kestrel goes into {}. It needs {}{space}.",
                        target.display(),
                        size_text(self.info().installed_size)
                    ),
                    t.faint,
                )
            }
        };
        column()
            .child(heading(
                "Folder and shortcuts",
                if self.updating() {
                    "Setup suggests the folder and shortcuts you have now."
                } else {
                    "Kestrel is installed for everyone who uses this computer."
                },
                t,
            ))
            .child(
                card(t)
                    .flex_none()
                    .p(px(18.0))
                    .gap(px(8.0))
                    .child(field_label("Install folder", t))
                    .child(
                        div()
                            .flex()
                            .gap(px(10.0))
                            .child(div().flex_1().min_w_0().child(self.folder.clone()))
                            .child(
                                button("change", t, BtnKind::Default, false)
                                    .h(px(36.0))
                                    .child(icon("folder", 14.0, t.muted))
                                    .child("Change")
                                    .on_click(cx.listener(|this, _, _, cx| this.pick_folder(cx))),
                            ),
                    )
                    .child(div().text_size(px(12.0)).text_color(hint.1).child(hint.0)),
            )
            .child(
                card(t)
                    .flex_none()
                    .mt(px(12.0))
                    .p(px(18.0))
                    .gap(px(6.0))
                    .child(field_label("Shortcuts", t))
                    .child(checkbox(
                        cx,
                        "start-menu",
                        self.start_menu,
                        Some("Start menu".into()),
                        t,
                        |this: &mut Self, on, _| this.start_menu = on,
                    ))
                    .child(checkbox(
                        cx,
                        "desktop",
                        self.desktop,
                        Some("Desktop".into()),
                        t,
                        |this: &mut Self, on, _| this.desktop = on,
                    )),
            )
            .child(self.note_line(t).unwrap_or_else(|| {
                div()
                    .pt(px(16.0))
                    .text_size(px(12.0))
                    .text_color(t.faint)
                    .child("Windows asks for permission in the next step.")
            }))
            .into_any_element()
    }

    fn note_line(&self, t: &Theme) -> Option<Div> {
        self.note.map(|note| {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .pt(px(16.0))
                .text_color(t.warn)
                .child(icon("info", 14.0, t.warn))
                .child(note)
        })
    }

    fn maintain(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let choice = |id: &'static str, glyph, name: &'static str, text: &'static str| {
            let hover = t.line2;
            card(t)
                .id(id)
                .flex_row()
                .flex_none()
                .items_center()
                .gap(px(16.0))
                .p(px(18.0))
                .mb(px(12.0))
                .cursor_pointer()
                .hover(move |s| s.border_color(hover))
                .child(icon(glyph, 20.0, t.accent))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .gap(px(3.0))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                        .child(div().text_size(px(12.0)).text_color(t.muted).child(text)),
                )
                .child(icon("chevron-right", 16.0, t.faint))
        };
        column()
            .child(heading(
                format!("Kestrel {} is installed", self.info().version),
                "Setup can repair it or remove it.",
                t,
            ))
            .child(
                choice(
                    "repair",
                    "refresh",
                    "Repair",
                    "Puts back missing or damaged files and shortcuts.",
                )
                .on_click(cx.listener(|this, _, _, cx| this.start(Job::Repair, cx))),
            )
            .child(
                choice(
                    "remove",
                    "trash",
                    "Remove",
                    "Removes Kestrel and its tools. Your settings and presets are kept.",
                )
                .on_click(cx.listener(|this, _, _, cx| this.start(Job::Remove, cx))),
            )
            .children(self.note_line(t))
            .into_any_element()
    }

    fn working(&self, t: &Theme) -> AnyElement {
        let percent = self.progress.percent();
        let stopping = self.progress.cancelled();
        let version = self.info().version;
        let title = match self.job {
            _ if stopping => "Stopping".to_owned(),
            Job::Install { .. } if self.updating() => format!("Updating to Kestrel {version}"),
            Job::Install { .. } => format!("Installing Kestrel {version}"),
            Job::Repair => "Repairing Kestrel".into(),
            Job::Remove => "Removing Kestrel".into(),
        };
        let step = match self.progress.step() {
            _ if stopping => "Undoing the changes",
            "" => "Waiting for permission from Windows",
            step => step,
        };
        column()
            .justify_center()
            .child(heading(
                title,
                "You can keep using this computer in the meantime.",
                t,
            ))
            .child(progress_bar(percent, false, 8.0, t))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .pt(px(12.0))
                    .text_color(t.muted)
                    .child(step)
                    .child(mono(format!("{percent:.0}%"))),
            )
            .child(div().h(px(40.0)))
            .into_any_element()
    }

    fn finished(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let version = self.info().version;
        let restart = if self.restart {
            " Restart Windows to finish."
        } else {
            ""
        };
        let (title, text, installed) = match &self.job {
            Job::Install { folder, .. } => (
                format!("Kestrel {version} is ready"),
                format!(
                    "It is in {}.",
                    folder.as_deref().unwrap_or("".as_ref()).display()
                ),
                true,
            ),
            Job::Repair => (
                "Kestrel is repaired".into(),
                "All files and shortcuts are back in place.".into(),
                false,
            ),
            Job::Remove => (
                "Kestrel is removed".into(),
                "Your settings and presets are still there, in case you install it again.".into(),
                false,
            ),
        };
        Self::result("check", t.ok, t.ok_soft, title, text + restart, t)
            .when(installed, |this| {
                this.child(checkbox(
                    cx,
                    "open",
                    self.open_kestrel,
                    Some("Open Kestrel now".into()),
                    t,
                    |this: &mut Self, on, _| this.open_kestrel = on,
                ))
            })
            .child(div().h(px(40.0)))
            .into_any_element()
    }

    fn result(
        glyph: &str,
        colour: gpui::Rgba,
        soft: gpui::Rgba,
        title: String,
        text: String,
        t: &Theme,
    ) -> Div {
        column()
            .justify_center()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(52.0))
                    .mb(px(20.0))
                    .rounded_full()
                    .bg(soft)
                    .child(icon(glyph, 24.0, colour)),
            )
            .child(heading(title, text, t))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_versions_come_from_the_notices() {
        for tool in ["FFmpeg", "MKVToolNix"] {
            assert!(tool_version(tool).starts_with(|c: char| c.is_ascii_digit()));
        }
        assert_eq!(tool_version("Nothing"), "");
    }

    #[test]
    fn licence_paragraphs_are_joined() {
        let texts: Vec<&str> = LICENCE_TEXT.iter().map(|p| p.text.as_ref()).collect();
        assert!(
            texts
                .iter()
                .any(|text| text.starts_with("Permission is hereby granted")
                    && text.ends_with("conditions:"))
        );
        assert!(
            texts
                .iter()
                .all(|text| !text.contains('\n') && !text.contains('`'))
        );
        assert!(LICENCE_TEXT.iter().any(|p| p.heading && p.text == "FFmpeg"));
    }
}
