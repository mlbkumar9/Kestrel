//! Root view: application state, background work plumbing and the window layout.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, ExternalPaths, FocusHandle, Focusable, MouseButton, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use kestrel_core::encoders::EncoderSet;
use kestrel_core::legacy::LegacyInstall;
use kestrel_core::presets::{self, Preset};
use kestrel_core::tools::Toolchain;
use kestrel_core::worker::{WorkerControl, WorkerEvent};

use crate::actions::{
    AddFiles, AddToQueue, Dismiss, GoActivity, GoBack, GoForward, GoLibrary, GoMetrics, GoQueue,
    GoRemux, GoTranscode, OpenPalette, ToggleSidebar,
};
use crate::palette::PaletteState;
use crate::state::activity::{ActivityLog, Level};
use crate::state::library::Library;
use crate::state::metrics::MetricsState;
use crate::state::nav::NavHistory;
use crate::state::persist::{Persistence, RemuxPrefs, Restored, View};
use crate::state::queue::{QueueState, QueueSummary};
use crate::state::remux::RemuxState;
use crate::state::storage::SettingsPaths;
use crate::state::transcode::{Tab, TranscodeForm};
use crate::state::{AppSettings, Page};
use crate::theme::{Appearance, Theme};
use crate::widgets::TagKind;
use crate::widgets::input::TextInput;

mod command_preview;
mod debug;
mod events;
mod outputs;
mod pickers;
mod queue_control;
mod sources;

pub use debug::DebugOptions;
pub use events::UiEvent;
pub use pickers::Pick;
pub use queue_control::JobAction;

/// Below this window width the sidebar folds to icons, so the page keeps its room.
const NARROW_WINDOW: f32 = 1340.0;

pub struct Toast {
    pub id: u64,
    pub text: String,
    pub kind: TagKind,
}

pub struct SaveDialog {
    pub input: Entity<TextInput>,
}

pub struct Kestrel {
    pub focus: FocusHandle,
    pub page: Page,
    pub appearance: Appearance,
    pub system_light: bool,
    /// The user's choice for the sidebar in windows with room for it.
    collapsed: bool,
    /// The window is too narrow for the sidebar beside a page, see [`NARROW_WINDOW`].
    pub narrow: bool,
    /// The user opened the sidebar in a narrow window. Forgotten once the window is wider.
    narrow_open: bool,
    pub nav: NavHistory,
    /// Result of the last finished queue run and when it ended, for the top bar pill.
    pub queue_done: Option<(std::time::Instant, QueueSummary)>,
    pub tools: Toolchain,
    /// The tools are still being looked for; until then none counts as missing.
    pub detecting_tools: bool,
    /// Sources to read once the tools are known.
    waiting_for_tools: Vec<PathBuf>,
    /// A Metrics run was asked for before the tools were known.
    pub metrics_after_detection: bool,
    pub encoders: Option<EncoderSet>,
    /// Why the last encoder detection failed, shown in Settings and on jobs that need an encoder.
    pub encoder_error: Option<String>,
    pub presets: Vec<Preset>,
    pub library: Library,
    pub remux: RemuxState,
    /// Library index of the file shown in the Remux tracks table.
    pub remux_file: usize,
    pub form: TranscodeForm,
    pub tab: Tab,
    pub show_command: bool,
    pub measured: Option<u64>,
    pub preview: crate::state::preview::PreviewState,
    pub metrics: MetricsState,
    pub queue: QueueState,
    pub activity: ActivityLog,
    pub settings: AppSettings,
    pub palette: Option<PaletteState>,
    pub save_dialog: Option<SaveDialog>,
    pub preset_menu: Option<crate::preset_ui::PresetMenu>,
    pub preset_dialog: Option<crate::preset_ui::PresetDialog>,
    pub open_menu: Option<SharedString>,
    pub inputs: HashMap<SharedString, Entity<TextInput>>,
    pub toasts: Vec<Toast>,
    pub legacy: Option<LegacyInstall>,
    pub legacy_dismissed: bool,
    legacy_removing: bool,
    /// A queue start was requested while encoder detection was still running.
    start_after_detection: bool,
    /// The window asks whether to stop the running queue before it closes.
    pub close_dialog: bool,
    closing: bool,
    debug_queue: u8,
    debug_edit: bool,
    pub control: WorkerControl,
    ui_tx: mpsc::Sender<UiEvent>,
    ui_rx: mpsc::Receiver<UiEvent>,
    worker_rx: Option<mpsc::Receiver<WorkerEvent>>,
    pub inflight: usize,
    polling: bool,
    next_toast: u64,
    pub next_preset: u32,
    persist: Persistence,
    /// A debounced settings write is already scheduled.
    persist_scheduled: bool,
    _appearance_subscription: Option<Subscription>,
    _quit_subscription: Option<Subscription>,
}

