use std::fs::OpenOptions;
use std::path::Path;
use std::process::Stdio;
use std::time::{SystemTime, UNIX_EPOCH};

use super::command::{mkvmerge_engine_eligible, with_absolute_external_paths};
use super::job::execution_spec;
use super::output::{TemporaryOutput, validate_output_paths};
use super::process::{Pass, ProgressReader, WarningSummary, trim_diagnostic};
use super::schedule::queue_output;
use super::*;
use crate::mkv::{self, TrackInfo};
use crate::transcode::{SubtitleSettings, VideoEncode, VideoSettings};

#[test]
fn external_paths_are_made_absolute_and_banner_is_trimmed_from_errors() {
    use crate::external::ExternalTrack;
    let mut settings = JobSettings::default();
    let relative = ExternalTrack {
        path: "subs/en.srt".into(),
        ..ExternalTrack::default()
    };
    settings.subtitles.external = vec![relative.clone()];
    settings.track_edits.external = vec![relative];
    let absolute = with_absolute_external_paths(&settings).unwrap();
    assert!(absolute.subtitles.external[0].path.is_absolute());
    assert!(absolute.track_edits.external[0].path.is_absolute());
    assert!(absolute.subtitles.external[0].path.ends_with("subs/en.srt"));

    let stderr = "ffmpeg version 9.0.1 Copyright (c) 2000-2025
  built with gcc 14
  configuration: --enable-gpl
  libavutil      60.  8.100 / 60.  8.100
Input #0, matroska
subs/en.srt: No such file or directory
Error opening input files";
    let trimmed = trim_diagnostic(stderr);
    assert!(!trimmed.contains("ffmpeg version") && !trimmed.contains("libavutil"));
    assert!(!trimmed.contains("configuration"));
    assert!(trimmed.ends_with("Error opening input files"));
    assert!(trimmed.contains("No such file or directory"));
}

#[test]
fn the_queue_says_how_many_jobs_it_starts() {
    let job = |id| JobSpec {
        id,
        input: "input.mkv".into(),
        output: "output.mkv".into(),
        metadata: Default::default(),
        settings: Default::default(),
        execution: None,
    };
    for (jobs, expected) in [
        (vec![], "Queue started with 0 jobs"),
        (vec![job(1)], "Queue started with 1 job"),
        (vec![job(1), job(2)], "Queue started with 2 jobs"),
    ] {
        let events = run_queue_blocking(QueueSpec {
            jobs,
            tools: Default::default(),
            encoders: Default::default(),
            remux_engine: RemuxEngine::Ffmpeg,
            existing: Default::default(),
            dry_run: false,
            parallel_jobs: 1,
            keep_source_dates: false,
        });
        assert!(matches!(&events[0], WorkerEvent::Log(text) if text == expected));
    }
}

#[test]
fn stop_requested_before_child_registration_kills_only_that_job() {
    if std::env::var_os("KESTREL_WORKER_CONTROL_CHILD").is_some() {
        std::thread::sleep(std::time::Duration::from_secs(60));
        return;
    }
    let control = WorkerControl::default();
    control.stop_job(42);
    let child = crate::tools::command(&std::env::current_exe().unwrap())
        .args([
            "--exact",
            "worker::tests::stop_requested_before_child_registration_kills_only_that_job",
        ])
        .env("KESTREL_WORKER_CONTROL_CHILD", "1")
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    control.register_child(42, child).unwrap();
    let mut child = control.take_child(42).unwrap();
    assert!(!child.wait().unwrap().success());
    assert!(control.job_stopped(42));
    assert!(!control.is_cancelled());
    assert!(!control.job_stopped(43));
}
/// Tools that dry runs never start.
fn unused_tools() -> crate::tools::Toolchain {
    crate::tools::Toolchain {
        ffmpeg: Some(crate::tools::Tool {
            path: "unused tool".into(),
            version: None,
        }),
        ..Default::default()
    }
}

