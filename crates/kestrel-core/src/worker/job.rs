//! One queue job from start to end: checks, analysis, the tool passes and the finished file.

use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use crate::metrics::{self, EncodeScore, MetricsError};
use crate::mkv;
use crate::subtitles::prepare_text_subtitle;
use crate::target_quality::{self, TargetRequest, TargetStage};
use crate::tools;
use crate::transcode::{
    Crop, Deinterlace, JobResources, RateControl, VideoSettings, burns_image_subtitle,
    is_text_subtitle, selected_burn_in_subtitle, video_filter_chain_at,
};

use super::command::{PassLogs, mkvmerge_engine_eligible, prepare_chapter_names};
use super::output::{TemporaryOutput, copy_file_times, finalize_output, validate_output_paths};
use super::process::{ChildRun, Pass, run_child_process};
use super::schedule::{OutputClaims, queue_output};
use super::{
    Events, FileStatus, JobReport, JobSpec, LogLevel, QueueSpec, RemuxEngine, WorkerControl,
    WorkerEvent, command,
};

const STOPPED: &str = "Stopped by user";

/// Runs one queue job and reports its events.
///
/// A job that cannot start (unavailable encoder, output taken) only gets its final status. A
/// job that started also gets a [`JobReport`], just before its final status.
pub(super) fn run_job(
    job: &JobSpec,
    spec: &QueueSpec,
    control: &WorkerControl,
    events: &Events,
    claims: &OutputClaims,
) {
    if control.job_stopped(job.id) {
        events.update(job.id, FileStatus::Cancelled, 0, Some(STOPPED.to_owned()));
        return;
    }
    let policy = execution_spec(spec, job);
    let mut job = job.clone();
    let prepared = crate::transcode::resolve_job_settings(&job.settings, &spec.encoders)
        .map(|settings| job.settings = settings)
        .and_then(|()| claim_output(&job, &policy, claims));
    let (output, _claim) = match prepared {
        Ok(Some(claimed)) => claimed,
        Ok(None) => {
            let detail = "Output already exists".to_owned();
            events.update(job.id, FileStatus::Skipped, 0, Some(detail));
            return;
        }
        Err(error) => {
            events.update(job.id, FileStatus::Error, 0, Some(error));
            return;
        }
    };

    let started = Instant::now();
    let mut report = JobReport::new(job.input.clone(), output.clone(), policy.dry_run);
    let analysis = needs_analysis(&job).then(|| "Analyzing the source".to_owned());
    events.update(job.id, FileStatus::Processing, 0, analysis);
    let result = process_job(&mut job, &output, &policy, control, events, &mut report);

    report.source = job.metadata.clone();
    report.finished = SystemTime::now();
    report.elapsed_seconds = started.elapsed().as_secs_f64();
    let (status, percent, detail) = match result {
        Ok(()) if report.warnings.is_empty() => (FileStatus::Success, 100, None),
        Ok(()) => (FileStatus::Success, 100, Some("Warnings".to_owned())),
        Err(_) if control.stop_requested(job.id) => {
            (FileStatus::Cancelled, 0, Some(STOPPED.to_owned()))
        }
        Err(error) => (FileStatus::Error, 0, Some(error)),
    };
    if status != FileStatus::Success {
        report.error.clone_from(&detail);
    }
    events.send(WorkerEvent::JobFinished {
        job_id: job.id,
        report: Box::new(report),
    });
    events.update(job.id, status, percent, detail);
}

type ClaimedOutput<'a> = (PathBuf, Option<super::schedule::OutputClaim<'a>>);

/// Creates the output folder and picks the output path. `Ok(None)` skips the job.
fn claim_output<'a>(
    job: &JobSpec,
    policy: &QueueSpec,
    claims: &'a OutputClaims,
) -> Result<Option<ClaimedOutput<'a>>, String> {
    if !policy.dry_run
        && let Some(parent) = job.output.parent()
    {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let claimed = queue_output(&job.output, policy.existing, policy.dry_run, claims)?;
    if !policy.dry_run
        && let Some((output, _)) = &claimed
    {
        validate_output_paths(&job.input, output)?;
    }
    Ok(claimed)
}

/// Automatic crop and interlace detection read parts of the source before the encode starts.
fn needs_analysis(job: &JobSpec) -> bool {
    let VideoSettings::Encode(encode) = &job.settings.video else {
        return false;
    };
    matches!(encode.crop, Crop::Automatic | Crop::Conservative)
        || (encode.interlace_detection
            && encode.deinterlace == Deinterlace::Auto
            && job
                .metadata
                .video
                .as_ref()
                .is_some_and(|video| video.interlaced.is_none()))
}