/// How long after a change the settings file is written; changes within it share one write.
const SETTINGS_SAVE_DELAY: Duration = Duration::from_millis(600);

impl Kestrel {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        paths: Vec<PathBuf>,
        debug: DebugOptions,
        control: WorkerControl,
    ) -> Self {
        let (ui_tx, ui_rx) = mpsc::channel();
        let system_light = is_light(window.appearance());
        let (mut persist, loaded, load_error) = Persistence::open(SettingsPaths::discover());
        if debug.active() {
            persist.set_read_only();
        }
        let appearance = debug.appearance.unwrap_or_default();
        let subscription = cx.observe_window_appearance(window, |this, window, cx| {
            this.system_light = is_light(window.appearance());
            this.apply_theme(cx);
            cx.notify();
        });
        let mut app = Self {
            focus: cx.focus_handle(),
            page: debug.page.unwrap_or_default(),
            appearance,
            system_light,
            collapsed: false,
            narrow: false,
            narrow_open: false,
            nav: NavHistory::new(debug.page.unwrap_or_default()),
            queue_done: None,
            tools: Toolchain::default(),
            detecting_tools: true,
            waiting_for_tools: Vec::new(),
            metrics_after_detection: false,
            encoders: None,
            encoder_error: None,
            presets: presets::builtins(&EncoderSet::default()),
            library: Library::default(),
            remux: RemuxState::default(),
            remux_file: 0,
            form: TranscodeForm::default(),
            tab: debug.tab.unwrap_or(Tab::Video),
            show_command: false,
            measured: None,
            preview: crate::state::preview::PreviewState::default(),
            metrics: MetricsState::default(),
            queue: QueueState::default(),
            activity: ActivityLog::default(),
            settings: AppSettings::default(),
            palette: None,
            save_dialog: None,
            preset_menu: None,
            preset_dialog: None,
            open_menu: None,
            inputs: HashMap::new(),
            toasts: Vec::new(),
            legacy: None,
            legacy_dismissed: false,
            legacy_removing: false,
            start_after_detection: false,
            close_dialog: false,
            closing: false,
            debug_queue: debug.queue,
            debug_edit: debug.edit,
            control,
            ui_tx,
            ui_rx,
            worker_rx: None,
            inflight: 0,
            polling: false,
            next_toast: 0,
            next_preset: 0,
            persist,
            persist_scheduled: false,
            _appearance_subscription: Some(subscription),
            _quit_subscription: None,
        };
        app._quit_subscription = Some(cx.on_app_quit(|this, cx| {
            this.shut_down(cx);
            async {}
        }));
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            this.update(cx, |this, cx| this.may_close(cx))
                .unwrap_or(true)
        });
        match load_error {
            Some(message) => {
                eprintln!("{message}");
                app.activity.push(Level::Warn, message.clone(), None);
                app.toast(message, TagKind::Warn, cx);
            }
            None => {
                app.apply_restored(loaded.restore(), debug.appearance.is_some());
                if let Some(path) = app.persist.path() {
                    let line = format!("Settings file: {}", path.display());
                    app.activity.push(Level::Info, line, None);
                }
            }
        }
        app.apply_theme(cx);
        app.detect_tools(cx);
        app.detect_legacy();
        if !paths.is_empty() {
            app.add_paths(paths, cx);
        }
        if let Some((reference, encodes)) = debug.metrics {
            app.metrics.set_reference(reference);
            app.metrics.add_distorted(encodes);
            app.metrics_after_detection = debug.metrics_run;
        }
        if debug.palette {
            app.open_palette(window, cx);
        }
        window.focus(&app.focus);
        app
    }

    /// Puts the loaded settings into the view. A debug theme switch wins over the stored one.
    fn apply_restored(&mut self, restored: Restored, keep_appearance: bool) {
        let stored = restored.appearance.as_deref().and_then(|label| {
            Appearance::ALL
                .into_iter()
                .find(|appearance| appearance.label() == label)
        });
        if let (false, Some(appearance)) = (keep_appearance, stored) {
            self.appearance = appearance;
        }
        if let Some(app) = restored.app {
            self.settings = app;
            self.settings.apply_priority();
        }
        if let Some(remux) = restored.remux {
            remux.apply(&mut self.remux);
        }
        if let Some(metrics) = restored.metrics {
            self.metrics.prefs = metrics.sanitized();
        }
        if let Some((name, settings)) = restored.form {
            self.form.apply_job_settings(&name, &settings);
        }
        self.next_preset = restored
            .presets
            .iter()
            .filter_map(|preset| preset.id.strip_prefix("user-")?.parse().ok())
            .max()
            .unwrap_or(0);
        self.presets.extend(restored.presets);
        self.legacy_dismissed = restored.legacy_dismissed;
    }

    /// Everything that is saved, as of now.
    fn capture_view(&self) -> View {
        View {
            appearance: self.appearance.label().to_owned(),
            app: self.settings.clone(),
            remux: RemuxPrefs::of(&self.remux),
            form: self.form.clone(),
            presets: self
                .presets
                .iter()
                .filter(|preset| !preset.builtin)
                .cloned()
                .collect(),
            selected_preset_id: self
                .presets
                .get(self.selected_preset_index())
                .map(|preset| preset.id.clone())
                .unwrap_or_default(),
            legacy_dismissed: self.legacy_dismissed,
            metrics: self.metrics.prefs.clone(),
        }
    }

    /// Called on every render, which is exactly when something may have changed: schedules one
    /// debounced write per burst of changes. No timer runs while nothing changes.
    fn sync_persistence(&mut self, cx: &mut Context<Self>) {
        if !self.persist.enabled() {
            return;
        }
        let view = self.capture_view();
        if self.persist.observe(view) && !self.persist_scheduled {
            self.persist_scheduled = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SETTINGS_SAVE_DELAY).await;
                this.update(cx, |this, cx| {
                    this.persist_scheduled = false;
                    this.flush_settings(cx);
                })
                .ok();
            })
            .detach();
        }
    }

    /// Writes the settings now if anything changed since the last write.
    pub fn flush_settings(&mut self, cx: &mut Context<Self>) {
        if !self.persist.enabled() {
            return;
        }
        let view = self.capture_view();
        self.persist.observe(view);
        if let Err(error) = self.persist.flush() {
            let message = format!("Settings could not be saved: {error}");
            eprintln!("{message}");
            self.activity.push(Level::Warn, message.clone(), None);
            self.toast(message, TagKind::Warn, cx);
        }
    }

    pub fn theme(&self) -> Theme {
        self.appearance.resolve(self.system_light)
    }

    pub fn apply_theme(&self, cx: &mut Context<Self>) {
        cx.set_global(self.theme());
    }

    pub fn set_appearance(&mut self, appearance: Appearance, cx: &mut Context<Self>) {
        self.appearance = appearance;
        self.apply_theme(cx);
        cx.notify();
    }

    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        let next = if self.theme().light {
            Appearance::Dark
        } else {
            Appearance::Light
        };
        self.set_appearance(next, cx);
    }

    pub fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        self.nav.push(page);
        self.show_page(page, cx);
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = self.nav.back() {
            self.show_page(page, cx);
        }
    }

    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = self.nav.forward() {
            self.show_page(page, cx);
        }
    }

    fn show_page(&mut self, page: Page, cx: &mut Context<Self>) {
        // Opening or leaving Activity counts as having seen what it shows.
        if page == Page::Activity || self.page == Page::Activity {
            self.activity.mark_read();
        }
        self.page = page;
        self.open_menu = None;
        self.palette = None;
        cx.notify();
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        if self.narrow {
            self.narrow_open = !self.narrow_open;
        } else {
            self.collapsed = !self.collapsed;
        }
        cx.notify();
    }

    /// Whether the sidebar shows icons only.
    pub fn sidebar_collapsed(&self) -> bool {
        if self.narrow {
            !self.narrow_open
        } else {
            self.collapsed
        }
    }

    pub fn toast(&mut self, text: impl Into<String>, kind: TagKind, cx: &mut Context<Self>) {
        self.next_toast += 1;
        let id = self.next_toast;
        self.toasts.push(Toast {
            id,
            text: text.into(),
            kind,
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            this.update(cx, |this, cx| {
                this.toasts.retain(|toast| toast.id != id);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub fn close_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let had = self.palette.is_some()
            || self.save_dialog.is_some()
            || self.open_menu.is_some()
            || self.preset_menu.is_some()
            || self.preset_dialog.is_some()
            || self.close_dialog;
        self.palette = None;
        self.save_dialog = None;
        self.preset_menu = None;
        self.preset_dialog = None;
        self.close_dialog = false;
        self.open_menu = None;
        window.focus(&self.focus);
        cx.notify();
        had
    }
}

fn is_light(appearance: gpui::WindowAppearance) -> bool {
    matches!(
        appearance,
        gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight
    )
}

impl Render for Kestrel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_persistence(cx);
        self.narrow = window.viewport_size().width < px(NARROW_WINDOW);
        self.narrow_open &= self.narrow;
        let t = self.theme();
        let page: AnyElement = match self.page {
            Page::Library => self.render_library(window, cx).into_any_element(),
            Page::Remux => self.render_remux(window, cx).into_any_element(),
            Page::Transcode => self.render_transcode(window, cx).into_any_element(),
            Page::Queue => self.render_queue(window, cx).into_any_element(),
            Page::Activity => self.render_activity(window, cx).into_any_element(),
            Page::Metrics => self.render_metrics(window, cx).into_any_element(),
            Page::Settings => self.render_settings(window, cx).into_any_element(),
        };
        let sidebar = self.render_sidebar(window, cx);
        let header = self.render_header(window, cx);
        let banners = self.render_banners(cx);
        let footer = self.render_footer();
        let palette = self.render_palette(window, cx);
        let save_dialog = self.render_save_dialog(window, cx);
        let preset_menu = self.render_preset_menu(window, cx);
        let preset_dialog = self.render_preset_dialog(cx);
        let close_dialog = self.render_close_dialog(cx);
        let toasts = self.render_toasts();
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .font_family(crate::widgets::UI)
            .text_size(px(13.0))
            .line_height(gpui::relative(1.45))
            .bg(t.bg)
            .text_color(t.text)
            .key_context("Kestrel")
            .on_action(
                cx.listener(|this, _: &OpenPalette, window, cx| this.open_palette(window, cx)),
            )
            .on_action(cx.listener(|this, _: &AddFiles, _, cx| this.pick(Pick::Files, cx)))
            .on_action(cx.listener(|this, _: &AddToQueue, _, cx| this.add_to_queue_for_page(cx)))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                this.close_overlays(window, cx);
            }))
            .on_action(cx.listener(|this, _: &GoLibrary, _, cx| this.go(Page::Library, cx)))
            .on_action(cx.listener(|this, _: &GoRemux, _, cx| this.go(Page::Remux, cx)))
            .on_action(cx.listener(|this, _: &GoTranscode, _, cx| this.go(Page::Transcode, cx)))
            .on_action(cx.listener(|this, _: &GoQueue, _, cx| this.go(Page::Queue, cx)))
            .on_action(cx.listener(|this, _: &GoActivity, _, cx| this.go(Page::Activity, cx)))
            .on_action(cx.listener(|this, _: &GoMetrics, _, cx| this.go(Page::Metrics, cx)))
            .on_action(cx.listener(|this, _: &GoBack, _, cx| this.go_back(cx)))
            .on_action(cx.listener(|this, _: &GoForward, _, cx| this.go_forward(cx)))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle_sidebar(cx)))
            .on_mouse_down(
                MouseButton::Navigate(gpui::NavigationDirection::Back),
                cx.listener(|this, _, _, cx| this.go_back(cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(gpui::NavigationDirection::Forward),
                cx.listener(|this, _, _, cx| this.go_forward(cx)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if this.open_menu.take().is_some() {
                        cx.notify();
                    }
                    window.focus(&this.focus);
                }),
            )
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.add_paths(paths.paths().to_vec(), cx);
            }))
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(sidebar)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .bg(t.bg)
                            .children(banners)
                            // The focus handle lives below the title bar: an ancestor that tracks focus calls
                            // `prevent_default` on every mouse down, and the window then ignores clicks and
                            // drags on the title bar buttons and drag regions.
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_h_0()
                                    .track_focus(&self.focus)
                                    .child(page),
                            )
                            .child(footer),
                    ),
            )
            .children(palette)
            .children(save_dialog)
            .children(preset_menu)
            .children(preset_dialog)
            .children(close_dialog)
            .child(toasts)
    }
}

impl Focusable for Kestrel {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}