fn dry_job(id: u64) -> super::JobSpec {
    super::JobSpec {
        id,
        input: "input.mkv".into(),
        output: format!("output-{id}.mkv").into(),
        metadata: crate::mkv::MediaMetadata {
            video_codec: Some("h264".into()),
            ..Default::default()
        },
        settings: Default::default(),
        execution: None,
    }
}

fn hardware_job(id: u64) -> super::JobSpec {
    let mut job = dry_job(id);
    job.settings.video = crate::transcode::VideoSettings::Encode(crate::transcode::VideoEncode {
        encoder: crate::transcode::VideoEncoder::Hardware {
            vendor: crate::transcode::HwVendor::Nvenc,
            codec: crate::transcode::HwCodec::Hevc,
        },
        ..crate::transcode::VideoEncode::default()
    });
    job
}

#[test]
fn parallel_dry_run_reports_every_job_and_the_worker_count() {
    let spec = QueueSpec {
        jobs: (1..=6).map(dry_job).collect(),
        tools: unused_tools(),
        encoders: Default::default(),
        remux_engine: RemuxEngine::Ffmpeg,
        existing: ExistingPolicy::Overwrite,
        dry_run: true,
        parallel_jobs: 3,
        keep_source_dates: false,
    };
    let events = run_queue_blocking(spec);
    assert!(events.iter().any(
        |event| matches!(event, WorkerEvent::Log(text) if text == "Running up to 3 jobs at a time")
    ));
    for id in 1..=6 {
        assert!(
            events.iter().any(|event| matches!(event, WorkerEvent::JobUpdated { job_id, status: FileStatus::Success, .. } if *job_id == id)),
            "job {id}"
        );
    }
    assert!(matches!(
        events.last(),
        Some(WorkerEvent::BatchFinished {
            cancelled: false,
            ..
        })
    ));
    // A request above the cap is lowered, and 0 means one at a time.
    let mut one = QueueSpec {
        jobs: (1..=2).map(dry_job).collect(),
        tools: unused_tools(),
        encoders: Default::default(),
        remux_engine: RemuxEngine::Ffmpeg,
        existing: ExistingPolicy::Overwrite,
        dry_run: true,
        parallel_jobs: 0,
        keep_source_dates: false,
    };
    let events = run_queue_blocking(one.clone());
    assert!(
        !events.iter().any(
            |event| matches!(event, WorkerEvent::Log(text) if text.starts_with("Running up to"))
        )
    );
    one.parallel_jobs = 99;
    let events = run_queue_blocking(one);
    assert!(events.iter().any(
        |event| matches!(event, WorkerEvent::Log(text) if text == "Running up to 2 jobs at a time")
    ));
}

#[test]
fn stopping_the_queue_marks_jobs_that_never_started() {
    let control = WorkerControl::default();
    control.stop();
    let spec = QueueSpec {
        jobs: (1..=3).map(dry_job).collect(),
        tools: unused_tools(),
        encoders: Default::default(),
        remux_engine: RemuxEngine::Ffmpeg,
        existing: ExistingPolicy::Overwrite,
        dry_run: true,
        parallel_jobs: 2,
        keep_source_dates: false,
    };
    let (sender, receiver) = mpsc::channel();
    run_queue(spec, control, sender, Arc::new(|| {}));
    let events = receiver.into_iter().collect::<Vec<_>>();
    for id in 1..=3 {
        assert!(events.iter().any(|event| matches!(event, WorkerEvent::JobUpdated { job_id, status: FileStatus::Cancelled, detail: Some(detail), .. } if *job_id == id && detail == "Not started")));
    }
    assert!(matches!(
        events.last(),
        Some(WorkerEvent::BatchFinished {
            cancelled: true,
            ..
        })
    ));
}

