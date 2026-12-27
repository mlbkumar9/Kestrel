//! Real-FFmpeg checks for the target-VMAF search. Every test skips (and says so) when FFmpeg,
//! FFprobe, libvmaf or the needed encoder is missing.

use kestrel_core::encoders::EncoderSet;
use kestrel_core::mkv;
use kestrel_core::target_quality::{
    self, TargetControl, TargetError, TargetProgress, TargetRequest, TargetStage,
};
use kestrel_core::tools::{self, Toolchain};
use kestrel_core::transcode::{Crop, JobSettings, VideoEncode, VideoEncoder, VideoSettings};
use std::fs;
use std::path::PathBuf;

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
