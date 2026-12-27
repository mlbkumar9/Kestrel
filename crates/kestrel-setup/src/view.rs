//! The setup window: its state, the frame around the pages and what the buttons do.

use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, FocusHandle, FontWeight, KeyDownEvent, Window, WindowControlArea,
    div, prelude::*, px, relative,
};

use crate::engine::{self, Installed, Job, Outcome, Progress, Situation};
use crate::package::{Info, Package};
use crate::theme::{Theme, hex};
use crate::widgets::input::{TextEvent, TextInput};
use crate::widgets::overlay::{overlay_panel, scrim};
use crate::widgets::{BtnKind, TagKind, button, icon, tag};
use crate::{LOGO, LOGO_SIZE};

pub const WIDTH: f32 = 900.0;
pub const HEIGHT: f32 = 600.0;
const RAIL: f32 = 248.0;
const CAPTION: f32 = 44.0;
const FOOTER: f32 = 68.0;
const TICK: Duration = Duration::from_millis(60);

#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Welcome,
    Licence,
    Options,
    /// Repair or remove, when this very package is installed.
    Maintain,
    Working,
    Finished,
    /// Nothing can be done, or the job failed: a title and an explanation.
    Stopped(&'static str, String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Dialog {
    /// Asks before the running job is undone.
    Stop,
    /// Kestrel must be closed before its files can be replaced.
    CloseKestrel,
}

pub struct Setup {
    pub package: Option<Package>,
    pub installed: Option<Installed>,
    pub situation: Situation,
    pub page: Page,
    pub dialog: Option<Dialog>,
    pub accepted: bool,
    pub folder: Entity<TextInput>,
    pub start_menu: bool,
    pub desktop: bool,
    pub open_kestrel: bool,
    pub job: Job,
    pub progress: Progress,
    pub restart: bool,
    /// Shown on the options page after the administrator question was declined.
    pub note: Option<&'static str>,
    focus: FocusHandle,
}