#[test]
fn stopping_one_job_does_not_cancel_the_queue() {
    let control = WorkerControl::default();
    control.stop_job(1);
    let spec = QueueSpec {
        jobs: (1..=2).map(dry_job).collect(),
        tools: unused_tools(),
        encoders: Default::default(),
        remux_engine: RemuxEngine::Ffmpeg,
        existing: ExistingPolicy::Overwrite,
        dry_run: true,
        parallel_jobs: 1,
        keep_source_dates: false,
    };
    let (sender, receiver) = mpsc::channel();
    run_queue(spec, control, sender, Arc::new(|| {}));
    let events = receiver.into_iter().collect::<Vec<_>>();
    let ended = |id, wanted| {
        events.iter().any(|event| {
            matches!(event, WorkerEvent::JobUpdated { job_id, status, .. }
                if *job_id == id && *status == wanted)
        })
    };
    assert!(ended(1, FileStatus::Cancelled) && ended(2, FileStatus::Success));
    assert!(matches!(
        events.last(),
        Some(WorkerEvent::BatchFinished {
            cancelled: false,
            ..
        })
    ));
}

#[test]
fn hardware_encoder_jobs_wait_for_a_free_session_while_others_pass() {
    let hardware = crate::transcode::VideoEncoder::Hardware {
        vendor: crate::transcode::HwVendor::Nvenc,
        codec: crate::transcode::HwCodec::Hevc,
    };
    let encoders = EncoderSet {
        hardware: vec![hardware],
        ..Default::default()
    };
    // Jobs: three hardware encodes, then a plain remux.
    let jobs = vec![
        hardware_job(1),
        hardware_job(2),
        hardware_job(3),
        dry_job(4),
    ];
    let spec = QueueSpec {
        jobs,
        tools: unused_tools(),
        encoders,
        remux_engine: RemuxEngine::Ffmpeg,
        existing: ExistingPolicy::Overwrite,
        dry_run: true,
        parallel_jobs: 4,
        keep_source_dates: false,
    };
    let scheduler = Arc::new(Scheduler::new(&spec));
    let control = WorkerControl::default();
    assert_eq!(scheduler.next(&control), Some(0));
    assert_eq!(scheduler.next(&control), Some(1));
    // Both sessions are taken: the third hardware job is passed over for the remux.
    assert_eq!(scheduler.next(&control), Some(3));
    // Only the third hardware job is left, so the next call waits for a release.
    let waiting = {
        let scheduler = scheduler.clone();
        let control = control.clone();
        std::thread::spawn(move || scheduler.next(&control))
    };
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(
        !waiting.is_finished(),
        "the hardware job started without a free session"
    );
    scheduler.finish(0);
    assert_eq!(waiting.join().unwrap(), Some(2));
    assert_eq!(scheduler.next(&control), None);
}

