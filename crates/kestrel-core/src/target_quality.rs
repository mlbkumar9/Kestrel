//! Target VMAF: finds the CRF that reaches a wanted VMAF score, for x265 and SVT-AV1.
//!
//! Short samples spread over the source are saved losslessly with the job's filters applied.
//! Each round encodes the samples at one CRF with the job's encoder settings and scores them
//! against those lossless copies, so cropping, scaling and denoising do not count as quality
//! loss. The scores steer the next CRF until the highest one that meets the target is known.

use crate::analysis;
use crate::encoders::EncoderSet;
use crate::metrics::{self, MetricsControl, MetricsError, MetricsSettings};
use crate::mkv::MediaMetadata;
use crate::preview::{self, PreviewControl, PreviewError};
use crate::subtitles::{absolute_path, prepare_text_subtitle};
use crate::tools::Toolchain;
use crate::transcode::audio::plan_audio;
use crate::transcode::{
    AudioSettings, JobSettings, RateControl, Segment, SubtitleSettings, VideoEncode, VideoEncoder,
    VideoSettings, build_ffmpeg_segment_arguments, fps_mode, is_text_subtitle,
    selected_burn_in_subtitle, video_filter_chain_at,
};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Target offered first.
pub const DEFAULT_TARGET: f64 = 95.0;
/// Targets the search accepts.
pub const TARGET_RANGE: std::ops::RangeInclusive<f64> = 50.0..=99.0;
/// Largest predicted size, in percent of the source, offered first.
pub const DEFAULT_MAX_SIZE_PERCENT: f64 = 80.0;

/// Length of one sample.
const SAMPLE_SECONDS: f64 = 10.0;
const MIN_SAMPLES: usize = 3;
const MAX_SAMPLES: usize = 5;
/// One more sample for each stretch of this length.
const SECONDS_PER_SAMPLE: f64 = 12.0 * 60.0;
/// A score this far above the target ends the search.
const TOLERANCE: f64 = 0.25;
/// How far under the target the best score may be for the search to look for a peak.
const PEAK_MARGIN: f64 = 0.5;
/// The same while CRF values at least [`WIDE_GAP`] apart next to the best score are untested: a
/// higher peak can hide between them.
const WIDE_GAP_MARGIN: f64 = 2.0;
const WIDE_GAP: f64 = 8.0;
/// CRF values tried at most.
const MAX_ROUNDS: usize = 8;

/// CRF values an encoder is searched over.
#[derive(Clone, Copy, Debug, PartialEq)]
struct CrfScale {
    /// Best quality.
    min: f64,
    /// Smallest file.
    max: f64,
    step: f64,
    /// First value tried.
    start: f64,
    /// VMAF points lost per CRF step of 1, used until two scores are known.
    slope: f64,
}

impl CrfScale {
    fn of(encoder: &VideoEncoder) -> Option<Self> {
        match encoder {
            VideoEncoder::X265 => Some(Self {
                min: 8.0,
                max: 40.0,
                step: 0.5,
                start: 23.0,
                slope: 1.0,
            }),
            VideoEncoder::SvtAv1 => Some(Self {
                min: 8.0,
                max: 63.0,
                step: 1.0,
                start: 32.0,
                slope: 0.35,
            }),
            _ => None,
        }
    }

    fn last_index(&self) -> i32 {
        ((self.max - self.min) / self.step).round() as i32
    }

    fn crf(&self, index: i32) -> f64 {
        self.min + f64::from(index) * self.step
    }

    fn index(&self, crf: f64) -> i32 {
        (((crf - self.min) / self.step).round() as i32).clamp(0, self.last_index())
    }
}

/// Whether the target-VMAF search can drive this encoder.
pub fn supports(encoder: &VideoEncoder) -> bool {
    CrfScale::of(encoder).is_some()
}

/// The CRF the search tries first, used where a job is encoded without a search.
pub fn starting_crf(encoder: &VideoEncoder) -> Option<f64> {
    CrfScale::of(encoder).map(|scale| scale.start)
}

/// The samples encoded at one CRF.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Probe {
    pub crf: f64,
    pub vmaf: f64,
    /// Video size of the whole file at this CRF, scaled up from the samples.
    pub predicted_bytes: u64,
    /// Time the whole encode would take, scaled up from the samples.
    pub predicted_time: Duration,
}

