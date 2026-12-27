//! What a job reports while it runs and once it has ended.

use std::path::PathBuf;
use std::time::SystemTime;

use crate::metrics::FileSummary;
use crate::mkv::MediaMetadata;
use crate::target_quality::TargetOutcome;

use super::RemuxEngine;

/// One progress reading of a running job.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct JobProgress {
    /// Progress of the whole job, all passes included.
    pub percent: u32,
    pub fps: Option<f64>,
    /// Encoding speed relative to playback (2.0 is twice as fast).
    pub speed: Option<f64>,
    /// Time left for the whole job, passes still to come included.
    pub eta_seconds: Option<f64>,
    /// Frames written by the current pass.
    pub frame: Option<u64>,
    /// Output size so far. `None` during analysis passes and for MKVToolNix.
    pub output_bytes: Option<u64>,
    /// How far the current pass is, from 0 to 1.
    pub pass_fraction: Option<f64>,
    /// The current pass, counted from 1.
    pub pass: u32,
    pub passes: u32,
}

impl JobProgress {
    /// The size the output is heading for, once enough is written to tell. Early readings say
    /// little: the encoder and the muxer hold back seconds of video before they write any.
    pub fn expected_bytes(&self) -> Option<u64> {
        let fraction = self.pass_fraction.filter(|fraction| *fraction >= 0.05)?;
        let bytes = self.output_bytes.filter(|bytes| *bytes >= 500_000)?;
        Some((bytes as f64 / fraction.min(1.0)) as u64)
    }
}

/// What a started job did: sizes, times and speeds, and the media before and after.
#[derive(Clone, Debug)]
pub struct JobReport {
    pub input: PathBuf,
    /// The file the job wrote, after any rename to avoid an existing file.
    pub output: PathBuf,
    pub engine: Option<RemuxEngine>,
    pub dry_run: bool,
    pub started: SystemTime,
    pub finished: SystemTime,
    /// Time the job took, analysis and every pass included.
    pub elapsed_seconds: f64,
    pub passes: u32,
    pub input_bytes: Option<u64>,
    /// Size of the finished file; `None` when the job wrote none.
    pub output_bytes: Option<u64>,
    /// Frames, speed and frame rate of the pass that wrote the output.
    pub frames: Option<u64>,
    pub average_fps: Option<f64>,
    pub average_speed: Option<f64>,
    pub source: MediaMetadata,
    /// The finished file, probed.
    pub result: Option<MediaMetadata>,
    /// How the CRF was found, for a job with a VMAF target.
    pub target: Option<TargetOutcome>,
    /// VMAF of the whole finished file, for a job that asked for it.
    pub quality: Option<FileSummary>,
    pub warnings: Vec<String>,
    /// Why the job failed or stopped.
    pub error: Option<String>,
}

impl JobReport {
    pub(super) fn new(input: PathBuf, output: PathBuf, dry_run: bool) -> Self {
        let now = SystemTime::now();
        Self {
            input_bytes: std::fs::metadata(&input).ok().map(|file| file.len()),
            input,
            output,
            engine: None,
            dry_run,
            started: now,
            finished: now,
            elapsed_seconds: 0.0,
            passes: 0,
            output_bytes: None,
            frames: None,
            average_fps: None,
            average_speed: None,
            source: MediaMetadata::default(),
            result: None,
            target: None,
            quality: None,
            warnings: Vec::new(),
            error: None,
        }
    }

    /// Output size as a share of the source size (0.31 is 31% of the original).
    pub fn size_ratio(&self) -> Option<f64> {
        let input = self.input_bytes.filter(|bytes| *bytes > 0)?;
        Some(self.output_bytes? as f64 / input as f64)
    }

    /// Overall bit rate of the source file in bits per second.
    pub fn input_bitrate(&self) -> Option<f64> {
        bitrate(self.input_bytes, self.source.duration)
    }

    /// Overall bit rate of the finished file in bits per second.
    pub fn output_bitrate(&self) -> Option<f64> {
        let duration = self.result.as_ref().and_then(|result| result.duration);
        bitrate(self.output_bytes, duration.or(self.source.duration))
    }
}

fn bitrate(bytes: Option<u64>, duration: Option<f64>) -> Option<f64> {
    let duration = duration.filter(|duration| duration.is_finite() && *duration > 0.0)?;
    Some(bytes? as f64 * 8.0 / duration)
}