#[test]
fn parallel_jobs_never_claim_the_same_output_path() {
    let directory = std::env::temp_dir().join(format!("kestrel-claims-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let output = directory.join("movie.mkv");
    let claims = OutputClaims::default();
    let (first, first_claim) = queue_output(&output, ExistingPolicy::Rename, false, &claims)
        .unwrap()
        .unwrap();
    assert_eq!(first, output);
    // The first output is not on disk yet, but the second job still gets another name.
    let (second, second_claim) = queue_output(&output, ExistingPolicy::Rename, false, &claims)
        .unwrap()
        .unwrap();
    assert_eq!(second, directory.join("movie (2).mkv"));
    assert!(
        queue_output(&output, ExistingPolicy::Skip, false, &claims)
            .unwrap()
            .is_none()
    );
    let error = queue_output(&output, ExistingPolicy::Overwrite, false, &claims).unwrap_err();
    assert!(error.contains("already writing"), "{error}");
    // A dry run claims nothing and ignores other jobs' claims.
    let (planned, claim) = queue_output(&output, ExistingPolicy::Overwrite, true, &claims)
        .unwrap()
        .unwrap();
    assert_eq!((planned, claim.is_none()), (output.clone(), true));
    // Claims are released when the jobs end.
    drop((first_claim, second_claim));
    assert!(claims.paths.lock().unwrap().is_empty());
    assert!(queue_output(&output, ExistingPolicy::Overwrite, false, &claims).is_ok());
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn copy_file_times_gives_the_output_the_source_modified_and_accessed_times() {
    let directory = std::env::temp_dir().join(format!("kestrel-times-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let (source, target) = (directory.join("source.bin"), directory.join("target.bin"));
    std::fs::write(&source, b"a").unwrap();
    std::fs::write(&target, b"b").unwrap();
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_400_000_000);
    OpenOptions::new()
        .write(true)
        .open(&source)
        .unwrap()
        .set_times(
            std::fs::FileTimes::new()
                .set_modified(old)
                .set_accessed(old),
        )
        .unwrap();
    copy_file_times(&source, &target).unwrap();
    let modified = std::fs::metadata(&target).unwrap().modified().unwrap();
    assert_eq!(
        modified,
        std::fs::metadata(&source).unwrap().modified().unwrap()
    );
    assert_eq!(modified, old);
    assert!(copy_file_times(&directory.join("missing"), &target).is_err());
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn stopping_one_job_does_not_cancel_its_neighbors() {
    let control = WorkerControl::default();
    control.stop_job(2);
    assert!(!control.is_cancelled());
    assert!(!control.job_stopped(1));
    assert!(control.job_stopped(2));
    let jobs = (1..=3)
        .map(|id| JobSpec {
            id,
            input: "input.mkv".into(),
            output: "output.mkv".into(),
            metadata: MediaMetadata {
                video_codec: Some("h264".into()),
                ..Default::default()
            },
            settings: Default::default(),
            execution: None,
        })
        .collect();
    let spec = QueueSpec {
        jobs,
        tools: Toolchain {
            ffmpeg: Some(crate::tools::Tool {
                path: "unused tool".into(),
                version: None,
            }),
            ..Default::default()
        },
        encoders: Default::default(),
        remux_engine: RemuxEngine::Ffmpeg,
        existing: ExistingPolicy::Overwrite,
        dry_run: true,
        parallel_jobs: 1,
        keep_source_dates: false,
    };
    let (sender, receiver) = mpsc::channel();
    run_queue(spec, control.clone(), sender, Arc::new(|| {}));
    let events = receiver.into_iter().collect::<Vec<_>>();
    for (id, expected) in [
        (1, FileStatus::Success),
        (2, FileStatus::Cancelled),
        (3, FileStatus::Success),
    ] {
        assert!(events.iter().any(|event|matches!(event,WorkerEvent::JobUpdated{job_id,status,..} if *job_id==id&&*status==expected)));
    }
    control.reset();
    assert!(!control.job_stopped(2));
}
#[test]
fn mixed_queue_honors_job_execution_snapshots() {
    let directory = std::env::temp_dir().join(format!(
        "kestrel-snapshot-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let output = directory.join("movie.mkv");
    std::fs::write(&output, b"existing output").unwrap();
    let base = JobSpec {
        id: 1,
        input: "source with 'quotes'.mkv".into(),
        output: output.clone(),
        metadata: MediaMetadata {
            video_codec: Some("h264".into()),
            ..Default::default()
        },
        settings: JobSettings::default(),
        execution: Some(JobExecution {
            remux_engine: RemuxEngine::Ffmpeg,
            existing: ExistingPolicy::Overwrite,
            dry_run: true,
            output_target: crate::inputs::OutputTarget::File(output.clone()),
        }),
    };
    let mut skip = base.clone();
    skip.id = 2;
    let execution = skip.execution.as_mut().unwrap();
    execution.dry_run = false;
    execution.existing = ExistingPolicy::Skip;
    let mut rename = base.clone();
    rename.id = 3;
    rename.execution.as_mut().unwrap().existing = ExistingPolicy::Rename;
    let batch = QueueSpec {
        jobs: vec![base, skip, rename],
        tools: Toolchain {
            ffmpeg: Some(crate::tools::Tool {
                path: "nonexistent ffmpeg".into(),
                version: None,
            }),
            ..Default::default()
        },
        encoders: Default::default(),
        remux_engine: RemuxEngine::MkvToolNix,
        existing: ExistingPolicy::Overwrite,
        dry_run: false,
        parallel_jobs: 1,
        keep_source_dates: false,
    };
    let events = run_queue_blocking(batch);
    for (id, expected) in [
        (1, FileStatus::Success),
        (2, FileStatus::Skipped),
        (3, FileStatus::Success),
    ] {
        assert!(events.iter().any(|event|matches!(event,WorkerEvent::JobUpdated {job_id,status,..} if *job_id==id && *status==expected)));
    }
    assert!(events.iter().any(|event|matches!(event,WorkerEvent::Command {job_id:3,arguments,display,..} if arguments.contains(&directory.join("movie (2).mkv").into_os_string()) && display.contains("source with"))));
    assert_eq!(std::fs::read(&output).unwrap(), b"existing output");
    assert!(!directory.join("movie (2).mkv").exists());
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn legacy_jobs_fall_back_to_batch_policies_and_missing_tools_fail() {
    let job = JobSpec {
        id: 7,
        input: "input.mkv".into(),
        output: "output.mkv".into(),
        metadata: Default::default(),
        settings: Default::default(),
        execution: None,
    };
    let batch = QueueSpec {
        jobs: vec![job.clone()],
        tools: Default::default(),
        encoders: Default::default(),
        remux_engine: RemuxEngine::Ffmpeg,
        existing: ExistingPolicy::Rename,
        dry_run: true,
        parallel_jobs: 1,
        keep_source_dates: false,
    };
    let effective = execution_spec(&batch, &job);
    assert_eq!(effective.remux_engine, batch.remux_engine);
    assert_eq!(effective.existing, batch.existing);
    assert!(effective.dry_run);
    let events = run_queue_blocking(batch);
    assert!(events.iter().any(|event|matches!(event,WorkerEvent::JobUpdated{job_id:7,status:FileStatus::Error,detail:Some(detail),..} if detail.contains("FFmpeg is unavailable"))));
}
#[test]
fn poisoned_process_control_cleans_up_the_spawned_child() {
    let control = super::WorkerControl::default();
    let poisoned = control.clone();
    let _ = std::thread::spawn(move || {
        let _guard = poisoned.children.lock().unwrap();
        panic!("poison fixture");
    })
    .join();
    let child = crate::tools::command(&std::env::current_exe().unwrap())
        .arg("--list")
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let error = control.register_child(1, child).unwrap_err();
    assert_eq!(
        error,
        "Could not register child process: process-control lock is poisoned"
    );
}

#[test]
fn unavailable_encoder_fails_before_processing_or_starting_a_tool() {
    let job = super::JobSpec {
        execution: None,
        id: 42,
        input: "missing-source.mkv".into(),
        output: "missing-output.mkv".into(),
        metadata: MediaMetadata::default(),
        settings: JobSettings {
            video: VideoSettings::Encode(VideoEncode {
                encoder: crate::transcode::VideoEncoder::SvtAv1,
                ..Default::default()
            }),
            ..Default::default()
        },
    };
    let events = super::run_queue_blocking(super::QueueSpec {
        jobs: vec![job],
        tools: Default::default(),
        encoders: Default::default(),
        remux_engine: RemuxEngine::Ffmpeg,
        existing: Default::default(),
        dry_run: false,
        parallel_jobs: 1,
        keep_source_dates: false,
    });
    assert!(
        events
            .iter()
            .any(|event| matches!(event, super::WorkerEvent::JobUpdated {
        job_id: 42, status: super::FileStatus::Error, detail: Some(message), ..
    } if message.contains("libsvtav1")))
    );
    assert!(!events.iter().any(|event| matches!(
        event,
        super::WorkerEvent::JobUpdated {
            status: super::FileStatus::Processing,
            ..
        }
    )));
}

#[test]
fn selects_mkvmerge_only_for_eligible_matroska_remux_jobs() {
    let settings = JobSettings::default();
    let metadata = MediaMetadata {
        container: Some("mov,mp4,m4a,3gp,3g2,mj2".to_owned()),
        ..MediaMetadata::default()
    };
    assert!(!mkvmerge_engine_eligible(
        Path::new("film.mp4"),
        &metadata,
        &settings,
        RemuxEngine::MkvToolNix,
        true
    ));
    assert!(mkvmerge_engine_eligible(
        Path::new("film.MKV"),
        &metadata,
        &settings,
        RemuxEngine::MkvToolNix,
        true
    ));
    assert!(mkvmerge_engine_eligible(
        Path::new("film.mk3d"),
        &metadata,
        &settings,
        RemuxEngine::MkvToolNix,
        true
    ));
    assert!(mkvmerge_engine_eligible(
        Path::new("film.webm"),
        &metadata,
        &settings,
        RemuxEngine::MkvToolNix,
        true
    ));
    assert!(mkvmerge_engine_eligible(
        Path::new("film.bin"),
        &MediaMetadata {
            container: Some("matroska,webm".to_owned()),
            ..MediaMetadata::default()
        },
        &settings,
        RemuxEngine::MkvToolNix,
        true
    ));
    assert!(!mkvmerge_engine_eligible(
        Path::new("film.mkv"),
        &metadata,
        &settings,
        RemuxEngine::Ffmpeg,
        true
    ));
    assert!(!mkvmerge_engine_eligible(
        Path::new("film.mkv"),
        &metadata,
        &settings,
        RemuxEngine::MkvToolNix,
        false
    ));
    assert!(!mkvmerge_engine_eligible(
        Path::new("film.mkv"),
        &MediaMetadata {
            subtitle_tracks: vec![TrackInfo {
                codec_id: "mov_text".to_owned(),
                language: "eng".to_owned(),
                ..TrackInfo::default()
            }],
            ..MediaMetadata::default()
        },
        &settings,
        RemuxEngine::MkvToolNix,
        true
    ));
    assert!(!mkvmerge_engine_eligible(
        Path::new("film.mkv"),
        &metadata,
        &JobSettings {
            video: VideoSettings::Encode(VideoEncode::default()),
            subtitles: SubtitleSettings::default(),
            ..JobSettings::default()
        },
        RemuxEngine::MkvToolNix,
        true
    ));
}

#[test]
fn retains_only_the_first_fifty_warnings_and_counts_the_rest() {
    let mut summary = WarningSummary::default();
    for index in 0..52 {
        summary.record(&format!("warning {index}"));
    }

    assert_eq!(summary.lines.len(), 50);
    assert_eq!(summary.lines.first().map(String::as_str), Some("warning 0"));
    assert_eq!(summary.lines.last().map(String::as_str), Some("warning 49"));
    assert_eq!(summary.omitted, 2);
}

#[test]
fn rejects_output_that_resolves_to_the_input() {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock should be after UNIX epoch")
        .as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "kestrel-worker-path-test-{}-{timestamp}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).expect("test directory should be created");
    let input = directory.join("film.mkv");
    std::fs::write(&input, b"input").expect("input fixture should be written");

    assert_eq!(
        validate_output_paths(&input, &input).expect_err("same-path output should be rejected"),
        "Output path is the same as the input"
    );

    std::fs::remove_dir_all(directory).expect("test directory should be removed");
}

#[test]
fn reserves_a_unique_temp_output_without_overwriting_existing_files() {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock should be after UNIX epoch")
        .as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "kestrel-worker-temp-output-test-{}-{timestamp}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).expect("test directory should be created");
    let output = directory.join("film.mkv");
    let legacy_partial = directory.join("film.langmux-partial.mkv");
    let occupied_candidate = mkv::partial_output_path(&output, std::process::id(), 0);
    std::fs::write(&legacy_partial, b"legacy partial")
        .expect("legacy partial fixture should be written");
    std::fs::write(&occupied_candidate, b"occupied candidate")
        .expect("occupied candidate fixture should be written");

    let temporary_output =
        TemporaryOutput::create(&output).expect("next free output should be reserved");
    let expected = mkv::partial_output_path(&output, std::process::id(), 1);
    assert_eq!(temporary_output.path(), expected);
    assert_eq!(
        std::fs::read(&legacy_partial).expect("legacy partial should survive"),
        b"legacy partial"
    );
    assert_eq!(
        std::fs::read(&occupied_candidate).expect("occupied candidate should survive"),
        b"occupied candidate"
    );
    assert_eq!(
        std::fs::metadata(temporary_output.path())
            .expect("reserved path should exist")
            .len(),
        0
    );

    drop(temporary_output);
    assert!(!expected.exists());
    std::fs::remove_dir_all(directory).expect("test directory should be removed");
}

#[test]
fn progress_of_two_passes_counts_the_pass_to_come_and_sizes_only_the_last() {
    let lines = [
        "frame=240",
        "fps=48.0",
        "total_size=1000000",
        "speed=2.0x",
        "out_time_us=10000000",
    ];
    let mut reader = ProgressReader::default();
    for line in lines {
        assert!(!reader.read(line, Some(40.0)));
    }
    assert!(reader.read("progress=continue", Some(40.0)));
    let first = reader.job_progress(Pass { index: 0, count: 2 }, Some(40.0));
    // A quarter of the first of two passes; 15 s left of this one and 20 s of the next.
    assert_eq!((first.percent, first.pass, first.passes), (12, 1, 2));
    assert_eq!(first.eta_seconds, Some(35.0));
    assert_eq!((first.frame, first.output_bytes), (Some(240), None));
    assert_eq!(first.expected_bytes(), None);
    let last = reader.job_progress(Pass { index: 1, count: 2 }, Some(40.0));
    assert_eq!((last.percent, last.eta_seconds), (62, Some(15.0)));
    assert_eq!(last.expected_bytes(), Some(4_000_000));
    // mkvmerge only tells how far it is.
    let mut mkvmerge = ProgressReader::default();
    assert!(mkvmerge.read("#GUI#progress 40%", Some(40.0)));
    let progress = mkvmerge.job_progress(Pass { index: 0, count: 1 }, Some(40.0));
    assert_eq!((progress.percent, progress.expected_bytes()), (40, None));
}

#[test]
fn a_started_job_reports_before_its_final_status_and_a_skipped_one_does_not() {
    let events = run_queue_blocking(QueueSpec {
        jobs: vec![dry_job(1)],
        tools: unused_tools(),
        encoders: Default::default(),
        remux_engine: RemuxEngine::Ffmpeg,
        existing: ExistingPolicy::Overwrite,
        dry_run: true,
        parallel_jobs: 1,
        keep_source_dates: false,
    });
    let report = events
        .iter()
        .position(|event| matches!(event, WorkerEvent::JobFinished { job_id: 1, report } if report.dry_run && report.error.is_none() && report.engine == Some(RemuxEngine::Ffmpeg)))
        .expect("a report");
    let done = events
        .iter()
        .position(|event| {
            matches!(
                event,
                WorkerEvent::JobUpdated {
                    status: FileStatus::Success,
                    ..
                }
            )
        })
        .expect("a final status");
    assert!(report < done);
    let failed = run_queue_blocking(QueueSpec {
        jobs: vec![hardware_job(1)],
        tools: unused_tools(),
        encoders: Default::default(),
        remux_engine: RemuxEngine::Ffmpeg,
        existing: ExistingPolicy::Overwrite,
        dry_run: true,
        parallel_jobs: 1,
        keep_source_dates: false,
    });
    assert!(
        !failed
            .iter()
            .any(|event| matches!(event, WorkerEvent::JobFinished { .. }))
    );
}

#[test]
fn a_control_is_idle_once_its_queue_has_ended() {
    let control = WorkerControl::default();
    let short = std::time::Duration::from_millis(40);
    assert!(control.wait_until_idle(short));
    let running = control.mark_active();
    assert!(!control.wait_until_idle(short));
    drop(running);
    assert!(control.wait_until_idle(short));
}