/// Highest CRF that reached the target, with every probe in the order it ran.
#[derive(Clone, Debug, PartialEq)]
pub struct TargetOutcome {
    pub target: f64,
    pub best: Probe,
    pub probes: Vec<Probe>,
    /// VMAF model that scored the samples.
    pub model: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TargetError {
    Cancelled,
    /// Every CRF tested stays under the target.
    Unreachable {
        target: f64,
        /// The highest score seen.
        best: Probe,
    },
    /// The target needs a file larger than the limit.
    TooLarge {
        best: Probe,
        percent: f64,
        limit: f64,
    },
    Failed(String),
}

impl From<String> for TargetError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

impl From<PreviewError> for TargetError {
    fn from(error: PreviewError) -> Self {
        match error {
            PreviewError::Cancelled => Self::Cancelled,
            PreviewError::Failed(message) => Self::Failed(message),
        }
    }
}

impl From<MetricsError> for TargetError {
    fn from(error: MetricsError) -> Self {
        match error {
            MetricsError::Cancelled => Self::Cancelled,
            MetricsError::Failed(message) => Self::Failed(message),
        }
    }
}

impl std::fmt::Display for TargetError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => formatter.write_str("Cancelled"),
            Self::Unreachable { target, best } => write!(
                formatter,
                "VMAF {target} is out of reach: the samples score {:.1} at CRF {}. Lower the \
                 target or choose a slower preset",
                best.vmaf, best.crf
            ),
            Self::TooLarge {
                best,
                percent,
                limit,
            } => write!(
                formatter,
                "Reaching VMAF {:.1} (CRF {}) would take about {percent:.0}% of the source size, \
                 above the limit of {limit:.0}%",
                best.vmaf, best.crf
            ),
            Self::Failed(message) => formatter.write_str(message),
        }
    }
}

/// What the search is doing; `fraction` (0..=1) covers the current stage only.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TargetProgress {
    pub stage: TargetStage,
    pub fraction: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TargetStage {
    /// Saving the lossless samples.
    Sampling,
    /// Encoding and scoring the samples at `crf`; `round` counts from 1.
    Testing { round: usize, crf: f64 },
    /// The test of one CRF has ended.
    Tested(Probe),
}

/// The setting in the encoder's advanced options that would replace the CRF being searched for.
pub fn rate_override(advanced_options: &str) -> Option<&str> {
    const RATE_KEYS: [&str; 9] = [
        "crf", "qp", "rc", "bitrate", "tbr", "lossless", "cqp", "q", "pass",
    ];
    advanced_options
        .trim()
        .split(':')
        .map(|pair| pair.split('=').next().unwrap_or_default())
        .find(|key| RATE_KEYS.contains(&key.to_ascii_lowercase().as_str()))
}

/// Lets another thread stop a running search.
#[derive(Debug, Default)]
pub struct TargetControl {
    encode: PreviewControl,
    pub(crate) score: MetricsControl,
}

impl TargetControl {
    pub fn cancel(&self) {
        self.encode.cancel();
        self.score.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.encode.is_cancelled()
    }
}

/// Everything a search needs; owned so it can move to a worker thread.
#[derive(Clone, Debug)]
pub struct TargetRequest {
    pub tools: Toolchain,
    pub encoders: EncoderSet,
    pub input: PathBuf,
    pub metadata: MediaMetadata,
    /// The job; its rate control is ignored.
    pub settings: JobSettings,
    pub target: f64,
    /// Largest predicted size, audio included, in percent of the source file; `None` sets no limit.
    pub max_size_percent: Option<f64>,
}

/// Stretches of the source to test: the middle of equal parts, or everything when the source is
/// barely longer than the samples together.
pub fn plan_samples(duration: f64) -> Vec<Segment> {
    if !duration.is_finite() || duration <= 0.0 {
        return Vec::new();
    }
    let count = ((duration / SECONDS_PER_SAMPLE).ceil() as usize).clamp(MIN_SAMPLES, MAX_SAMPLES);
    if duration <= SAMPLE_SECONDS * count as f64 * 1.5 {
        return vec![Segment {
            start_seconds: 0.0,
            length_seconds: duration,
        }];
    }
    let part = duration / count as f64;
    (0..count)
        .map(|index| Segment {
            start_seconds: part * (index as f64 + 0.5) - SAMPLE_SECONDS / 2.0,
            length_seconds: SAMPLE_SECONDS,
        })
        .collect()
}

