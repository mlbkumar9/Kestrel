//! What a job did, in the words Queue and Activity show: size against the original, time,
//! speed, and the media before and after.

use std::path::PathBuf;

use kestrel_core::worker::{FileStatus, JobProgress, JobReport};

use super::format::{
    audio_label, format_bitrate, format_clock, format_duration, format_percent, format_size,
    format_speed, subs_label, video_label,
};
use super::queue::{JobKind, JobStatus, QueueJob};

/// One job as Activity remembers it.
#[derive(Clone, Debug)]
pub struct JobRecord {
    pub id: u64,
    pub name: String,
    pub kind: JobKind,
    pub summary: String,
    pub input: PathBuf,
    pub output: PathBuf,
    pub status: JobStatus,
    /// Local clock times.
    pub started: String,
    pub finished: Option<String>,
    pub report: Option<Box<JobReport>>,
}

/// A fact about the file before and after the job.
#[derive(Clone, Debug, PartialEq)]
pub struct Comparison {
    pub label: &'static str,
    pub source: String,
    pub output: String,
}

impl JobRecord {
    pub fn new(job: &QueueJob, started: String) -> Self {
        Self {
            id: job.id,
            name: job.name.clone(),
            kind: job.kind,
            summary: job.summary.clone(),
            input: job.input.clone(),
            output: job.output.clone(),
            status: JobStatus::Encoding,
            started,
            finished: None,
            report: None,
        }
    }

    pub fn set_status(&mut self, status: FileStatus, detail: &str, now: String) {
        self.status = match status {
            FileStatus::Pending | FileStatus::Processing => return,
            FileStatus::Success => JobStatus::Done,
            FileStatus::Skipped => JobStatus::Skipped,
            FileStatus::Error => JobStatus::Failed(detail.to_owned()),
            FileStatus::Cancelled => JobStatus::Cancelled,
        };
        self.finished = Some(now);
    }

    pub fn ended(&self) -> bool {
        self.finished.is_some()
    }

    /// Name for the job list: file, type and start time.
    pub fn label(&self) -> String {
        format!("{} - {} - {}", self.name, self.kind.label(), self.started)
    }

    /// The headline figures of a finished job, as label, value and a line of context.
    pub fn headline(&self) -> Vec<(&'static str, String, String)> {
        let Some(report) = &self.report else {
            return Vec::new();
        };
        let mut figures = Vec::new();
        if let (Some(ratio), Some(input), Some(output)) =
            (report.size_ratio(), report.input_bytes, report.output_bytes)
        {
            figures.push((
                "Size of original",
                format_percent(ratio),
                format!("{} from {}", format_size(output), format_size(input)),
            ));
            let (label, change) = if output <= input {
                ("Space saved", input - output)
            } else {
                ("Larger by", output - input)
            };
            figures.push((label, format_size(change), String::new()));
        }
        let times = match &self.finished {
            Some(finished) => format!("{} to {finished}", self.started),
            None => format!("since {}", self.started),
        };
        figures.push(("Time taken", format_clock(report.elapsed_seconds), times));
        if let Some(speed) = report.average_speed {
            let context = report
                .average_fps
                .map_or_else(String::new, |fps| format!("{fps:.1} fps on average"));
            figures.push(("Speed", format_speed(speed), context));
        }
        figures
    }

    /// Source and output side by side. Empty when the job wrote no file.
    pub fn comparisons(&self) -> Vec<Comparison> {
        let Some(report) = &self.report else {
            return Vec::new();
        };
        let Some(output_bytes) = report.output_bytes else {
            return Vec::new();
        };
        let unknown = || "-".to_owned();
        let bitrate = |value: Option<f64>| value.map_or_else(unknown, format_bitrate);
        let mut rows = vec![
            Comparison {
                label: "Size",
                source: report.input_bytes.map_or_else(unknown, format_size),
                output: format_size(output_bytes),
            },
            Comparison {
                label: "Bit rate",
                source: bitrate(report.input_bitrate()),
                output: bitrate(report.output_bitrate()),
            },
        ];
        if let Some(result) = &report.result {
            let source = &report.source;
            let mut add = |label, source, output| {
                rows.push(Comparison {
                    label,
                    source,
                    output,
                });
            };
            add(
                "Duration",
                format_duration(source.duration),
                format_duration(result.duration),
            );
            add("Video", video_label(source), video_label(result));
            add("Audio", audio_label(source, 4), audio_label(result, 4));
            add("Subtitles", subs_label(source), subs_label(result));
        }
        rows
    }

