//! What the Transcode form would run: command line, warnings and size estimate.

use std::path::{Path, PathBuf};

use gpui::Context;
use kestrel_core::transcode::{self, Crop, JobResources, VideoSettings};

use super::outputs::with_container_extension;
use super::{Kestrel, UiEvent};
use crate::widgets::TagKind;

impl Kestrel {
    /// The FFmpeg command(s) the current form would run for the current source, built by the
    /// same function the worker calls. Files the worker prepares at run time (extracted
    /// subtitles, chapter metadata, pass logs) appear under placeholder names.
    pub fn ffmpeg_preview(&self) -> String {
        let Some(source) = self.library.current_source() else {
            return "Add a source to preview the command.".to_owned();
        };
        let Some(meta) = source.metadata() else {
            return "Reading the source...".to_owned();
        };
        let Some(set) = &self.encoders else {
            return "Detecting encoders...".to_owned();
        };
        let output = Path::new(&self.form.folder).join(with_container_extension(
            self.form.save_as.trim(),
            self.form.container,
        ));
        let mut settings = self.form.to_job_settings();
        let mut notes = Vec::new();
        if let VideoSettings::Encode(encode) = &mut settings.video
            && matches!(encode.crop, Crop::Automatic | Crop::Conservative)
        {
            encode.crop = Crop::None;
            notes.push("# crop is detected when the job runs".to_owned());
        }
        let resources = JobResources {
            text_burn_in_file: Some("subtitle.ass".to_owned()),
            chapters_file: (!settings.chapter_names.is_empty())
                .then(|| PathBuf::from("chapters.ffmetadata")),
            pass_log_prefix: Some(PathBuf::from("pass")),
        };
        match transcode::build_ffmpeg_job_passes(
            &source.path,
            &output,
            meta,
            &settings,
            set,
            &resources,
        ) {
            Ok(passes) => {
                let quote = |arg: &std::ffi::OsString| {
                    let text = arg.to_string_lossy();
                    if text.contains(' ') || text.contains('"') {
                        format!("\"{}\"", text.replace('"', "\\\""))
                    } else {
                        text.into_owned()
                    }
                };
                let mut lines = notes;
                for (index, pass) in passes.iter().enumerate() {
                    if passes.len() > 1 {
                        lines.push(format!("# pass {}", index + 1));
                    }
                    let mut parts = vec!["ffmpeg".to_owned()];
                    parts.extend(pass.iter().map(quote));
                    lines.push(parts.join(" "));
                }
                lines.join("\n")
            }
            Err(error) => error,
        }
    }

    /// Notes from core about the current form and source (dropped streams, missing tracks).
    pub fn transcode_warnings(&self) -> Vec<String> {
        let Some(meta) = self
            .library
            .current_source()
            .and_then(|source| source.metadata())
        else {
            return Vec::new();
        };
        kestrel_core::compat::job_warnings(meta, &self.form.to_job_settings())
    }

    pub fn measure_estimate(&mut self, cx: &mut Context<Self>) {
        let (Some(ffmpeg), Some(source)) = (
            self.tools.ffmpeg.as_ref().map(|tool| tool.path.clone()),
            self.library.current_source(),
        ) else {
            self.toast("Add a source and install FFmpeg first", TagKind::Warn, cx);
            return;
        };
        let Some(meta) = source.metadata().cloned() else {
            return;
        };
        let input = source.path.clone();
        let settings = self.form.to_job_settings();
        let set = self.encoders.clone().unwrap_or_default();
        let sender = self.ui_tx.clone();
        self.inflight += 1;
        std::thread::spawn(move || {
            let result =
                kestrel_core::analysis::estimate_size(&ffmpeg, &input, &meta, &settings, &set);
            let _ = sender.send(UiEvent::Estimate(result));
        });
        self.ensure_poller(cx);
    }
}
