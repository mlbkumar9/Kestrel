//! Background work reports back here: the event channel, its poller and the handlers.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use gpui::Context;
use kestrel_core::encoders::EncoderSet;
use kestrel_core::mkv::MediaMetadata;
use kestrel_core::presets;
use kestrel_core::tools::Toolchain;
use kestrel_core::worker::WorkerEvent;

use super::{Kestrel, Pick};
use crate::state::activity::Level;
use crate::state::probe::chapter_names_from_csv;
use crate::state::transcode::ChapterRow;
use crate::widgets::TagKind;

pub enum UiEvent {
    Probed {
        path: PathBuf,
        result: Box<Result<MediaMetadata, String>>,
        chapters: Vec<ChapterRow>,
    },
    /// A frame of a library file was cut for its thumbnail, or could not be.
    Thumbnail {
        path: PathBuf,
        image: Option<PathBuf>,
    },
    Picked {
        purpose: Pick,
        paths: Vec<PathBuf>,
    },
    /// Contents of the chapter list the user picked, or why it could not be read.
    ChapterText(Result<String, String>),
    /// Contents of the preset file the user picked, or why it could not be read.
    PresetText(Result<String, String>),
    LegacyRemoved(Result<(), String>),
    /// The external tools were looked up.
    Tools(Toolchain),
    Encoders(Result<EncoderSet, String>),
    Estimate(Result<u64, String>),
    /// Progress or the end of a Transcode preview encode.
    Preview(Box<crate::preview_ui::PreviewEvent>),
    /// Progress, the end or an export of a Metrics run.
    Metrics(Box<crate::pages::MetricsEvent>),
    /// An added subtitle or audio file was probed for its real codec.
    AddedProbed {
        path: PathBuf,
        result: Result<String, String>,
    },
    Notice {
        text: String,
        error: bool,
    },
}

impl Kestrel {
    fn busy(&self) -> bool {
        self.inflight > 0 || self.worker_rx.is_some()
    }