    /// The remaining facts, one per line.
    pub fn facts(&self) -> Vec<(&'static str, String)> {
        let mut facts = vec![("Settings", self.summary.clone())];
        if let Some(report) = &self.report {
            if let Some(engine) = report.engine {
                facts.push(("Engine", engine.label().to_owned()));
            }
            if let Some(target) = &report.target {
                facts.push((
                    "VMAF target",
                    format!(
                        "{}: CRF {} scored {:.1} on samples ({}, {} tests)",
                        target.target,
                        target.best.crf,
                        target.best.vmaf,
                        target.model,
                        target.probes.len()
                    ),
                ));
            }
            if let Some(score) = self.score() {
                facts.push((
                    "VMAF",
                    format!(
                        "{} on average, 75% {}, 25% {}, 1% {} (whole file)",
                        score.average, score.p75, score.p25, score.p1
                    ),
                ));
            }
            if report.passes > 1 {
                facts.push(("Passes", report.passes.to_string()));
            }
            if let Some(frames) = report.frames {
                facts.push(("Frames", frames.to_string()));
            }
            if !report.warnings.is_empty() {
                facts.push(("Warnings", report.warnings.len().to_string()));
            }
            if report.dry_run {
                facts.push(("Dry run", "no file was written".to_owned()));
            }
        }
        if let JobStatus::Failed(error) = &self.status {
            facts.push(("Error", error.clone()));
        }
        facts.push(("Source", self.input.display().to_string()));
        facts.push(("Output", self.output_path().display().to_string()));
        facts
    }

    /// The row of this job in the quality table. `None` when its output was not scored.
    pub fn score(&self) -> Option<ScoreRow> {
        let report = self.report.as_ref()?;
        let vmaf = report.quality.as_ref()?.vmaf?;
        let duration = report.result.as_ref().and_then(|result| result.duration);
        let score = |value: f64| format!("{value:.2}");
        Some(ScoreRow {
            name: self.name.clone(),
            length: format_duration(duration),
            size: report.output_bytes.map_or_else(|| "-".into(), format_size),
            average: score(vmaf.mean),
            p75: score(vmaf.p75),
            p25: score(vmaf.p25),
            p1: score(vmaf.p1),
        })
    }

    /// The file the job wrote, or was meant to write.
    pub fn output_path(&self) -> &PathBuf {
        self.report
            .as_ref()
            .map_or(&self.output, |report| &report.output)
    }

    /// Everything above as plain text, for Copy and Export.
    pub fn as_text(&self) -> String {
        let mut lines = vec![format!("{} ({})", self.label(), self.status.label())];
        for (label, value, context) in self.headline() {
            let context = if context.is_empty() {
                String::new()
            } else {
                format!(" ({context})")
            };
            lines.push(format!("  {label}: {value}{context}"));
        }
        for row in self.comparisons() {
            lines.push(format!(
                "  {}: {} (source {})",
                row.label, row.output, row.source
            ));
        }
        for (label, value) in self.facts() {
            lines.push(format!("  {label}: {value}"));
        }
        lines.join("\n")
    }
}

/// One encode in the quality table: 75%, 25% and 1% are percentiles of the frame scores.
#[derive(Clone, Debug, PartialEq)]
pub struct ScoreRow {
    pub name: String,
    pub length: String,
    pub size: String,
    pub average: String,
    pub p75: String,
    pub p25: String,
    pub p1: String,
}

impl ScoreRow {
    pub const HEADINGS: [&str; 7] = ["File", "Length", "Size", "Average", "75%", "25%", "1%"];

    pub fn cells(&self) -> [&str; 7] {
        [
            &self.name,
            &self.length,
            &self.size,
            &self.average,
            &self.p75,
            &self.p25,
            &self.p1,
        ]
    }
}

/// Length and size of all scored encodes together.
pub fn score_total(records: &[JobRecord]) -> String {
    let reports = || {
        records
            .iter()
            .filter(|record| record.score().is_some())
            .filter_map(|record| record.report.as_ref())
    };
    let seconds: f64 = reports()
        .filter_map(|report| report.result.as_ref()?.duration)
        .sum();
    let bytes: u64 = reports().filter_map(|report| report.output_bytes).sum();
    let count = reports().count();
    format!(
        "{count} {}, {} in total, {}",
        if count == 1 { "file" } else { "files" },
        format_duration(Some(seconds)),
        format_size(bytes)
    )
}

