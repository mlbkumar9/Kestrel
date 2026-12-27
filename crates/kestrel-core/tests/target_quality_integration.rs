//! Real-FFmpeg checks for the target-VMAF search. Every test skips (and says so) when FFmpeg,
//! FFprobe, libvmaf or the needed encoder is missing.

use kestrel_core::encoders::EncoderSet;
use kestrel_core::mkv;
use kestrel_core::target_quality::{
    self, TargetControl, TargetError, TargetProgress, TargetRequest, TargetStage,
};
use kestrel_core::tools::{self, Toolchain};
use kestrel_core::transcode::{
    AudioChoice, Crop, JobSettings, RateControl, VideoEncode, VideoEncoder, VideoSettings,
};
use kestrel_core::worker::{
    self, FileStatus, JobReport, JobSpec, QueueSpec, RemuxEngine, WorkerControl, WorkerEvent,
};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::Duration;

struct Env {
    tools: Toolchain,
    directory: PathBuf,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

fn listing(tools: &Toolchain, argument: &str) -> String {
    let ffmpeg = &tools.ffmpeg.as_ref().unwrap().path;
    tools::command(ffmpeg)
        .args(["-hide_banner", argument])
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default()
}

fn env(name: &str, encoder: &str) -> Option<Env> {
    let tools = Toolchain::discover();
    if tools.ffmpeg.is_none() || tools.ffprobe.is_none() {
        println!("SKIP: needs ffmpeg and ffprobe on PATH");
        return None;
    }
    if !listing(&tools, "-encoders").contains(encoder)
        || !listing(&tools, "-filters").contains("libvmaf")
    {
        println!("SKIP: needs {encoder} and libvmaf");
        return None;
    }
    let directory =
        std::env::temp_dir().join(format!("kestrel-target-it-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("scratch directory");
    Some(Env { tools, directory })
}

/// A noisy moving test clip in MP4, so quality falls steadily with the CRF.
fn request(env: &Env, encode: VideoEncode, target: f64) -> TargetRequest {
    let input = env.directory.join("source.mp4");
    let output = tools::command(&env.tools.ffmpeg.as_ref().unwrap().path)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
        .args(["-i", "testsrc2=size=640x360:rate=30:duration=2"])
        .args(["-f", "lavfi", "-i", "sine=duration=2"])
        .args(["-vf", "noise=alls=12:allf=t,gblur=sigma=0.6"])
        .args(["-c:v", "libx264", "-crf", "4", "-preset", "ultrafast"])
        .args(["-pix_fmt", "yuv420p", "-c:a", "aac"])
        .arg(&input)
        .output()
        .expect("ffmpeg runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let ffprobe = &env.tools.ffprobe.as_ref().unwrap().path;
    let metadata = mkv::read_metadata(None, Some(ffprobe), &input).expect("metadata");
    TargetRequest {
        tools: env.tools.clone(),
        encoders: EncoderSet {
            software: vec![encode.encoder.clone()],
            ..EncoderSet::default()
        },
        input,
        metadata,
        settings: JobSettings {
            video: VideoSettings::Encode(encode),
            ..JobSettings::default()
        },
        target,
        max_size_percent: None,
    }
}

fn fast(encoder: VideoEncoder) -> VideoEncode {
    VideoEncode {
        encoder,
        speed: 4,
        ..VideoEncode::default()
    }
}

fn check(name: &str, encoder: VideoEncoder, ffmpeg_name: &str, target: f64) {
    let Some(env) = env(name, ffmpeg_name) else {
        return;
    };
    let request = request(&env, fast(encoder), target);
    let mut updates: Vec<TargetProgress> = Vec::new();
    let outcome = target_quality::find_crf(&request, &TargetControl::default(), &mut |update| {
        updates.push(update)
    })
    .expect("search runs");
    println!("{ffmpeg_name}: {outcome:#?}");
    assert!(outcome.best.vmaf >= target);
    assert!(outcome.probes.contains(&outcome.best));
    assert!(outcome.best.predicted_bytes > 0);
    assert_eq!(outcome.model, "vmaf_v0.6.1");
    // Every higher CRF that was tried missed the target.
    assert!(
        outcome
            .probes
            .iter()
            .all(|probe| probe.crf <= outcome.best.crf || probe.vmaf < target)
    );
    assert_eq!(updates[0].stage, TargetStage::Sampling);
    assert!(
        updates
            .iter()
            .all(|update| (0.0..=1.0).contains(&update.fraction))
    );
}

#[test]
fn x265_reaches_the_target() {
    check("x265", VideoEncoder::X265, "libx265", 90.0);
}

#[test]
fn svt_av1_reaches_the_target() {
    check("svt", VideoEncoder::SvtAv1, "libsvtav1", 90.0);
}

/// Scored against the unfiltered source, a cropped and scaled encode would fall far short.
#[test]
fn cropping_and_scaling_do_not_lower_the_score() {
    let Some(env) = env("crop", "libx265") else {
        return;
    };
    let encode = VideoEncode {
        crop: Crop::Custom {
            top: 40,
            bottom: 40,
            left: 0,
            right: 0,
        },
        max_height: Some(180),
        ..fast(VideoEncoder::X265)
    };
    let request = request(&env, encode, 90.0);
    let outcome = target_quality::find_crf(&request, &TargetControl::default(), &mut |_| {})
        .expect("search runs");
    assert!(outcome.best.vmaf >= 90.0);
}

#[test]
fn a_size_limit_and_a_cancel_end_the_search() {
    let Some(env) = env("limit", "libx265") else {
        return;
    };
    let mut request = request(&env, fast(VideoEncoder::X265), 90.0);
    request.max_size_percent = Some(0.01);
    let error =
        target_quality::find_crf(&request, &TargetControl::default(), &mut |_| {}).unwrap_err();
    assert!(matches!(error, TargetError::TooLarge { .. }), "{error}");

    let control = TargetControl::default();
    let error = target_quality::find_crf(&request, &control, &mut |update| {
        if matches!(update.stage, TargetStage::Testing { .. }) {
            control.cancel();
        }
    })
    .unwrap_err();
    assert_eq!(error, TargetError::Cancelled);
}

fn queue(env: &Env, vmaf: f32, max_size_percent: Option<u32>) -> QueueSpec {
    let encode = VideoEncode {
        rate: RateControl::TargetVmaf {
            vmaf,
            max_size_percent,
        },
        ..fast(VideoEncoder::X265)
    };
    let request = request(env, encode, f64::from(vmaf));
    QueueSpec {
        jobs: vec![JobSpec {
            execution: None,
            id: 7,
            input: request.input,
            output: env.directory.join("out.mkv"),
            metadata: request.metadata,
            settings: request.settings,
        }],
        tools: request.tools,
        encoders: request.encoders,
        remux_engine: RemuxEngine::Ffmpeg,
        existing: Default::default(),
        dry_run: false,
        parallel_jobs: 1,
        keep_source_dates: false,
    }
}

fn report(events: &[WorkerEvent]) -> &JobReport {
    events
        .iter()
        .find_map(|event| match event {
            WorkerEvent::JobFinished { report, .. } => Some(report.as_ref()),
            _ => None,
        })
        .expect("a report")
}

#[test]
fn a_queue_job_encodes_at_the_crf_it_found() {
    let Some(env) = env("queue", "libx265") else {
        return;
    };
    let events = worker::run_queue_blocking(queue(&env, 90.0, None));
    let report = report(&events);
    assert_eq!(report.error, None);
    let target = report.target.as_ref().expect("the search is reported");
    let command = events
        .iter()
        .find_map(|event| match event {
            WorkerEvent::Command { display, .. } => Some(display.clone()),
            _ => None,
        })
        .expect("a command");
    assert!(
        command.contains(&format!("-crf {} ", target.best.crf)),
        "{command}"
    );
    assert!(env.directory.join("out.mkv").is_file());
    let notes = events.iter().filter(|event| {
        matches!(event, WorkerEvent::JobNote { text, .. }
            if text.starts_with("VMAF 90: test"))
    });
    assert!(notes.count() > 0);
}

#[test]
fn a_queue_job_over_the_size_limit_writes_no_file() {
    let Some(env) = env("queue-limit", "libx265") else {
        return;
    };
    let events = worker::run_queue_blocking(queue(&env, 98.0, Some(1)));
    let error = report(&events).error.clone().expect("the job fails");
    assert!(error.contains("above the limit of 1%"), "{error}");
    // What was tested is known although the search came to nothing.
    let tested = events.iter().any(
        |event| matches!(event, WorkerEvent::JobLog { text, .. } if text.contains("scores VMAF")),
    );
    assert!(tested);
    assert!(!env.directory.join("out.mkv").exists());
}

#[test]
fn stopping_a_job_ends_its_search() {
    let Some(env) = env("queue-stop", "libx265") else {
        return;
    };
    let control = WorkerControl::default();
    let (sender, receiver) = mpsc::channel();
    worker::start_queue(
        queue(&env, 90.0, None),
        control.clone(),
        sender,
        Arc::new(|| {}),
    );
    let mut last = FileStatus::Pending;
    for event in receiver {
        match event {
            WorkerEvent::JobUpdated { status, .. } => last = status,
            WorkerEvent::JobNote { text, .. } if text.contains("test 1") => control.stop_job(7),
            _ => {}
        }
    }
    assert_eq!(last, FileStatus::Cancelled);
    assert!(control.wait_until_idle(Duration::from_secs(5)));
    assert!(!env.directory.join("out.mkv").exists());
}

/// A plain CRF job that asks for a score, with filters that change what the picture shows.
fn scored_queue(env: &Env) -> QueueSpec {
    let mut spec = queue(env, 90.0, None);
    let settings = &mut spec.jobs[0].settings;
    settings.score_output = true;
    let VideoSettings::Encode(encode) = &mut settings.video else {
        panic!("an encode");
    };
    encode.rate = RateControl::Native(20.0);
    encode.crop = Crop::Custom {
        top: 16,
        bottom: 16,
        left: 32,
        right: 32,
    };
    encode.flip_horizontal = true;
    spec
}

#[test]
fn a_finished_file_is_scored_against_its_filtered_source() {
    let Some(env) = env("score", "libx265") else {
        return;
    };
    let events = worker::run_queue_blocking(scored_queue(&env));
    let report = report(&events);
    assert_eq!(report.error, None);
    let quality = report.quality.as_ref().expect("a score");
    let vmaf = quality.vmaf.expect("a VMAF score");
    // Against the unfiltered source the flipped picture would score close to 0.
    assert!(vmaf.mean > 90.0, "{vmaf:?}");
    assert!(vmaf.p1 <= vmaf.p25 && vmaf.p25 <= vmaf.p75, "{vmaf:?}");
    // Matroska's rounded timestamps can end the comparison one frame early.
    let frames = report.frames.expect("a frame count") as usize;
    assert!(
        (frames - 1..=frames).contains(&quality.frames),
        "{quality:?}"
    );
}

#[test]
fn stopping_while_scoring_keeps_the_finished_file() {
    let Some(env) = env("score-stop", "libx265") else {
        return;
    };
    let control = WorkerControl::default();
    let (sender, receiver) = mpsc::channel();
    worker::start_queue(scored_queue(&env), control.clone(), sender, Arc::new(|| {}));
    let mut last = FileStatus::Pending;
    let mut quality = None;
    for event in receiver {
        match event {
            WorkerEvent::JobUpdated { status, .. } => last = status,
            WorkerEvent::JobNote { text, .. } if text.starts_with("Scoring") => {
                control.stop_job(7);
            }
            WorkerEvent::JobFinished { report, .. } => quality = Some(report.quality.is_some()),
            _ => {}
        }
    }
    assert_eq!((last, quality), (FileStatus::Success, Some(false)));
    assert!(env.directory.join("out.mkv").is_file());
}

#[test]
fn stopping_the_queue_while_scoring_counts_as_a_stopped_queue() {
    let Some(env) = env("score-queue-stop", "libx265") else {
        return;
    };
    let control = WorkerControl::default();
    let (sender, receiver) = mpsc::channel();
    worker::start_queue(scored_queue(&env), control.clone(), sender, Arc::new(|| {}));
    let mut last = FileStatus::Pending;
    let mut stopped = None;
    for event in receiver {
        match event {
            WorkerEvent::JobUpdated { status, .. } => last = status,
            WorkerEvent::JobNote { text, .. } if text.starts_with("Scoring") => control.stop(),
            WorkerEvent::BatchFinished { cancelled, .. } => stopped = Some(cancelled),
            _ => {}
        }
    }
    // The file is complete, but jobs added meanwhile must not start.
    assert_eq!((last, stopped), (FileStatus::Success, Some(true)));
}

#[test]
fn the_size_limit_counts_the_audio() {
    let Some(env) = env("audio-limit", "libx265") else {
        return;
    };
    let mut request = request(&env, fast(VideoEncoder::X265), 90.0);
    request.settings.audio.codec = AudioChoice::Flac;
    let source = fs::metadata(&request.input).expect("the source").len() as f64;
    let mut run = |limit| {
        request.max_size_percent = limit;
        target_quality::find_crf(&request, &TargetControl::default(), &mut |_| {})
    };
    let video = run(None).unwrap().best.predicted_bytes as f64 * 100.0 / source;
    // Room for the video and next to nothing else.
    let error = run(Some(video + 0.1)).unwrap_err();
    let TargetError::TooLarge { percent, .. } = error else {
        panic!("{error:?}");
    };
    assert!(percent > video + 0.1, "{percent} {video}");
    assert!(run(Some(percent + 1.0)).is_ok());
}

#[test]
fn the_size_limit_counts_the_silence_that_aligns_late_audio() {
    let Some(env) = env("aligned-audio", "libx265") else {
        return;
    };
    let mut request = request(&env, fast(VideoEncoder::X265), 90.0);
    // The same video with audio that starts after 1.5 of its 2 seconds.
    let late = env.directory.join("late.mkv");
    let output = tools::command(&env.tools.ffmpeg.as_ref().unwrap().path)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(&request.input)
        .args(["-itsoffset", "1.5", "-f", "lavfi"])
        .args(["-i", "sine=duration=0.5"])
        .args(["-map", "0:v", "-map", "1:a", "-c:v", "copy"])
        .arg(&late)
        .output()
        .expect("ffmpeg runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let ffprobe = &env.tools.ffprobe.as_ref().unwrap().path;
    request.metadata = mkv::read_metadata(None, Some(ffprobe), &late).expect("metadata");
    request.input = late;
    // Constant bit rate, so silence takes as much space as sound.
    request.settings.audio.codec = AudioChoice::Ac3;
    // No room at all: the error names the predicted size.
    request.max_size_percent = Some(0.1);
    let mut percent = |align| {
        request.settings.align_av_start = align;
        match target_quality::find_crf(&request, &TargetControl::default(), &mut |_| {}) {
            Err(TargetError::TooLarge { percent, .. }) => percent,
            other => panic!("{other:?}"),
        }
    };
    let source = fs::metadata(env.directory.join("late.mkv")).unwrap().len() as f64;
    let (as_it_is, aligned) = (percent(false), percent(true));
    let added = (aligned - as_it_is) / 100.0 * source;
    println!("alignment adds {added:.0} bytes");
    // 1.5 s of AC-3 at 128 kbit/s or more.
    assert!(added > 20_000.0, "{as_it_is} {aligned} {added}");
}