/// Probes every added subtitle/audio file that has no codec yet, so container checks and the
/// never-re-encode rule use the real codec. A file that cannot be probed keeps the extension
/// guess and the reason is logged.
fn probe_added_files(job: &mut JobSpec, spec: &QueueSpec, events: &Events) {
    let ffprobe = spec.tools.ffprobe.as_ref().map(|tool| tool.path.as_path());
    let mut warnings =
        crate::external::resolve_codecs(ffprobe, &mut job.settings.track_edits.external);
    warnings.extend(crate::external::resolve_codecs(
        ffprobe,
        &mut job.settings.subtitles.external,
    ));
    for warning in warnings {
        events.job_log(job.id, LogLevel::Warning, warning);
    }
}

fn process_job(
    job: &mut JobSpec,
    output: &Path,
    spec: &QueueSpec,
    control: &WorkerControl,
    events: &Events,
    report: &mut JobReport,
) -> Result<(), String> {
    if let Some(ffmpeg) = &spec.tools.ffmpeg {
        (job.metadata, job.settings) = crate::analysis::resolve_automatic_settings(
            &ffmpeg.path,
            &job.input,
            &job.metadata,
            &job.settings,
        )?;
    }
    probe_added_files(job, spec, events);
    let compat_warnings = crate::compat::job_warnings(&job.metadata, &job.settings);
    for warning in &compat_warnings {
        events.job_log(job.id, LogLevel::Warning, warning.clone());
    }
    if !spec.dry_run {
        find_target_crf(job, spec, control, events, report)?;
    }
    let job = &*job;

    let burn_in = selected_burn_in_subtitle(&job.metadata, &job.settings)
        .filter(|(_, track)| is_text_subtitle(&track.codec_id))
        .map(|(_, track)| {
            let ffmpeg = spec
                .tools
                .ffmpeg
                .as_ref()
                .ok_or_else(|| "FFmpeg is unavailable for subtitle burn-in".to_owned())?;
            let index = track
                .ffprobe_index
                .ok_or_else(|| "Subtitle stream index is unavailable".to_owned())?;
            prepare_text_subtitle(&ffmpeg.path, &job.input, index)
        })
        .transpose()?;
    let chapters = prepare_chapter_names(job, spec)?;
    let pass_logs = PassLogs::create_if_needed(job)?;
    let resources = JobResources {
        text_burn_in_file: burn_in
            .as_ref()
            .map(|subtitle| subtitle.filename().to_owned()),
        chapters_file: chapters
            .as_ref()
            .map(|chapters| chapters.path().to_path_buf()),
        pass_log_prefix: pass_logs.as_ref().map(PassLogs::prefix),
    };
    if job.settings.is_remux_only() {
        job.settings.track_edits.check_external_files()?;
    }

    let temporary = if spec.dry_run {
        None
    } else {
        Some(TemporaryOutput::create(output)?)
    };
    let engine_output = temporary
        .as_ref()
        .map(TemporaryOutput::path)
        .unwrap_or(output);
    let plan = plan_command(job, engine_output, spec, &resources)?;
    report.engine = Some(plan.engine);
    // Building the command can find the same problem again; it is told once.
    let known = |warning: &String| compat_warnings.contains(warning);
    for warning in plan.warnings.into_iter().filter(|warning| !known(warning)) {
        events.job_log(job.id, LogLevel::Warning, warning);
    }
    if control.stop_requested(job.id) {
        return Err(STOPPED.to_owned());
    }
    for arguments in &plan.passes {
        events.send(WorkerEvent::Command {
            job_id: job.id,
            executable: plan.executable.clone(),
            arguments: arguments.clone(),
            display: tools::display_command(&plan.executable, arguments),
        });
    }
    report.passes = plan.passes.len() as u32;
    let Some(temporary) = temporary else {
        return Ok(()); // a dry run ends here
    };

    let mut last = None;
    for (index, arguments) in plan.passes.iter().enumerate() {
        let pass = Pass {
            index: index as u32,
            count: report.passes,
        };
        let run = run_child_process(
            job,
            &plan.executable,
            arguments,
            plan.engine,
            control,
            events,
            burn_in.is_some(),
            pass,
        )?;
        if control.stop_requested(job.id) {
            return Err(STOPPED.to_owned());
        }
        if !pass.is_last() && !run.status.success() {
            return Err(format!(
                "{} analysis pass failed: {}",
                plan.engine.label(),
                run.diagnostic
            ));
        }
        last = Some(run);
    }
    let run = last.ok_or_else(|| "The job has nothing to run".to_owned())?;
    record_speed(report, &run, job.metadata.duration);
    check_exit(&run, plan.engine, temporary.path(), report)?;

    finalize_output(temporary.path(), output)?;
    if spec.keep_source_dates
        && let Err(error) = copy_file_times(&job.input, output)
    {
        let text = format!("Could not copy the source dates to the output: {error}");
        events.job_log(job.id, LogLevel::Warning, text);
    }
    report.output_bytes = std::fs::metadata(output).ok().map(|file| file.len());
    report.result = mkv::read_metadata(
        spec.tools.mkvmerge.as_ref().map(|tool| tool.path.as_path()),
        spec.tools.ffprobe.as_ref().map(|tool| tool.path.as_path()),
        output,
    )
    .ok();
    if job.settings.score_output {
        let subtitle = burn_in.as_ref().map(|subtitle| subtitle.filename());
        score_output(job, output, subtitle, spec, control, events, report);
    }
    Ok(())
}

