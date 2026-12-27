//! Library sources, tool and encoder detection, and the old installation.

use std::path::PathBuf;

use gpui::Context;
use kestrel_core::encoders::{self, EncoderSet};
use kestrel_core::mkv;
use kestrel_core::tools::Toolchain;

use super::{Kestrel, UiEvent};
use crate::state::library::Probe;
use crate::state::probe::read_chapters;
use crate::widgets::TagKind;

impl Kestrel {
    /// Looks for FFmpeg, FFprobe and mkvmerge on a worker thread: asking each for its version
    /// takes a few hundred milliseconds, too long to hold up the window.
    pub fn detect_tools(&mut self, cx: &mut Context<Self>) {
        self.detecting_tools = true;
        self.encoders = None;
        let sender = self.begin_background(cx);
        std::thread::spawn(move || {
            let _ = sender.send(UiEvent::Tools(Toolchain::discover()));
        });
        cx.notify();
    }

    /// Takes the tools in and starts what waited for them.
    pub(super) fn on_tools_found(&mut self, tools: Toolchain, cx: &mut Context<Self>) {
        self.tools = tools;
        self.detecting_tools = false;
        self.detect_encoders(cx);
        let waiting = std::mem::take(&mut self.waiting_for_tools);
        if !waiting.is_empty() {
            self.probe(waiting, cx);
        }
        if std::mem::take(&mut self.metrics_after_detection) {
            self.start_metrics(cx);
        }
        if self.encoders.is_some() && std::mem::take(&mut self.start_after_detection) {
            self.start_queue(cx);
        }
    }