/// Looks for the highest CRF whose score is at least `target`. `probe` tests one CRF; a result
/// that does not `fit` the size limit is not accepted while a smaller one may still do.
fn search(
    scale: CrfScale,
    target: f64,
    fits: impl Fn(&Probe) -> bool,
    mut probe: impl FnMut(usize, f64) -> Result<Probe, TargetError>,
) -> Result<(Probe, Vec<Probe>), TargetError> {
    let mut probes: Vec<Probe> = Vec::new();
    let mut tested: BTreeMap<i32, Probe> = BTreeMap::new();
    let mut index = scale.index(scale.start);
    // Doubles while only one side is known, so a curve flatter than expected is still crossed.
    let mut stride = 1;
    for round in 1..=MAX_ROUNDS {
        let result = probe(round, scale.crf(index))?;
        probes.push(result);
        tested.insert(index, result);
        if result.vmaf >= target
            && ((result.vmaf - target <= TOLERANCE && fits(&result)) || index == scale.last_index())
        {
            break;
        }
        // Highest index that met the target, and the lowest above it that missed.
        let pass = tested
            .iter()
            .rev()
            .find(|(_, probe)| probe.vmaf >= target)
            .map(|(index, probe)| (*index, *probe));
        let miss = tested
            .iter()
            .find(|(index, probe)| probe.vmaf < target && pass.is_none_or(|(low, _)| **index > low))
            .map(|(index, probe)| (*index, *probe));
        index = match (pass, miss) {
            (Some((low, _)), Some((high, _))) if high - low <= 1 => break,
            (Some((low, above)), Some((high, below))) => {
                let share = (above.vmaf - target) / (above.vmaf - below.vmaf);
                let guess = f64::from(low) + share * f64::from(high - low);
                (guess.round() as i32).clamp(low + 1, high - 1)
            }
            // One side is unknown: step past the estimate so the next probe likely brackets.
            (Some((low, above)), None) => {
                let steps = (above.vmaf - target) / scale.slope / scale.step * 1.2;
                let steps = (steps.ceil() as i32).max(stride);
                stride = steps * 2;
                (low + steps).min(scale.last_index())
            }
            (None, Some((0, _))) => match near_miss(&tested, target, scale.step) {
                Some(next) => next,
                None => break,
            },
            (None, Some((high, below))) => {
                let steps = (target - below.vmaf) / scale.slope / scale.step * 1.2;
                let steps = (steps.ceil() as i32).max(stride);
                stride = steps * 2;
                (high - steps).max(0)
            }
            (None, None) => unreachable!("every round sets one side"),
        };
    }
    if let Some(best) = tested.values().rev().find(|probe| probe.vmaf >= target) {
        return Ok((*best, probes));
    }
    match highest_score(&tested) {
        Some((_, best)) => Err(TargetError::Unreachable { target, best }),
        None => Err(TargetError::Failed("No CRF was tested".to_owned())),
    }
}

fn highest_score(tested: &BTreeMap<i32, Probe>) -> Option<(i32, Probe)> {
    tested
        .iter()
        .max_by(|a, b| a.1.vmaf.total_cmp(&b.1.vmaf))
        .map(|(index, probe)| (*index, *probe))
}

/// Where to look once even the lowest CRF missed. SVT-AV1 can score best a few steps above it,
/// so a target a little over the best score is tried next to that score: in the middle of the
/// wider gap beside it, the lower one when both are the same.
fn near_miss(tested: &BTreeMap<i32, Probe>, target: f64, step: f64) -> Option<i32> {
    let (peak, best) = highest_score(tested)?;
    let below = tested.range(..peak).next_back().map(|(index, _)| *index);
    let above = tested.range(peak + 1..).next().map(|(index, _)| *index);
    let next = [above, below]
        .into_iter()
        .flatten()
        .max_by_key(|other| (other - peak).abs())?;
    let gap = (next - peak).abs();
    let margin = if f64::from(gap) * step >= WIDE_GAP {
        WIDE_GAP_MARGIN
    } else {
        PEAK_MARGIN
    };
    (gap > 1 && target - best.vmaf <= margin).then_some((next + peak) / 2)
}

static NEXT_SEARCH: AtomicUsize = AtomicUsize::new(0);

