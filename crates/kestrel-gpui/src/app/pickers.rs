//! Native file dialogs, each on a thread of its own, and what their answers change.

use std::path::PathBuf;

use gpui::Context;
use kestrel_core::formats::INPUT_EXTENSIONS;
use kestrel_core::mkv;

use super::{Kestrel, UiEvent};
use crate::state::remux::{AddedFile, AddedKind};
use crate::state::transcode::SubTrackForm;
use crate::widgets::TagKind;

/// What a native picker was opened for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pick {
    Files,
    Folder,
    Subtitle,
    Audio,
    ImportSubtitle,
    RemuxDestination,
    TranscodeFolder,
    Chapters,
    ImportPresets,
    MetricsReference,
    MetricsDistorted,
}

impl Kestrel {
    /// Asks for a destination on a worker thread and writes `text` there.
    pub fn export_text(
        &mut self,
        title: &'static str,
        file_name: String,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let sender = self.ui_tx.clone();
        self.inflight += 1;
        std::thread::spawn(move || {
            let event = match rfd::FileDialog::new()
                .set_title(title)
                .set_file_name(file_name)
                .save_file()
            {
                None => UiEvent::Notice {
                    text: String::new(),
                    error: false,
                },
                Some(path) => match std::fs::write(&path, text) {
                    Ok(()) => UiEvent::Notice {
                        text: format!("Saved {}", path.display()),
                        error: false,
                    },
                    Err(error) => UiEvent::Notice {
                        text: format!("Could not save {}: {error}", path.display()),
                        error: true,
                    },
                },
            };
            let _ = sender.send(event);
        });
        self.ensure_poller(cx);
    }

    pub fn pick(&mut self, purpose: Pick, cx: &mut Context<Self>) {
        let sender = self.ui_tx.clone();
        self.inflight += 1;
        std::thread::spawn(move || {
            let dialog = rfd::FileDialog::new();
            let paths = match purpose {
                Pick::Files => dialog
                    .set_title("Add media files")
                    .add_filter("Media", INPUT_EXTENSIONS)
                    .pick_files()
                    .unwrap_or_default(),
                Pick::Folder => dialog
                    .set_title("Add a folder")
                    .pick_folder()
                    .into_iter()
                    .collect(),
                Pick::RemuxDestination | Pick::TranscodeFolder => dialog
                    .set_title("Choose output folder")
                    .pick_folder()
                    .into_iter()
                    .collect(),
                Pick::Subtitle => dialog
                    .set_title("Add subtitle file")
                    .add_filter("Subtitles", &["srt", "ass", "ssa", "vtt", "sup", "mks"])
                    .pick_files()
                    .unwrap_or_default(),
                Pick::ImportSubtitle => dialog
                    .set_title("Import subtitles")
                    .add_filter("Subtitles", &["srt", "ass", "ssa", "vtt"])
                    .pick_files()
                    .unwrap_or_default(),
                Pick::Audio => dialog
                    .set_title("Add audio file")
                    .add_filter(
                        "Audio",
                        &[
                            "aac", "ac3", "eac3", "dts", "flac", "mka", "m4a", "mp3", "ogg",
                            "opus", "wav", "thd",
                        ],
                    )
                    .pick_files()
                    .unwrap_or_default(),
                Pick::Chapters => dialog
                    .set_title("Import chapters")
                    .add_filter("Chapter list", &["csv", "txt"])
                    .pick_file()
                    .into_iter()
                    .collect(),
                Pick::ImportPresets => dialog
                    .set_title("Import presets")
                    .add_filter("Kestrel presets", &["json"])
                    .pick_file()
                    .into_iter()
                    .collect(),
                Pick::MetricsReference => dialog
                    .set_title("Choose the reference (source) file")
                    .add_filter("Media", INPUT_EXTENSIONS)
                    .pick_file()
                    .into_iter()
                    .collect(),
                Pick::MetricsDistorted => dialog
                    .set_title("Add encoded files to measure")
                    .add_filter("Media", INPUT_EXTENSIONS)
                    .pick_files()
                    .unwrap_or_default(),
            };
            let read = |path: &PathBuf| {
                std::fs::read_to_string(path)
                    .map_err(|error| format!("Could not read {}: {error}", path.display()))
            };
            // Every pick answers with exactly one event, which ends its background job.
            let event = match (purpose, paths.first()) {
                (Pick::ImportPresets, Some(path)) => UiEvent::PresetText(read(path)),
                (Pick::Chapters, Some(path)) => UiEvent::ChapterText(read(path)),
                _ => UiEvent::Picked { purpose, paths },
            };
            let _ = sender.send(event);
        });
        self.ensure_poller(cx);
    }

    pub(super) fn on_picked(&mut self, purpose: Pick, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        match purpose {
            Pick::Files | Pick::Folder => self.add_paths(paths, cx),
            Pick::RemuxDestination => {
                self.remux.destination = paths[0].to_string_lossy().into_owned();
            }
            Pick::TranscodeFolder => {
                self.form.folder = paths[0].to_string_lossy().into_owned();
            }
            Pick::Subtitle | Pick::Audio => {
                let kind = if purpose == Pick::Audio {
                    AddedKind::Audio
                } else {
                    AddedKind::Subtitle
                };
                let Some(source) = self.library.sources.get(self.remux_file) else {
                    self.toast("Add a source file first", TagKind::Warn, cx);
                    return;
                };
                let (path, meta) = (source.path.clone(), source.metadata().cloned());
                let Some(meta) = meta else {
                    self.toast("The file is still being probed", TagKind::Warn, cx);
                    return;
                };
                let edits = self.remux.edits_for(&path, &meta);
                for file in &paths {
                    edits.added.push(AddedFile::new(file.clone(), kind));
                }
                for file in paths {
                    self.probe_added_file(file, kind, cx);
                }
            }
            Pick::ImportSubtitle => {
                for path in paths {
                    let added = AddedFile::new(path.clone(), AddedKind::Subtitle);
                    self.form.sub_tracks.push(SubTrackForm {
                        source: added.file_name(),
                        kind: added.codec_label(),
                        language: added.language,
                        forced_only: false,
                        burn: false,
                        default: false,
                        offset_ms: 0,
                        external: Some(path),
                    });
                }
            }
            Pick::MetricsReference => self.metrics.set_reference(paths[0].clone()),
            Pick::MetricsDistorted => {
                if self.metrics.add_distorted(paths) == 0 {
                    self.toast("Those files are already listed", TagKind::Info, cx);
                }
            }
            Pick::Chapters | Pick::ImportPresets => {}
        }
        cx.notify();
    }

    /// Probes an added file on a worker thread; the result lands in [`UiEvent::AddedProbed`].
    /// Without ffprobe the file keeps the codec its extension implies.
    fn probe_added_file(&mut self, path: PathBuf, kind: AddedKind, cx: &mut Context<Self>) {
        let Some(ffprobe) = self.tools.ffprobe.as_ref().map(|tool| tool.path.clone()) else {
            return;
        };
        let sender = self.ui_tx.clone();
        let kind = match kind {
            AddedKind::Subtitle => kestrel_core::external::ExternalKind::Subtitle,
            AddedKind::Audio => kestrel_core::external::ExternalKind::Audio,
        };
        self.inflight += 1;
        std::thread::spawn(move || {
            let result = mkv::probe_external_codec(&ffprobe, &path, kind);
            let _ = sender.send(UiEvent::AddedProbed { path, result });
        });
        self.ensure_poller(cx);
    }
}