    /// Starts the event poller if it is not running. It stops itself when no work is in flight.
    pub fn ensure_poller(&mut self, cx: &mut Context<Self>) {
        if self.polling {
            return;
        }
        self.polling = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let keep_going = this.update(cx, |this, cx| {
                    this.drain(cx);
                    let busy = this.busy();
                    if !busy {
                        this.polling = false;
                    }
                    busy
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn drain(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        while let Ok(event) = self.ui_rx.try_recv() {
            changed = true;
            self.on_ui_event(event, cx);
        }
        let mut worker_events = Vec::new();
        let mut disconnected = false;
        if let Some(receiver) = &self.worker_rx {
            loop {
                match receiver.try_recv() {
                    Ok(event) => worker_events.push(event),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        // A finished run closes its channel right behind its last event, and that event may start
        // the next run. Only a channel that closes without it means the worker is lost.
        let lost = disconnected
            && !worker_events
                .iter()
                .any(|event| matches!(event, WorkerEvent::BatchFinished { .. }));
        for event in worker_events {
            changed = true;
            self.on_worker_event(event, cx);
        }
        if lost {
            self.on_worker_lost(cx);
        }
        if changed {
            self.sync_preview_source();
        }
        if changed || self.queue.running {
            cx.notify();
        }
    }

    /// Counts one more background job and returns the channel it reports on. The job must end
    /// with an event whose handler takes the count back down again.
    pub fn begin_background(&mut self, cx: &mut Context<Self>) -> mpsc::Sender<UiEvent> {
        self.inflight += 1;
        self.ensure_poller(cx);
        self.ui_tx.clone()
    }

    fn on_ui_event(&mut self, event: UiEvent, cx: &mut Context<Self>) {
        match event {
            UiEvent::Probed {
                path,
                result,
                chapters,
            } => {
                self.inflight = self.inflight.saturating_sub(1);
                let result = *result;
                if let Err(error) = &result {
                    self.activity.push(
                        Level::Warn,
                        format!("Could not read {}: {error}", path.display()),
                        None,
                    );
                }
                self.library.set_probe(&path, result, chapters);
                if self
                    .library
                    .current_source()
                    .is_some_and(|source| source.path == path)
                {
                    self.seed_form();
                }
                self.run_debug_queue(cx);
            }
            UiEvent::Thumbnail { path, image } => {
                self.inflight = self.inflight.saturating_sub(1);
                self.library.set_thumbnail(&path, image);
            }
            UiEvent::AddedProbed { path, result } => {
                self.inflight = self.inflight.saturating_sub(1);
                match result {
                    Ok(codec) => {
                        for edits in self.remux.edits.values_mut() {
                            for file in edits.added.iter_mut().filter(|file| file.path == path) {
                                file.codec = Some(codec.clone());
                            }
                        }
                    }
                    Err(error) => self.activity.push(
                        Level::Warn,
                        format!(
                            "Could not probe {}: {error}; its codec is guessed from the extension",
                            path.display()
                        ),
                        None,
                    ),
                }
            }
            UiEvent::Picked { purpose, paths } => {
                self.inflight = self.inflight.saturating_sub(1);
                if !paths.is_empty() {
                    self.on_picked(purpose, paths, cx);
                }
            }
            UiEvent::ChapterText(text) => {
                self.inflight = self.inflight.saturating_sub(1);
                let applied = text
                    .and_then(|text| chapter_names_from_csv(&text))
                    .and_then(|names| self.form.apply_chapter_names(names));
                match applied {
                    Ok(()) => self.toast(
                        format!("Imported {} chapter names", self.form.chapters.len()),
                        TagKind::Ok,
                        cx,
                    ),
                    Err(error) => self.toast(error, TagKind::Warn, cx),
                }
            }
            UiEvent::Tools(tools) => {
                self.inflight = self.inflight.saturating_sub(1);
                self.on_tools_found(tools, cx);
            }
            UiEvent::Encoders(result) => {
                self.inflight = self.inflight.saturating_sub(1);
                match result {
                    Ok(set) => {
                        self.presets
                            .retain(|preset| !preset.builtin || preset.id != "hardware");
                        let hardware = presets::builtins(&set)
                            .into_iter()
                            .find(|preset| preset.id == "hardware");
                        if let Some(preset) = hardware {
                            self.presets
                                .insert(self.presets.iter().filter(|p| p.builtin).count(), preset);
                        }
                        self.encoder_error = None;
                        self.encoders = Some(set);
                    }
                    Err(error) => {
                        let message = format!("Encoder detection failed: {error}");
                        self.activity.push(Level::Warn, message.clone(), None);
                        self.encoder_error = Some(message);
                        self.encoders = Some(EncoderSet::default());
                    }
                }
                if std::mem::take(&mut self.start_after_detection) {
                    self.start_queue(cx);
                }
            }
            UiEvent::PresetText(text) => {
                self.inflight = self.inflight.saturating_sub(1);
                self.import_presets_text(text, cx);
            }
            UiEvent::LegacyRemoved(result) => {
                self.inflight = self.inflight.saturating_sub(1);
                self.legacy_removing = false;
                match result {
                    Ok(()) => {
                        self.legacy = None;
                        self.toast("Removed the previous installation", TagKind::Ok, cx);
                    }
                    Err(error) => self.toast(error, TagKind::Bad, cx),
                }
            }
            UiEvent::Estimate(result) => {
                self.inflight = self.inflight.saturating_sub(1);
                match result {
                    Ok(bytes) => self.measured = Some(bytes),
                    Err(error) => self.toast(error, TagKind::Warn, cx),
                }
            }
            UiEvent::Preview(event) => {
                if matches!(event.update, crate::preview_ui::PreviewUpdate::Done(_)) {
                    self.inflight = self.inflight.saturating_sub(1);
                }
                self.on_preview_event(*event, cx);
            }
            UiEvent::Metrics(event) => {
                if event.ends_work() {
                    self.inflight = self.inflight.saturating_sub(1);
                }
                self.on_metrics_event(*event, cx);
            }
            UiEvent::Notice { text, error } => {
                self.inflight = self.inflight.saturating_sub(1);
                if !text.is_empty() {
                    self.toast(text, if error { TagKind::Bad } else { TagKind::Ok }, cx);
                }
            }
        }
    }
}
