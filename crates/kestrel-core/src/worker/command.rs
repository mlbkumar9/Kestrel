//! What a job runs: engine choice, command lines and the files prepared for them.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::formats::Container;
use crate::mkv::{self, MediaMetadata};
use crate::subtitles::absolute_path;
use crate::transcode::{JobResources, JobSettings, build_ffmpeg_job_passes, chapters};

use super::{JobSpec, QueueSpec, RemuxEngine};

pub(super) fn mkvmerge_engine_eligible(
    input: &Path,
    metadata: &MediaMetadata,
    settings: &JobSettings,
    selected_engine: RemuxEngine,
    mkvmerge_available: bool,
) -> bool {
    if !settings.is_remux_only()
        || settings.needs_ffmpeg_muxing()
        || settings.container != Container::Mkv
        || selected_engine != RemuxEngine::MkvToolNix
        || !mkvmerge_available
        || !is_matroska_input(input, metadata)
    {
        return false;
    }

    if !settings.subtitles.include {
        return true;
    }
    mkv::matching_tracks(&metadata.subtitle_tracks, &settings.subtitles.languages)
        .into_iter()
        .all(|track| {
            matches!(
                crate::compat::subtitle_plan(&track.codec_id, Container::Mkv),
                crate::compat::StreamPlan::Copy
            )
        })
}

fn is_matroska_input(input: &Path, metadata: &MediaMetadata) -> bool {
    input
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["mkv", "mk3d", "webm"]
                .iter()
                .any(|supported| extension.eq_ignore_ascii_case(supported))
        })
        || metadata
            .container
            .as_deref()
            .is_some_and(|format| format.to_ascii_lowercase().contains("matroska"))
}

/// The tool a job runs and its command line for every pass.
pub(super) struct CommandPlan {
    pub executable: PathBuf,
    pub passes: Vec<Vec<OsString>>,
    pub engine: RemuxEngine,
    pub warnings: Vec<String>,
}

/// The mkvmerge plan of a remux, or `None` when FFmpeg has to do it.
pub(super) fn mkvmerge_plan(
    job: &JobSpec,
    output: &Path,
    mkvmerge: &Path,
) -> Result<Option<CommandPlan>, String> {
    let settings = &job.settings;
    let arguments = mkv::build_arguments(
        &job.input,
        output,
        &job.metadata,
        &settings.audio.languages,
        &settings.subtitles.languages,
        false,
        mkv::MkvRemuxSettings {
            include_subtitles: settings.subtitles.include,
            keep_chapters: settings.keep_chapters,
            keep_metadata: settings.keep_metadata,
            title: settings.title.as_deref(),
            track_edits: Some(&settings.track_edits),
        },
    );
    match arguments {
        Ok(arguments) => Ok(arguments.map(|arguments| CommandPlan {
            executable: mkvmerge.to_path_buf(),
            passes: vec![arguments],
            engine: RemuxEngine::MkvToolNix,
            warnings: Vec::new(),
        })),
        Err(error) if error.contains("track IDs are unavailable") => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn ffmpeg_plan(
    job: &JobSpec,
    output: &Path,
    spec: &QueueSpec,
    resources: &JobResources,
) -> Result<CommandPlan, String> {
    let ffmpeg = spec.tools.ffmpeg.as_ref().ok_or_else(|| {
        if spec.remux_engine == RemuxEngine::MkvToolNix {
            "FFmpeg is unavailable and this job cannot use MKVToolNix".to_owned()
        } else {
            "FFmpeg is unavailable".to_owned()
        }
    })?;
    let plan = |passes, warnings| CommandPlan {
        executable: ffmpeg.path.clone(),
        passes,
        engine: RemuxEngine::Ffmpeg,
        warnings,
    };
    // FFmpeg may run with the temp directory as its working directory (text burn-in), so
    // relative imported-file paths are resolved here, against this process's directory.
    let settings = with_absolute_external_paths(&job.settings)?;
    let burns_text = resources.text_burn_in_file.is_some();
    if settings.is_remux_only() && !settings.track_edits.is_empty() && !burns_text {
        let (arguments, warnings) =
            mkv::build_ffmpeg_edit_arguments(&job.input, output, &job.metadata, &settings)?;
        return Ok(plan(vec![arguments], warnings));
    }
    let (input, output) = if burns_text {
        (absolute_path(&job.input)?, absolute_path(output)?)
    } else {
        (job.input.clone(), output.to_path_buf())
    };
    let passes = build_ffmpeg_job_passes(
        &input,
        &output,
        &job.metadata,
        &settings,
        &spec.encoders,
        resources,
    )?;
    Ok(plan(passes, Vec::new()))
}

/// Copy of `settings` with every imported subtitle/audio file path made absolute.
pub(super) fn with_absolute_external_paths(settings: &JobSettings) -> Result<JobSettings, String> {
    let mut settings = settings.clone();
    for track in settings
        .subtitles
        .external
        .iter_mut()
        .chain(settings.track_edits.external.iter_mut())
    {
        track.path = absolute_path(&track.path)?;
    }
    Ok(settings)
}

/// Writes the renamed-chapter metadata file when the job overrides chapter names.
pub(super) fn prepare_chapter_names(
    job: &JobSpec,
    spec: &QueueSpec,
) -> Result<Option<chapters::PreparedChapters>, String> {
    if job.settings.chapter_names.is_empty() || !job.settings.keep_chapters {
        return Ok(None);
    }
    let ffprobe = spec
        .tools
        .ffprobe
        .as_ref()
        .ok_or_else(|| "FFprobe is unavailable for chapter renaming".to_owned())?;
    chapters::prepare_chapter_file(&ffprobe.path, &job.input, &job.settings.chapter_names).map(Some)
}

/// A private temporary directory for two-pass statistics, removed when dropped.
pub(super) struct PassLogs {
    directory: PathBuf,
}

impl PassLogs {
    pub(super) fn create_if_needed(job: &JobSpec) -> Result<Option<Self>, String> {
        let two_pass = matches!(
            &job.settings.video,
            crate::transcode::VideoSettings::Encode(encode)
                if encode.passes >= 2
                    && matches!(encode.rate, crate::transcode::RateControl::Bitrate(_))
        );
        if !two_pass {
            return Ok(None);
        }
        let directory =
            std::env::temp_dir().join(format!("kestrel-pass-{}-{}", std::process::id(), job.id));
        std::fs::create_dir_all(&directory)
            .map_err(|error| format!("Could not create the pass log folder: {error}"))?;
        Ok(Some(Self { directory }))
    }

    pub(super) fn prefix(&self) -> PathBuf {
        self.directory.join("pass")
    }
}

impl Drop for PassLogs {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}