    /// Tools that were looked for and not found; none while the search is on.
    pub fn missing_tools(&self) -> Vec<&'static str> {
        if self.detecting_tools {
            return Vec::new();
        }
        [
            ("FFmpeg", self.tools.ffmpeg.is_none()),
            ("FFprobe", self.tools.ffprobe.is_none()),
            ("MKVToolNix", self.tools.mkvmerge.is_none()),
        ]
        .into_iter()
        .filter_map(|(name, missing)| missing.then_some(name))
        .collect()
    }

    pub fn add_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let added = self.library.add_paths(&paths);
        if added.is_empty() {
            self.toast("No new supported media found", TagKind::Warn, cx);
            return;
        }
        self.toast(format!("Added {} file(s)", added.len()), TagKind::Ok, cx);
        self.probe(added, cx);
        cx.notify();
    }

    fn probe(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.detecting_tools {
            self.waiting_for_tools.extend(paths);
            return;
        }
        let mkvmerge = self.tools.mkvmerge.as_ref().map(|tool| tool.path.clone());
        let ffprobe = self.tools.ffprobe.as_ref().map(|tool| tool.path.clone());
        let sender = self.ui_tx.clone();
        let ffmpeg = self.tools.ffmpeg.as_ref().map(|tool| tool.path.clone());
        self.inflight += paths.len() * if ffmpeg.is_some() { 2 } else { 1 };
        std::thread::spawn(move || {
            // Thumbnails wait until every file is read, so they never hold up the metadata.
            let mut read = Vec::new();
            for path in paths {
                let result = mkv::read_metadata(mkvmerge.as_deref(), ffprobe.as_deref(), &path);
                let chapters = match (&result, &ffprobe) {
                    (Ok(meta), Some(ffprobe)) if meta.has_chapters => read_chapters(ffprobe, &path),
                    _ => Vec::new(),
                };
                let duration = result
                    .as_ref()
                    .ok()
                    .filter(|meta| meta.video.is_some())
                    .map(|meta| meta.duration);
                read.push((path.clone(), duration));
                let _ = sender.send(UiEvent::Probed {
                    path,
                    result: Box::new(result),
                    chapters,
                });
            }
            let Some(ffmpeg) = ffmpeg else {
                return;
            };
            for (path, duration) in read {
                let image = duration.and_then(|duration| {
                    kestrel_core::preview::thumbnail(&ffmpeg, &path, duration).ok()
                });
                let _ = sender.send(UiEvent::Thumbnail { path, image });
            }
        });
        self.ensure_poller(cx);
    }

    pub fn select_source(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.library.sources.len() {
            self.library.current = index;
            self.measured = None;
            self.sync_preview_source();
            self.seed_form();
            cx.notify();
        }
    }

    /// Refreshes track, chapter and output-name fields from the current source.
    pub fn seed_form(&mut self) {
        let Some(source) = self.library.current_source() else {
            return;
        };
        let Some(meta) = source.metadata().cloned() else {
            return;
        };
        let stem = source.stem();
        let chapters = source.chapters.clone();
        let folder = source
            .path
            .parent()
            .map(|parent| parent.join("converted").to_string_lossy().into_owned())
            .unwrap_or_default();
        self.form.seed_from_source(&meta, &stem, &folder);
        self.form.chapters = chapters;
    }

    pub fn detect_encoders(&mut self, cx: &mut Context<Self>) {
        let Some(ffmpeg) = self.tools.ffmpeg.as_ref().map(|tool| tool.path.clone()) else {
            self.encoders = Some(EncoderSet::default());
            return;
        };
        self.encoders = None;
        self.encoder_error = None;
        let sender = self.ui_tx.clone();
        self.inflight += 1;
        std::thread::spawn(move || {
            let _ = sender.send(UiEvent::Encoders(encoders::detect(&ffmpeg)));
        });
        self.ensure_poller(cx);
    }

    pub(super) fn detect_legacy(&mut self) {
        #[cfg(debug_assertions)]
        if std::env::var("KESTREL_DEBUG_LEGACY_BANNER").as_deref() == Ok("1") {
            self.legacy = Some(kestrel_core::legacy::debug_sample());
            return;
        }
        self.legacy = kestrel_core::legacy::find_legacy_install();
    }

    pub fn legacy_busy(&self) -> bool {
        self.legacy_removing
    }

    /// Uninstalls the detected LangMux install on a worker thread.
    pub fn remove_legacy(&mut self, cx: &mut Context<Self>) {
        let Some(install) = self.legacy.clone() else {
            return;
        };
        if self.legacy_removing {
            return;
        }
        self.legacy_removing = true;
        self.inflight += 1;
        let sender = self.ui_tx.clone();
        std::thread::spawn(move || {
            let result = kestrel_core::legacy::remove_legacy_install(&install);
            if result.is_ok() {
                kestrel_core::legacy::remove_legacy_registry_leftovers();
            }
            let _ = sender.send(UiEvent::LegacyRemoved(result));
        });
        self.ensure_poller(cx);
        cx.notify();
    }

    /// Debug hook: once every source is probed, queue a remux and an encode for them.
    pub(super) fn run_debug_queue(&mut self, cx: &mut Context<Self>) {
        if self.debug_queue == 0
            || self.library.sources.is_empty()
            || self
                .library
                .sources
                .iter()
                .any(|source| matches!(source.probe, Probe::Pending))
        {
            return;
        }
        let run = self.debug_queue == 2;
        self.debug_queue = 0;
        if self.debug_edit {
            for (source, meta) in self.ready_selected(cx) {
                if meta.audio_tracks.len() < 2 {
                    continue;
                }
                let first = usize::from(meta.video.is_some() || meta.video_codec.is_some());
                let edits = self.remux.edits_for(&source.path, &meta);
                edits.tracks[first].default = false;
                edits.tracks[first + 1].default = true;
                edits.tracks[first + 1].title = "Commentary".to_owned();
            }
        }
        // Saved settings may name a folder of the user; a debug run writes next to its sources.
        self.remux.destination.clear();
        self.queue_remux(cx);
        self.form.apply_to_all = true;
        self.queue_transcode(cx);
        if run {
            self.start_queue(cx);
        }
    }
}