/// The quality table as aligned text, in the order the jobs ran. `None` when nothing was scored.
pub fn score_table(records: &[JobRecord]) -> Option<String> {
    let rows: Vec<ScoreRow> = records.iter().filter_map(JobRecord::score).collect();
    if rows.is_empty() {
        return None;
    }
    let mut table = vec![ScoreRow::HEADINGS];
    table.extend(rows.iter().map(ScoreRow::cells));
    let width = |column: usize| {
        table
            .iter()
            .map(|row| row[column].chars().count())
            .max()
            .unwrap_or(0)
    };
    let widths: [usize; 7] = std::array::from_fn(width);
    let mut lines: Vec<String> = table
        .iter()
        .map(|row| {
            let cells: Vec<String> = row
                .iter()
                .zip(widths)
                .enumerate()
                .map(|(column, (cell, width))| match column {
                    0 => format!("{cell:<width$}"),
                    _ => format!("{cell:>width$}"),
                })
                .collect();
            cells.join(" | ")
        })
        .collect();
    let rule: Vec<String> = widths.iter().map(|width| "-".repeat(*width)).collect();
    lines.insert(1, rule.join("-+-"));
    lines.insert(0, "Quality (VMAF)".to_owned());
    lines.push(score_total(records));
    Some(lines.join("\n"))
}

/// The log line of a finished job.
pub fn done_line(report: &JobReport) -> String {
    if report.dry_run {
        return "Dry run finished, no file was written".to_owned();
    }
    let mut text = format!("Finished in {}", format_clock(report.elapsed_seconds));
    if let Some(output) = report.output_bytes {
        text.push_str(&format!(": {}", format_size(output)));
        if let Some(ratio) = report.size_ratio() {
            text.push_str(&format!(", {} of the original", format_percent(ratio)));
        }
    }
    text
}

/// The two lines of a queue row's result cell: size, then time.
pub fn result_lines(job: &QueueJob) -> Option<(String, String)> {
    if let Some(progress) = &job.progress {
        let size = live_size(progress, job.source_bytes).unwrap_or_default();
        let left = progress
            .eta_seconds
            .map_or_else(String::new, |eta| format!("ETA {}", format_clock(eta)));
        return Some((size, left));
    }
    let report = job.report.as_ref()?;
    let size = match (report.output_bytes, report.size_ratio()) {
        (Some(bytes), Some(ratio)) => {
            format!("{} - {}", format_size(bytes), format_percent(ratio))
        }
        (Some(bytes), None) => format_size(bytes),
        _ => String::new(),
    };
    Some((size, format!("in {}", format_clock(report.elapsed_seconds))))
}