/// Folder of one search, removed with everything in it when the search ends.
struct Scratch(PathBuf);

impl Scratch {
    fn create() -> Result<Self, String> {
        let id = NEXT_SEARCH.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("kestrel-target-{}-{id}", std::process::id()));
        preview::create_private_directory(&path)
            .map_err(|error| format!("Could not create {}: {error}", path.display()))?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Arguments that save `segment` losslessly (FFV1) with the job's video filters applied.
fn sample_arguments(
    input: &Path,
    output: &Path,
    metadata: &MediaMetadata,
    settings: &JobSettings,
    text_burn_in_file: Option<&str>,
    segment: Segment,
) -> Result<Vec<OsString>, String> {
    let filters = video_filter_chain_at(
        input,
        metadata,
        settings,
        text_burn_in_file,
        segment.start_seconds,
    )?;
    let mut arguments: Vec<OsString> = vec![
        "-ss".into(),
        format!("{:.3}", segment.start_seconds).into(),
        "-i".into(),
        input.as_os_str().to_owned(),
        "-map".into(),
        "0:v:0".into(),
    ];
    if !filters.is_empty() {
        arguments.extend(["-vf".into(), filters.join(",").into()]);
    }
    if let VideoSettings::Encode(encode) = &settings.video
        && let Some(mode) = fps_mode(encode)
    {
        arguments.extend(["-fps_mode".into(), mode.into()]);
    }
    arguments.extend(
        [
            "-an",
            "-sn",
            "-dn",
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
            "-c:v",
            "ffv1",
            "-level",
            "3",
            "-g",
            "1",
            "-slices",
            "4",
            "-progress",
            "pipe:1",
            "-nostats",
            "-y",
            "-f",
            "matroska",
            "-t",
        ]
        .map(OsString::from),
    );
    arguments.push(format!("{:.3}", segment.length_seconds).into());
    arguments.push(output.as_os_str().to_owned());
    Ok(arguments)
}

/// Job settings and metadata for encoding a sample: the same encoder settings at `crf`, without
/// the filters the sample already carries and without any other stream.
fn sample_job(
    metadata: &MediaMetadata,
    encode: &VideoEncode,
    crf: f64,
) -> (MediaMetadata, JobSettings) {
    let mut metadata = MediaMetadata {
        audio_tracks: Vec::new(),
        subtitle_tracks: Vec::new(),
        has_chapters: false,
        ..metadata.clone()
    };
    if let Some(video) = &mut metadata.video {
        video.interlaced = Some(false);
        // An HDR source only gets here when the filters tone-mapped it.
        video.hdr = false;
        video.hlg = false;
    }
    let video = VideoEncode {
        encoder: encode.encoder.clone(),
        rate: RateControl::Native(crf as f32),
        speed: encode.speed,
        ten_bit: encode.ten_bit,
        encoder_preset: encode.encoder_preset.clone(),
        tune: encode.tune.clone(),
        profile: encode.profile.clone(),
        level: encode.level.clone(),
        fast_decode: encode.fast_decode,
        advanced_options: encode.advanced_options.clone(),
        deinterlace: crate::transcode::Deinterlace::Off,
        ..VideoEncode::default()
    };
    let settings = JobSettings {
        video: VideoSettings::Encode(video),
        audio: AudioSettings::default(),
        subtitles: SubtitleSettings {
            include: false,
            ..SubtitleSettings::default()
        },
        keep_chapters: false,
        keep_metadata: false,
        keep_attachments: false,
        ..JobSettings::default()
    };
    (metadata, settings)
}

/// Bytes the job's audio takes for the whole file, scaled up from the same parts of the source as
/// the video samples.
#[allow(clippy::too_many_arguments)]
fn audio_bytes(
    ffmpeg: &Path,
    input: &Path,
    scratch: &Path,
    metadata: &MediaMetadata,
    settings: &JobSettings,
    encoders: &EncoderSet,
    segments: &[Segment],
    control: &TargetControl,
) -> Result<u64, TargetError> {
    let VideoSettings::Encode(encode) = &settings.video else {
        return Ok(0);
    };
    if plan_audio(metadata, settings)?.is_empty() {
        return Ok(0);
    }
    let (_, mut audio_job) = sample_job(metadata, encode, 0.0);
    audio_job.audio = settings.audio.clone();
    audio_job.container = settings.container;
    // Fills a late start with silence, which takes space too.
    audio_job.align_av_start = settings.align_av_start;
    let output = scratch.join("audio.mkv");
    let mut bytes = 0;
    let mut measured = 0.0;
    for segment in segments {
        let mut arguments = build_ffmpeg_segment_arguments(
            input, &output, metadata, &audio_job, encoders, None, *segment,
        )?;
        arguments.insert(arguments.len() - 1, "-vn".into());
        preview::encode(
            ffmpeg,
            &arguments,
            segment.length_seconds,
            &control.encode,
            &mut |_| {},
        )?;
        bytes += std::fs::metadata(&output)
            .map(|file| file.len())
            .map_err(|error| format!("The audio sample is missing: {error}"))?;
        measured += segment.length_seconds;
    }
    let whole = metadata.duration.unwrap_or(measured) / measured;
    Ok((bytes as f64 * whole).round() as u64)
}

/// Finds the CRF for the job in `request`. Image subtitles burned into the picture are left out
/// of the samples. Blocking: call from a worker thread.
pub fn find_crf(
    request: &TargetRequest,
    control: &TargetControl,
    progress: &mut dyn FnMut(TargetProgress),
) -> Result<TargetOutcome, TargetError> {
    if !TARGET_RANGE.contains(&request.target) {
        return Err(TargetError::Failed(format!(
            "The VMAF target must be between {} and {}",
            TARGET_RANGE.start(),
            TARGET_RANGE.end()
        )));
    }
    let ffmpeg = request
        .tools
        .ffmpeg
        .as_ref()
        .map(|tool| tool.path.clone())
        .ok_or_else(|| "FFmpeg was not found".to_owned())?;
    let input = absolute_path(&request.input)?;
    let source_bytes = std::fs::metadata(&input)
        .map(|file| file.len())
        .map_err(|error| format!("Could not read the source: {error}"))?;
    let duration = request
        .metadata
        .duration
        .filter(|duration| duration.is_finite() && *duration > 0.0)
        .ok_or_else(|| "The source duration is unavailable".to_owned())?;
    let (metadata, mut settings) =
        analysis::resolve_automatic_settings(&ffmpeg, &input, &request.metadata, &request.settings)
            .and_then(|(metadata, settings)| {
                crate::transcode::resolve_job_settings(&settings, &request.encoders)
                    .map(|settings| (metadata, settings))
            })?;
    for track in &mut settings.subtitles.external {
        track.path = absolute_path(&track.path)?;
    }
    let VideoSettings::Encode(encode) = settings.video.clone() else {
        return Err(TargetError::Failed(
            "A VMAF target needs a video encoder".to_owned(),
        ));
    };
    let scale = CrfScale::of(&encode.encoder).ok_or_else(|| {
        format!(
            "A VMAF target is available for x265 and SVT-AV1, not {}",
            encode.encoder.label()
        )
    })?;
    if let Some(key) = rate_override(&encode.advanced_options) {
        return Err(TargetError::Failed(format!(
            "Remove \"{key}\" from the advanced options: it would replace the CRF that a VMAF \
             target looks for"
        )));
    }
    if metadata.video.as_ref().is_some_and(|video| video.hdr) && !encode.tone_map_to_sdr {
        return Err(TargetError::Failed(
            "A VMAF target works on SDR video only; turn on tone mapping or choose a CRF"
                .to_owned(),
        ));
    }

    let prepared = selected_burn_in_subtitle(&metadata, &settings)
        .filter(|(_, track)| is_text_subtitle(&track.codec_id))
        .map(|(_, track)| {
            let index = track
                .ffprobe_index
                .ok_or_else(|| "Subtitle stream index is unavailable".to_owned())?;
            prepare_text_subtitle(&ffmpeg, &input, index)
        })
        .transpose()?;

    let scratch = Scratch::create()?;
    let segments = plan_samples(duration);
    let count = segments.len() as f64;
    let sampled: f64 = segments.iter().map(|segment| segment.length_seconds).sum();
    // Only the size limit needs to know what the audio adds.
    let audio = match request.max_size_percent {
        Some(_) => audio_bytes(
            &ffmpeg,
            &input,
            &scratch.0,
            &metadata,
            &settings,
            &request.encoders,
            &segments,
            control,
        )?,
        None => 0,
    };
    let size_percent =
        |probe: &Probe| (probe.predicted_bytes + audio) as f64 * 100.0 / source_bytes.max(1) as f64;
    let fits = |probe: &Probe| {
        request
            .max_size_percent
            .is_none_or(|limit| size_percent(probe) <= limit)
    };
    let mut samples = Vec::with_capacity(segments.len());
    for (index, segment) in segments.into_iter().enumerate() {
        let path = scratch.0.join(format!("sample-{index}.mkv"));
        let arguments = sample_arguments(
            &input,
            &path,
            &metadata,
            &settings,
            prepared.as_ref().map(|subtitle| subtitle.filename()),
            segment,
        )?;
        preview::encode(
            &ffmpeg,
            &arguments,
            segment.length_seconds,
            &control.encode,
            &mut |percent| {
                progress(TargetProgress {
                    stage: TargetStage::Sampling,
                    fraction: (index as f64 + f64::from(percent) / 100.0) / count,
                });
            },
        )?;
        samples.push((path, segment.length_seconds));
    }

    let mut model = String::new();
    let (best, probes) = search(scale, request.target, fits, |round, crf| {
        let stage = TargetStage::Testing { round, crf };
        let (metadata, settings) = sample_job(&metadata, &encode, crf);
        let encoded = scratch.0.join("encoded.mkv");
        let mut bytes = 0;
        let mut elapsed = Duration::ZERO;
        let mut score = 0.0;
        let mut frames = 0;
        for (index, (sample, length)) in samples.iter().enumerate() {
            let mut report = |fraction: f64| {
                progress(TargetProgress {
                    stage,
                    fraction: (index as f64 + fraction) / count,
                });
            };
            let arguments = build_ffmpeg_segment_arguments(
                sample,
                &encoded,
                &metadata,
                &settings,
                &request.encoders,
                None,
                Segment {
                    start_seconds: 0.0,
                    length_seconds: *length,
                },
            )?;
            let started = Instant::now();
            preview::encode(
                &ffmpeg,
                &arguments,
                *length,
                &control.encode,
                &mut |percent| report(f64::from(percent) / 200.0),
            )?;
            elapsed += started.elapsed();
            bytes += std::fs::metadata(&encoded)
                .map(|file| file.len())
                .map_err(|error| format!("The test encode is missing: {error}"))?;

            let scoring = MetricsSettings {
                psnr: false,
                ssim: false,
                xpsnr: false,
                ..MetricsSettings::new(sample.clone(), vec![encoded.clone()])
            };
            let outcome =
                metrics::run_metrics(&request.tools, &scoring, &control.score, &mut |update| {
                    report(0.5 + update.overall() / 2.0);
                })?;
            let summary = outcome
                .files
                .into_iter()
                .next()
                .ok_or_else(|| "The test encode was not measured".to_owned())?
                .outcome?
                .summary;
            let vmaf = summary
                .vmaf
                .ok_or_else(|| "The test encode has no VMAF score".to_owned())?;
            score += vmaf.mean * summary.frames as f64;
            frames += summary.frames;
            model = summary.model.unwrap_or_default();
        }
        let whole = duration / sampled;
        let probe = Probe {
            crf,
            vmaf: score / frames.max(1) as f64,
            predicted_bytes: (bytes as f64 * whole).round() as u64,
            predicted_time: elapsed.mul_f64(whole),
        };
        progress(TargetProgress {
            stage: TargetStage::Tested(probe),
            fraction: 1.0,
        });
        Ok(probe)
    })?;

    if let Some(limit) = request.max_size_percent {
        let percent = size_percent(&best);
        if percent > limit {
            return Err(TargetError::TooLarge {
                best,
                percent,
                limit,
            });
        }
    }
    Ok(TargetOutcome {
        target: request.target,
        best,
        probes,
        model,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcode::FrameRateMode;

    fn probe(crf: f64, vmaf: f64) -> Probe {
        Probe {
            crf,
            vmaf,
            predicted_bytes: 0,
            predicted_time: Duration::ZERO,
        }
    }

    fn run(
        encoder: VideoEncoder,
        target: f64,
        score: impl Fn(f64) -> f64,
    ) -> Result<(Probe, Vec<Probe>), TargetError> {
        let scale = CrfScale::of(&encoder).unwrap();
        search(scale, target, |_| true, |_, crf| Ok(probe(crf, score(crf))))
    }

    #[test]
    fn finds_the_highest_crf_that_meets_the_target() {
        // Curves shaped like measured ones: quality falls faster at higher CRF.
        for target in [80.0, 90.0, 95.0, 97.0] {
            for shift in [-6.0, 0.0, 6.0] {
                let x265 = |crf: f64| 100.0 - 0.0185 * (crf + shift - 7.0).max(0.0).powi(2);
                let (best, probes) = run(VideoEncoder::X265, target, x265).unwrap();
                assert!(best.vmaf >= target, "{target} {shift}: {best:?}");
                assert!(
                    best.vmaf - target <= TOLERANCE
                        || best.crf == 40.0
                        || x265(best.crf + 0.5) < target,
                    "{target} {shift}: {best:?} is not the highest CRF"
                );
                assert!(probes.len() <= 6, "{target} {shift}: {probes:?}");

                let av1 = |crf: f64| 100.0 - 0.0045 * (crf + shift).max(0.0).powi(2);
                let (best, probes) = run(VideoEncoder::SvtAv1, target, av1).unwrap();
                assert!(best.vmaf >= target);
                assert!(
                    best.vmaf - target <= TOLERANCE
                        || best.crf == 63.0
                        || av1(best.crf + 1.0) < target,
                    "{target} {shift}: {best:?} is not the highest CRF"
                );
                assert!(probes.len() <= 6, "{target} {shift}: {probes:?}");
            }
        }
    }

    #[test]
    fn easy_video_stops_at_the_highest_crf() {
        let (best, _) = run(VideoEncoder::SvtAv1, 90.0, |_| 99.0).unwrap();
        assert_eq!(best.crf, 63.0);
    }

    #[test]
    fn a_target_out_of_reach_names_the_best_score() {
        let error = run(VideoEncoder::X265, 98.0, |crf| 95.0 - crf / 10.0).unwrap_err();
        let TargetError::Unreachable { best, .. } = &error else {
            panic!("{error:?}");
        };
        assert_eq!(best.crf, 8.0);
        assert!(error.to_string().contains("94.2 at CRF 8"), "{error}");
    }

    #[test]
    fn a_target_just_under_a_peak_is_found() {
        // Shaped like SVT-AV1 on Windows: best near CRF 20, slightly worse at CRF 8.
        let peaked = |crf: f64| {
            if crf < 20.0 {
                94.12 - (20.0 - crf) * 0.016
            } else {
                94.12 - (crf - 20.0).powi(2) * 0.02
            }
        };
        for target in [93.95, 94.0, 94.05] {
            let (best, probes) = run(VideoEncoder::SvtAv1, target, peaked).unwrap();
            assert!(best.vmaf >= target, "{target}: {best:?}");
            assert!(probes.len() <= MAX_ROUNDS);
        }
        let TargetError::Unreachable { best, .. } =
            run(VideoEncoder::SvtAv1, 94.5, peaked).unwrap_err()
        else {
            panic!("94.5 is out of reach");
        };
        assert!(best.vmaf > peaked(8.0), "{best:?} is not the best score");
    }

    #[test]
    fn a_peak_inside_a_wide_gap_is_found() {
        let points = [
            (8.0, 94.35),
            (13.0, 95.05),
            (16.0, 94.4),
            (20.0, 94.1),
            (32.0, 91.6),
            (63.0, 70.0),
        ];
        let peaked = |crf: f64| {
            let next = points.iter().position(|(at, _)| *at >= crf).unwrap().max(1);
            let ((x0, y0), (x1, y1)) = (points[next - 1], points[next]);
            y0 + (crf - x0) / (x1 - x0) * (y1 - y0)
        };
        let (best, probes) = run(VideoEncoder::SvtAv1, 95.0, peaked).unwrap();
        assert_eq!(best.crf, 13.0, "{probes:?}");
        // Far out of reach: the gaps are not worth a test.
        let TargetError::Unreachable { .. } = run(VideoEncoder::SvtAv1, 98.0, peaked).unwrap_err()
        else {
            panic!("98 is out of reach");
        };
    }

    #[test]
    fn a_flat_curve_does_not_hide_a_reachable_target() {
        let flat = |crf: f64| 99.4 - 0.025 * crf;
        let (best, probes) = run(VideoEncoder::X265, 99.0, flat).unwrap();
        assert!(best.vmaf >= 99.0, "{probes:?}");
        let flat = |crf: f64| 95.5 - 0.02 * crf;
        let (best, probes) = run(VideoEncoder::SvtAv1, 95.2, flat).unwrap();
        assert!(best.vmaf >= 95.2, "{probes:?}");
    }

    #[test]
    fn a_result_over_the_size_limit_does_not_end_the_search_early() {
        // CRF 23 scores within the tolerance, but only 23.5 and up are small enough.
        let scale = CrfScale::of(&VideoEncoder::X265).unwrap();
        let score = |crf: f64| 95.2 - (crf - 23.0) * 0.2;
        let (best, _) = search(
            scale,
            95.0,
            |probe| probe.crf >= 23.5,
            |_, crf| Ok(probe(crf, score(crf))),
        )
        .unwrap();
        assert!(best.crf >= 23.5 && best.vmaf >= 95.0, "{best:?}");
    }

    #[test]
    fn advanced_options_that_set_the_rate_are_found() {
        assert_eq!(rate_override("aq-mode=3:CRF=18"), Some("CRF"));
        assert_eq!(rate_override("rc=1:tbr=2000"), Some("rc"));
        assert_eq!(rate_override("lossless"), Some("lossless"));
        assert_eq!(rate_override("crf-max=30:qcomp=0.7:rc-lookahead=40"), None);
        assert_eq!(rate_override(""), None);
    }

    #[test]
    fn samples_get_the_frame_pacing_of_the_job() {
        let arguments = |mode| {
            let settings = JobSettings {
                video: VideoSettings::Encode(VideoEncode {
                    frame_rate_mode: mode,
                    ..VideoEncode::default()
                }),
                ..JobSettings::default()
            };
            let segment = Segment {
                start_seconds: 0.0,
                length_seconds: 1.0,
            };
            let metadata = MediaMetadata::default();
            sample_arguments(
                Path::new("in.mkv"),
                Path::new("out.mkv"),
                &metadata,
                &settings,
                None,
                segment,
            )
            .unwrap()
        };
        let cfr = arguments(FrameRateMode::Cfr);
        assert!(cfr.windows(2).any(|pair| pair == ["-fps_mode", "cfr"]));
        let auto = arguments(FrameRateMode::Auto);
        assert!(!auto.iter().any(|argument| argument == "-fps_mode"));
    }

    #[test]
    fn a_step_in_the_scores_ends_the_search() {
        let mut rounds = 0;
        let scale = CrfScale::of(&VideoEncoder::X265).unwrap();
        let (best, _) = search(
            scale,
            95.0,
            |_| true,
            |_, crf| {
                rounds += 1;
                Ok(probe(crf, if crf <= 20.5 { 99.0 } else { 60.0 }))
            },
        )
        .unwrap();
        assert!(best.vmaf >= 95.0);
        assert!(rounds <= MAX_ROUNDS);
    }

    #[test]
    fn a_failed_probe_ends_the_search() {
        let scale = CrfScale::of(&VideoEncoder::X265).unwrap();
        let result = search(scale, 95.0, |_| true, |_, _| Err(TargetError::Cancelled));
        assert_eq!(result, Err(TargetError::Cancelled));
    }

    #[test]
    fn only_x265_and_svt_av1_are_supported() {
        assert!(supports(&VideoEncoder::X265));
        assert!(supports(&VideoEncoder::SvtAv1));
        for encoder in [VideoEncoder::X264, VideoEncoder::AomAv1, VideoEncoder::Vp9] {
            assert!(!supports(&encoder));
        }
    }

    #[test]
    fn samples_are_spread_over_the_source() {
        assert!(plan_samples(0.0).is_empty());
        assert!(plan_samples(f64::NAN).is_empty());
        let short = plan_samples(40.0);
        assert_eq!(short.len(), 1);
        assert_eq!(short[0].length_seconds, 40.0);
        assert_eq!(plan_samples(600.0).len(), 3);
        let film = plan_samples(7200.0);
        assert_eq!(film.len(), 5);
        assert_eq!(film[0].start_seconds, 715.0);
        for pair in film.windows(2) {
            assert!(pair[0].start_seconds + pair[0].length_seconds <= pair[1].start_seconds);
        }
        assert!(film[4].start_seconds + film[4].length_seconds <= 7200.0);
    }
}