/// Measures the VMAF of the finished file. The file is good either way, so a score that cannot
/// be had is a warning, and a stop only ends the measuring.
fn score_output(
    job: &JobSpec,
    output: &Path,
    subtitle: Option<&str>,
    spec: &QueueSpec,
    control: &WorkerControl,
    events: &Events,
    report: &mut JobReport,
) {
    let VideoSettings::Encode(encode) = &job.settings.video else {
        return;
    };
    let hdr = job.metadata.video.as_ref().is_some_and(|video| video.hdr);
    let guard = control.begin_search(job.id);
    let note = |percent| {
        events.send(WorkerEvent::JobNote {
            job_id: job.id,
            text: "Scoring the finished file".to_owned(),
            percent,
        });
    };
    note(0);
    let mut shown = 0;
    let scored = if hdr && !encode.tone_map_to_sdr {
        Err("VMAF rates SDR video only".to_owned().into())
    } else if burns_image_subtitle(&job.metadata, &job.settings) {
        Err("image subtitles were burned into the picture"
            .to_owned()
            .into())
    } else if let Some(result) = &report.result {
        video_filter_chain_at(&job.input, &job.metadata, &job.settings, subtitle, 0.0)
            .map_err(MetricsError::Failed)
            .and_then(|mut filters| {
                // The upload to a VAAPI device is for the encoder, not part of the picture.
                filters.retain(|filter| !filter.ends_with(",hwupload"));
                let subtitle = subtitle.map(|name| std::env::temp_dir().join(name));
                let encode = EncodeScore {
                    source: &job.input,
                    filters: &filters,
                    subtitle: subtitle.as_deref(),
                    output,
                    result,
                };
                metrics::score_encode(
                    &spec.tools,
                    &encode,
                    &guard.search.score,
                    &mut |command| events.job_log(job.id, LogLevel::Info, command),
                    &mut |fraction| {
                        let percent = (fraction * 100.0) as u32;
                        if shown != percent {
                            shown = percent;
                            note(percent);
                        }
                    },
                )
            })
    } else {
        Err("the finished file could not be read".to_owned().into())
    };
    match scored {
        Ok(summary) => report.quality = Some(summary),
        Err(MetricsError::Cancelled) => {
            let text = "Scoring stopped. The encoded file is complete.".to_owned();
            events.job_log(job.id, LogLevel::Info, text);
        }
        Err(MetricsError::Failed(error)) => {
            let text = format!("The finished file was not scored: {error}");
            events.job_log(job.id, LogLevel::Warning, text);
        }
    }
}

/// For a job with a VMAF target: finds the CRF and sets it as the job's rate control.
fn find_target_crf(
    job: &mut JobSpec,
    spec: &QueueSpec,
    control: &WorkerControl,
    events: &Events,
    report: &mut JobReport,
) -> Result<(), String> {
    let VideoSettings::Encode(encode) = &job.settings.video else {
        return Ok(());
    };
    let RateControl::TargetVmaf {
        vmaf,
        max_size_percent,
    } = encode.rate
    else {
        return Ok(());
    };
    let request = TargetRequest {
        tools: spec.tools.clone(),
        encoders: spec.encoders.clone(),
        input: job.input.clone(),
        metadata: job.metadata.clone(),
        settings: job.settings.clone(),
        target: f64::from(vmaf),
        max_size_percent: max_size_percent.map(f64::from),
    };
    let guard = control.begin_search(job.id);
    let mut shown = None;
    let outcome = target_quality::find_crf(&request, &guard.search, &mut |progress| {
        if let TargetStage::Tested(probe) = progress.stage {
            let text = format!("CRF {} scores VMAF {:.2}", probe.crf, probe.vmaf);
            events.job_log(job.id, LogLevel::Info, text);
            return;
        }
        let percent = (progress.fraction * 100.0) as u32;
        if shown != Some((progress.stage, percent)) {
            shown = Some((progress.stage, percent));
            events.send(WorkerEvent::JobNote {
                job_id: job.id,
                text: search_note(vmaf, progress.stage),
                percent,
            });
        }
    })
    .map_err(|error| error.to_string())?;
    let best = outcome.best;
    let text = format!(
        "Encoding at CRF {} for VMAF {vmaf} ({} test encodes)",
        best.crf,
        outcome.probes.len()
    );
    events.job_log(job.id, LogLevel::Info, text.clone());
    events.send(WorkerEvent::JobNote {
        job_id: job.id,
        text,
        percent: 0,
    });
    if let VideoSettings::Encode(encode) = &mut job.settings.video {
        encode.rate = RateControl::Native(best.crf as f32);
    }
    report.target = Some(outcome);
    Ok(())
}