impl Setup {
    pub fn new(package: Option<Package>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_global(Theme::dark());
        let installed = engine::find_installed();
        let situation = package.as_ref().map_or(Situation::New, |package| {
            engine::situation(
                installed.as_ref(),
                &package.info.version,
                &package.info.product_code,
            )
        });
        let start = installed
            .as_ref()
            .and_then(|installed| installed.folder.clone())
            .unwrap_or_else(engine::default_folder);
        let folder = cx.new(|cx| {
            let mut input = TextInput::new(cx);
            input.height = 36.0;
            input.set_text(&start.to_string_lossy(), cx);
            input
        });
        cx.subscribe(&folder, |this, _, event, cx| match event {
            TextEvent::Changed => cx.notify(),
            TextEvent::Submit => this.primary(cx),
        })
        .detach();
        let page = match (&package, situation) {
            (None, _) => Page::Stopped(
                "This download is not complete",
                "The setup file is damaged or was cut short. Download it again from the Kestrel page on GitHub.".into(),
            ),
            (_, Situation::Newer) => Page::Stopped(
                "A newer Kestrel is installed",
                "This setup file is older than the Kestrel on this computer. Nothing was changed. To go back to an older version, remove Kestrel in Windows Settings first.".into(),
            ),
            (_, Situation::Same) => Page::Maintain,
            _ => Page::Welcome,
        };
        let focus = cx.focus_handle();
        window.focus(&focus);
        let handle = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            handle
                .update(cx, |this, cx| this.may_close(cx))
                .unwrap_or(true)
        });
        let mut this = Self {
            start_menu: installed.as_ref().is_none_or(|found| found.start_menu),
            desktop: installed.as_ref().is_some_and(|found| found.desktop),
            package,
            installed,
            situation,
            page,
            dialog: None,
            accepted: false,
            folder,
            open_kestrel: true,
            job: Job::Repair,
            progress: Progress::default(),
            restart: false,
            note: None,
            focus,
        };
        this.show_sample();
        this
    }

    /// `KESTREL_SETUP_PAGE` opens a page directly, to look at it without Windows Installer.
    #[cfg(not(windows))]
    fn show_sample(&mut self) {
        let page = std::env::var("KESTREL_SETUP_PAGE").unwrap_or_default();
        self.page = match page.as_str() {
            "licence" => Page::Licence,
            "options" => Page::Options,
            "working" | "stop" => {
                self.job = self.install_job().unwrap_or(Job::Repair);
                self.progress.raise(0.62);
                self.progress.set_step("Copying files");
                self.dialog = (page == "stop").then_some(Dialog::Stop);
                Page::Working
            }
            "finished" => {
                self.job = self.install_job_with(engine::default_folder());
                Page::Finished
            }
            "failed" => Page::Stopped(
                "Kestrel was not installed",
                "There is not enough disk space.".into(),
            ),
            _ => return,
        };
    }

    #[cfg(windows)]
    fn show_sample(&mut self) {}

    pub fn info(&self) -> Info {
        self.package
            .as_ref()
            .map(|package| package.info.clone())
            .unwrap_or_default()
    }

    pub fn updating(&self) -> bool {
        self.situation == Situation::Update
    }

    /// The folder Kestrel will go into, or `None` while the text is not a usable path.
    pub fn target(&self, cx: &gpui::App) -> Option<PathBuf> {
        let current = self
            .installed
            .as_ref()
            .and_then(|found| found.folder.as_deref());
        engine::target_folder(self.folder.read(cx).text(), current)
    }

    fn install_job_with(&self, folder: PathBuf) -> Job {
        Job::Install {
            folder: Some(folder),
            shortcuts: Some((self.start_menu, self.desktop)),
        }
    }

    #[cfg(not(windows))]
    fn install_job(&self) -> Option<Job> {
        Some(self.install_job_with(engine::default_folder()))
    }

    /// Text of the main button, and whether it can be pressed.
    fn primary_button(&self, cx: &gpui::App) -> Option<(&'static str, bool)> {
        match self.page {
            Page::Welcome => Some(("Next", true)),
            Page::Licence => Some(("Next", self.accepted)),
            Page::Options => Some((
                if self.updating() { "Update" } else { "Install" },
                self.target(cx).is_some(),
            )),
            Page::Finished => Some(("Finish", true)),
            Page::Stopped(..) => Some(("Close", true)),
            Page::Maintain | Page::Working => None,
        }
    }

    pub fn primary(&mut self, cx: &mut Context<Self>) {
        if self.dialog.is_some() || !self.primary_button(cx).is_some_and(|(_, on)| on) {
            return;
        }
        match self.page {
            Page::Welcome => self.page = Page::Licence,
            Page::Licence => self.page = Page::Options,
            Page::Options => {
                if let Some(folder) = self.target(cx) {
                    self.start(self.install_job_with(folder), cx);
                }
            }
            Page::Finished => {
                if let (true, Job::Install { folder, .. }) = (self.open_kestrel, &self.job)
                    && let Some(folder) = folder
                    && let Err(error) =
                        std::process::Command::new(folder.join("Kestrel.exe")).spawn()
                {
                    eprintln!("Could not open Kestrel: {error}");
                }
                cx.quit();
            }
            Page::Stopped(..) => cx.quit(),
            Page::Maintain | Page::Working => {}
        }
        cx.notify();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.page = match self.page {
            Page::Licence => Page::Welcome,
            Page::Options => Page::Licence,
            _ => return,
        };
        cx.notify();
    }

    /// Whether the window may close now. A running job is only stopped after a question.
    fn may_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.page != Page::Working {
            return true;
        }
        self.dialog = Some(Dialog::Stop);
        cx.notify();
        false
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.dialog.take().is_some() {
            cx.notify();
        } else if self.may_close(cx) {
            cx.quit();
        }
    }

    /// Runs `job` on a thread of its own and follows its progress.
    pub fn start(&mut self, job: Job, cx: &mut Context<Self>) {
        self.job = job;
        self.note = None;
        if engine::kestrel_is_open() {
            self.dialog = Some(Dialog::CloseKestrel);
            cx.notify();
            return;
        }
        let Some(package) = self.package.clone() else {
            return;
        };
        self.dialog = None;
        self.progress = Progress::default();
        let back = std::mem::replace(&mut self.page, Page::Working);
        let (sender, receiver) = std::sync::mpsc::channel();
        let (job, progress) = (self.job.clone(), self.progress.clone());
        std::thread::spawn(move || {
            let _ = sender.send(engine::run(&package, &job, &progress));
        });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let outcome = match receiver.try_recv() {
                    Ok(outcome) => Some(outcome),
                    Err(std::sync::mpsc::TryRecvError::Empty) => None,
                    Err(_) => Some(Outcome::Failed {
                        reason: "Setup stopped unexpectedly.".into(),
                        code: engine::EXIT_FAILED,
                    }),
                };
                let ended = outcome.is_some();
                let updated = this.update(cx, |this, cx| {
                    if let Some(outcome) = outcome {
                        this.finish(outcome, back.clone());
                    }
                    cx.notify();
                });
                if ended || updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn finish(&mut self, outcome: Outcome, back: Page) {
        self.dialog = None;
        self.page = match outcome {
            Outcome::Done { restart } => {
                self.restart = restart;
                Page::Finished
            }
            Outcome::Cancelled => {
                self.note = Some("Stopped. Nothing on this computer was changed.");
                back
            }
            Outcome::Failed { reason, .. } => Page::Stopped(
                match self.job {
                    Job::Install { .. } if self.updating() => "Kestrel was not updated",
                    Job::Install { .. } => "Kestrel was not installed",
                    Job::Repair => "Kestrel was not repaired",
                    Job::Remove => "Kestrel was not removed",
                },
                reason,
            ),
        };
    }

    /// Opens the folder picker. The answer goes into the text box.
    pub fn pick_folder(&mut self, cx: &mut Context<Self>) {
        let picked = rfd::AsyncFileDialog::new()
            .set_title("Choose where to install Kestrel")
            .pick_folder();
        cx.spawn(async move |this, cx| {
            let Some(folder) = picked.await else { return };
            let _ = this.update(cx, |this, cx| {
                let path = folder.path().to_string_lossy().into_owned();
                this.folder
                    .update(cx, |input, cx| input.set_text(&path, cx));
                if let Some(target) = this.target(cx) {
                    let path = target.to_string_lossy().into_owned();
                    this.folder
                        .update(cx, |input, cx| input.set_text(&path, cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "enter" => self.primary(cx),
            "escape" => self.cancel(cx),
            _ => {}
        }
    }

    /// The window title names the page, for screen readers and for the installer test.
    fn title(&self) -> &'static str {
        match (self.dialog, &self.page) {
            (Some(Dialog::Stop), _) => "Kestrel Setup: stop?",
            (Some(Dialog::CloseKestrel), _) => "Kestrel Setup: close Kestrel",
            (_, Page::Welcome) => "Kestrel Setup: welcome",
            (_, Page::Licence) => "Kestrel Setup: licence",
            (_, Page::Options) => "Kestrel Setup: folder and shortcuts",
            (_, Page::Maintain) => "Kestrel Setup: repair or remove",
            (_, Page::Working) => "Kestrel Setup: working",
            (_, Page::Finished) => "Kestrel Setup: finished",
            (_, Page::Stopped(..)) => "Kestrel Setup: stopped",
        }
    }

    fn rail(&self, t: &Theme) -> AnyElement {
        let steps: &[(&str, &[Page])] = &[
            ("Welcome", &[Page::Welcome]),
            ("Licence", &[Page::Licence]),
            ("Folder and shortcuts", &[Page::Options]),
            (
                if self.updating() { "Update" } else { "Install" },
                &[Page::Working, Page::Finished],
            ),
        ];
        let current = steps
            .iter()
            .position(|(_, pages)| pages.contains(&self.page))
            .filter(|_| matches!(self.situation, Situation::New | Situation::Update));
        let ended = self.page == Page::Finished;
        let steps = current.map(|current| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .children(steps.iter().enumerate().map(|(index, (name, _))| {
                    let done = index < current || ended;
                    let now = index == current && !ended;
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .h(px(38.0))
                        .px(px(12.0))
                        .rounded(px(9.0))
                        .border_1()
                        .border_color(if now {
                            t.line
                        } else {
                            gpui::transparent_black().into()
                        })
                        .when(now, |row| row.bg(t.raised))
                        .text_color(if now { t.text } else { t.muted })
                        .font_weight(FontWeight::MEDIUM)
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(px(20.0))
                                .rounded_full()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .map(|circle| {
                                    if done {
                                        circle.bg(t.ok_soft).child(icon("check", 11.0, t.ok))
                                    } else if now {
                                        circle
                                            .bg(t.accent)
                                            .text_color(t.on_accent)
                                            .child((index + 1).to_string())
                                    } else {
                                        circle
                                            .border_1()
                                            .border_color(t.line2)
                                            .text_color(t.faint)
                                            .child((index + 1).to_string())
                                    }
                                }),
                        )
                        .child(*name)
                }))
        });
        let version = self.info().version;
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(RAIL))
            .h_full()
            .p(px(20.0))
            .bg(t.panel)
            .border_r_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .px(px(12.0))
                    .pt(px(16.0))
                    .pb(px(32.0))
                    .child(
                        gpui::img(gpui::ImageSource::Resource(gpui::Resource::Embedded(
                            LOGO.into(),
                        )))
                        .size(px(LOGO_SIZE)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .text_size(px(22.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Kestrel"),
                            )
                            .when(!version.is_empty(), |row| {
                                row.child(tag(version, TagKind::Plain, t))
                            }),
                    ),
            )
            .children(steps)
            .child(div().flex_1())
            .child(
                div()
                    .px(px(12.0))
                    .text_size(px(12.0))
                    .text_color(t.faint)
                    .child("Free and open source"),
            )
            .into_any_element()
    }

    /// Drag area, minimise and close. Windows acts on the areas itself, other systems on clicks.
    fn caption(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let control = |id: &'static str, area, glyph, hover_bg, hover_fg| {
            div()
                .id(id)
                .window_control_area(area)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(46.0))
                .h_full()
                .group(id)
                .hover(move |s| s.bg(hover_bg))
                .child(
                    gpui::svg()
                        .path(glyph)
                        .size(px(10.0))
                        .flex_none()
                        .text_color(t.muted)
                        .group_hover(id, move |s| s.text_color(hover_fg)),
                )
        };
        let minimise = control(
            "minimise",
            WindowControlArea::Min,
            "icons/win-min.svg",
            t.hover,
            t.text,
        );
        let close = control(
            "close",
            WindowControlArea::Close,
            "icons/win-close.svg",
            hex(0xE81123),
            hex(0xFFFFFF),
        );
        let (minimise, close) = if cfg!(windows) {
            (minimise, close)
        } else {
            (
                minimise.on_click(|_, window, _| window.minimize_window()),
                close.on_click(cx.listener(|this, _, _, cx| {
                    if this.may_close(cx) {
                        cx.quit();
                    }
                })),
            )
        };
        div()
            .flex()
            .flex_none()
            .h(px(CAPTION))
            .child(
                div()
                    .id("drag")
                    .window_control_area(WindowControlArea::Drag)
                    .flex_1()
                    .h_full(),
            )
            .child(minimise)
            .child(close)
            .into_any_element()
    }

    fn footer(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let wide = |button: gpui::Stateful<gpui::Div>| button.h(px(36.0)).min_w(px(96.0));
        let can_go_back = matches!(self.page, Page::Licence | Page::Options);
        let can_cancel = !matches!(self.page, Page::Finished | Page::Stopped(..));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.0))
            .h(px(FOOTER))
            .px(px(32.0))
            .border_t_1()
            .border_color(t.line)
            .when(can_cancel, |row| {
                row.child(
                    button("cancel", t, BtnKind::Ghost, false)
                        .h(px(36.0))
                        // Lines the text up with the page above.
                        .ml(px(-13.0))
                        .child("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                )
            })
            .child(div().flex_1())
            .when(can_go_back, |row| {
                row.child(
                    wide(button("back", t, BtnKind::Default, false))
                        .child("Back")
                        .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
                )
            })
            .children(self.primary_button(cx).map(|(text, on)| {
                wide(button("primary", t, BtnKind::Primary, false))
                    .child(text)
                    .when(!on, |button| button.opacity(0.4).cursor_default())
                    .on_click(cx.listener(|this, _, _, cx| this.primary(cx)))
            }))
            .into_any_element()
    }

    fn dialog(&self, dialog: Dialog, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (title, text, keep, go) = match dialog {
            Dialog::Stop => (
                "Stop now?",
                if self.updating() {
                    "Setup puts the earlier version back, as it was."
                } else {
                    "Setup undoes what it has done so far."
                },
                "Keep going",
                "Stop",
            ),
            Dialog::CloseKestrel => (
                "Kestrel is open",
                "Let its queue finish or stop it, close Kestrel, then continue.",
                "Back",
                "Continue",
            ),
        };
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .child(scrim(t))
            .child(
                overlay_panel(t)
                    .w(px(400.0))
                    .p(px(24.0))
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(16.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_color(t.muted)
                            .line_height(relative(1.5))
                            .child(text),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(10.0))
                            .pt(px(14.0))
                            .child(
                                button("dialog-keep", t, BtnKind::Default, false)
                                    .child(keep)
                                    .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                            )
                            .child(
                                button("dialog-go", t, BtnKind::Primary, false)
                                    .child(go)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.dialog = None;
                                        match dialog {
                                            Dialog::Stop => this.progress.cancel(),
                                            Dialog::CloseKestrel => {
                                                this.start(this.job.clone(), cx);
                                            }
                                        }
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Setup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::dark();
        window.set_window_title(self.title());
        let page = self.render_page(&t, cx);
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .relative()
            .flex()
            .size_full()
            .bg(t.bg)
            .text_color(t.text)
            .text_size(px(13.0))
            .font_family(crate::widgets::UI)
            .child(self.rail(&t))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.caption(&t, cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .px(px(32.0))
                            .pb(px(20.0))
                            .child(page),
                    )
                    .child(self.footer(&t, cx)),
            )
            .children(self.dialog.map(|dialog| self.dialog(dialog, &t, cx)))
    }
}