/// Size of the unfinished output: what it is heading for once that can be told, else what is
/// written so far.
fn live_size(progress: &JobProgress, input_bytes: Option<u64>) -> Option<String> {
    let Some(expected) = progress.expected_bytes() else {
        let written = progress.output_bytes.filter(|bytes| *bytes >= 500_000)?;
        return Some(format!("{} so far", format_size(written)));
    };
    let share = input_bytes
        .filter(|bytes| *bytes > 0)
        .map(|input| format!(" - {}", format_percent(expected as f64 / input as f64)))
        .unwrap_or_default();
    Some(format!("~{}{share}", format_size(expected)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::queue::{QueueState, fixtures};
    use kestrel_core::mkv::{MediaMetadata, VideoInfo};
    use kestrel_core::worker::RemuxEngine;
    use std::time::SystemTime;

    fn media(codec: &str) -> MediaMetadata {
        MediaMetadata {
            video_codec: Some(codec.to_owned()),
            video: Some(VideoInfo {
                width: Some(1920),
                height: Some(1080),
                ..VideoInfo::default()
            }),
            duration: Some(100.0),
            ..MediaMetadata::default()
        }
    }

    fn report() -> JobReport {
        JobReport {
            input: "in.mkv".into(),
            output: "out (2).mkv".into(),
            engine: Some(RemuxEngine::Ffmpeg),
            dry_run: false,
            started: SystemTime::UNIX_EPOCH,
            finished: SystemTime::UNIX_EPOCH,
            elapsed_seconds: 50.0,
            passes: 2,
            input_bytes: Some(200_000_000),
            output_bytes: Some(50_000_000),
            frames: Some(2400),
            average_fps: Some(96.0),
            average_speed: Some(4.0),
            source: media("h264"),
            result: Some(media("hevc")),
            target: None,
            quality: None,
            warnings: Vec::new(),
            error: None,
        }
    }

    fn record(report: JobReport) -> JobRecord {
        let mut queue = QueueState::default();
        queue.add(fixtures::job("in.mkv", "out.mkv"));
        let mut record = JobRecord::new(&queue.jobs[0], "10:00:00".to_owned());
        record.set_status(FileStatus::Success, "", "10:00:50".to_owned());
        record.report = Some(Box::new(report));
        record
    }

    #[test]
    fn details_show_size_time_speed_and_both_files() {
        let record = record(report());
        let headline = record.headline();
        assert_eq!(headline[0].1, "25%");
        assert_eq!(headline[0].2, "50.0 MB from 200 MB");
        assert_eq!(
            (headline[1].0, headline[1].1.as_str()),
            ("Space saved", "150 MB")
        );
        assert_eq!(headline[2].1, "00:00:50");
        assert_eq!(headline[2].2, "10:00:00 to 10:00:50");
        assert_eq!(headline[3].2, "96.0 fps on average");
        let rows = record.comparisons();
        let bit_rate = rows.iter().find(|row| row.label == "Bit rate").unwrap();
        assert_eq!(
            (bit_rate.source.as_str(), bit_rate.output.as_str()),
            ("16.0 Mb/s", "4.0 Mb/s")
        );
        let video = rows.iter().find(|row| row.label == "Video").unwrap();
        assert_eq!(video.output, "HEVC 1920x1080");
        // The path is the one written, not the one planned.
        assert!(record.as_text().contains("Output: out (2).mkv"));
        assert_eq!(
            done_line(record.report.as_ref().unwrap()),
            "Finished in 00:00:50: 50.0 MB, 25% of the original"
        );
    }

    #[test]
    fn a_larger_output_and_a_failed_job_are_told_as_such() {
        let mut larger = report();
        larger.output_bytes = Some(230_000_000);
        let headline = record(larger).headline();
        assert_eq!(headline[0].1, "115%");
        assert_eq!(
            (headline[1].0, headline[1].1.as_str()),
            ("Larger by", "30.0 MB")
        );
        let mut failed = report();
        failed.output_bytes = None;
        failed.average_speed = None;
        let mut record = record(failed);
        record.set_status(FileStatus::Error, "boom", "10:00:50".to_owned());
        assert!(record.comparisons().is_empty());
        assert_eq!(record.headline().len(), 1);
        assert!(record.facts().contains(&("Error", "boom".to_owned())));
    }

    #[test]
    fn scored_files_line_up_in_the_quality_table() {
        use kestrel_core::metrics::{FrameRow, summarize};
        let scored = |name: &str, scores: &[f64]| {
            let rows: Vec<FrameRow> = scores
                .iter()
                .enumerate()
                .map(|(frame, vmaf)| FrameRow {
                    frame,
                    vmaf: Some(*vmaf),
                    ..FrameRow::default()
                })
                .collect();
            let mut report = report();
            report.quality = Some(summarize(&rows, None));
            let mut record = record(report);
            record.name = name.to_owned();
            record
        };
        assert_eq!(score_table(&[record(report())]), None);
        let records = [
            scored("S03E01.mkv", &[90.0, 92.0, 94.0, 96.0, 98.0]),
            record(report()),
            scored("E2.mkv", &[100.0]),
        ];
        let expected = "\
Quality (VMAF)
File       |  Length |    Size | Average |    75% |    25% |     1%
-----------+---------+---------+---------+--------+--------+-------
S03E01.mkv | 0:01:40 | 50.0 MB |   94.00 |  96.00 |  92.00 |  90.08
E2.mkv     | 0:01:40 | 50.0 MB |  100.00 | 100.00 | 100.00 | 100.00
2 files, 0:03:20 in total, 100 MB";
        assert_eq!(score_table(&records).unwrap(), expected);
        assert!(records[0].as_text().contains("VMAF: 94.00 on average"));
    }

    #[test]
    fn a_running_job_shows_the_size_it_is_heading_for() {
        let mut progress = JobProgress {
            output_bytes: Some(1_000_000),
            pass_fraction: Some(0.01),
            ..JobProgress::default()
        };
        let input = Some(100_000_000);
        assert_eq!(live_size(&progress, input).unwrap(), "1.0 MB so far");
        progress.pass_fraction = Some(0.1);
        assert_eq!(live_size(&progress, input).unwrap(), "~10.0 MB - 10%");
        assert_eq!(live_size(&progress, None).unwrap(), "~10.0 MB");
        progress.output_bytes = None;
        assert_eq!(live_size(&progress, input), None);
    }
}