fn search_note(target: f32, stage: TargetStage) -> String {
    match stage {
        TargetStage::Sampling => format!("VMAF {target}: preparing samples"),
        TargetStage::Testing { round, crf } => {
            format!("VMAF {target}: test {round} at CRF {crf}")
        }
        TargetStage::Tested(probe) => format!("VMAF {target}: CRF {} tested", probe.crf),
    }
}

fn plan_command(
    job: &JobSpec,
    engine_output: &Path,
    spec: &QueueSpec,
    resources: &JobResources,
) -> Result<command::CommandPlan, String> {
    let uses_mkvmerge = mkvmerge_engine_eligible(
        &job.input,
        &job.metadata,
        &job.settings,
        spec.remux_engine,
        spec.tools.mkvmerge.is_some(),
    );
    if uses_mkvmerge
        && let Some(mkvmerge) = &spec.tools.mkvmerge
        && let Some(plan) = command::mkvmerge_plan(job, engine_output, &mkvmerge.path)?
    {
        return Ok(plan);
    }
    command::ffmpeg_plan(job, engine_output, spec, resources)
}

fn record_speed(report: &mut JobReport, run: &ChildRun, duration: Option<f64>) {
    let seconds = run.elapsed_seconds;
    if seconds <= 0.0 || !run.status.success() {
        return;
    }
    report.frames = run.progress.frame.filter(|frames| *frames > 0);
    report.average_fps = report.frames.map(|frames| frames as f64 / seconds);
    report.average_speed = run
        .progress
        .media_seconds
        .or(duration)
        .filter(|media| *media > 0.0)
        .map(|media| media / seconds);
}

/// Judges the tool's exit code; mkvmerge ends with a code of its own for warnings.
fn check_exit(
    run: &ChildRun,
    engine: RemuxEngine,
    partial: &Path,
    report: &mut JobReport,
) -> Result<(), String> {
    let written = std::fs::metadata(partial).is_ok_and(|file| file.is_file() && file.len() > 0);
    let is_mkvmerge = engine == RemuxEngine::MkvToolNix;
    match mkv::classify_remux_exit(is_mkvmerge, run.status.code(), written) {
        mkv::RemuxExitOutcome::Success => Ok(()),
        mkv::RemuxExitOutcome::SuccessWithWarnings => {
            report.warnings.clone_from(&run.warnings.lines);
            if run.warnings.omitted > 0 {
                let more = format!("...and {} more warnings", run.warnings.omitted);
                report.warnings.push(more);
            }
            if report.warnings.is_empty() {
                let text = format!("{} finished with warnings", engine.label());
                report.warnings.push(text);
            }
            Ok(())
        }
        mkv::RemuxExitOutcome::Failure if run.diagnostic.is_empty() => Err(format!(
            "{} failed with exit code {:?}",
            engine.label(),
            run.status.code()
        )),
        mkv::RemuxExitOutcome::Failure => {
            Err(format!("{} failed: {}", engine.label(), run.diagnostic))
        }
    }
}

/// The queue's policies with this job's own snapshot applied over them.
pub(super) fn execution_spec(batch: &QueueSpec, job: &JobSpec) -> QueueSpec {
    let own = job.execution.as_ref();
    QueueSpec {
        jobs: Vec::new(),
        tools: batch.tools.clone(),
        encoders: batch.encoders.clone(),
        remux_engine: own.map_or(batch.remux_engine, |own| own.remux_engine),
        existing: own.map_or(batch.existing, |own| own.existing),
        dry_run: own.map_or(batch.dry_run, |own| own.dry_run),
        parallel_jobs: batch.parallel_jobs,
        keep_source_dates: batch.keep_source_dates,
    }
}
