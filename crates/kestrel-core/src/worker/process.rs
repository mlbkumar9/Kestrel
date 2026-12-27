//! Runs one tool process: progress lines, warnings and the error text it leaves.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::{mkv, tools};

use super::{Events, JobProgress, JobSpec, RemuxEngine, WorkerControl, WorkerEvent};

/// Which pass a process is, out of how many (counted from 0).
#[derive(Clone, Copy)]
pub(super) struct Pass {
    pub index: u32,
    pub count: u32,
}

impl Pass {
    pub(super) fn is_last(self) -> bool {
        self.index + 1 == self.count
    }
}

/// How a process ended.
pub(super) struct ChildRun {
    pub status: ExitStatus,
    /// Last lines of the tool's own messages.
    pub diagnostic: String,
    pub warnings: WarningSummary,
    pub progress: ProgressReader,
    pub elapsed_seconds: f64,
}

#[derive(Clone, Debug, Default)]
pub(super) struct WarningSummary {
    pub lines: Vec<String>,
    pub omitted: usize,
}

impl WarningSummary {
    pub(super) fn record(&mut self, warning: &str) {
        if self.lines.len() < 50 {
            self.lines.push(warning.to_owned());
        } else {
            self.omitted += 1;
        }
    }
}

/// The last lines a tool wrote, and the warnings among all of them.
#[derive(Default)]
struct ToolMessages {
    tail: std::collections::VecDeque<String>,
    warnings: WarningSummary,
}

impl ToolMessages {
    fn read(&mut self, line: String) {
        // mkvmerge marks its messages for GUIs; the marker is noise to a reader.
        let line = if let Some(text) = line.strip_prefix("#GUI#warning ") {
            format!("Warning: {text}")
        } else if let Some(text) = line.strip_prefix("#GUI#error ") {
            format!("Error: {text}")
        } else if line.starts_with("#GUI#") {
            return;
        } else {
            line
        };
        if line.to_ascii_lowercase().contains("warning") {
            self.warnings.record(&line);
        }
        self.tail.push_back(line);
        if self.tail.len() > 20 {
            self.tail.pop_front();
        }
    }
}

/// Reads the progress lines of FFmpeg (`-progress pipe:1`) and mkvmerge.
#[derive(Clone, Debug, Default)]
pub(super) struct ProgressReader {
    percent: u32,
    fps: Option<f64>,
    speed: Option<f64>,
    eta: Option<f64>,
    fraction: Option<f64>,
    output_bytes: Option<u64>,
    pub frame: Option<u64>,
    /// Media time written so far.
    pub media_seconds: Option<f64>,
}

impl ProgressReader {
    /// Takes one line in. True when a reading is complete and worth reporting.
    pub(super) fn read(&mut self, line: &str, duration: Option<f64>) -> bool {
        if let Some(percent) = mkv::parse_progress_line(line) {
            self.percent = percent;
            self.fraction = Some(f64::from(percent) / 100.0);
            return true;
        }
        let Some((key, value)) = line.split_once('=') else {
            return false;
        };
        let value = value.trim();
        match key {
            "out_time_us" => {
                if let Ok(microseconds) = value.parse::<u64>() {
                    let done = microseconds as f64 / 1_000_000.0;
                    self.media_seconds = Some(done);
                    if let Some(duration) = duration.filter(|duration| *duration > 0.0) {
                        let fraction = (done / duration).clamp(0.0, 1.0);
                        self.fraction = Some(fraction);
                        self.percent = (fraction * 100.0) as u32;
                        self.eta = self
                            .speed
                            .filter(|speed| *speed > 0.0)
                            .map(|speed| (duration - done).max(0.0) / speed);
                    }
                }
            }
            "frame" => self.frame = value.parse().ok().or(self.frame),
            "total_size" => self.output_bytes = value.parse().ok().or(self.output_bytes),
            "fps" => self.fps = value.parse().ok(),
            "speed" => self.speed = value.trim_end_matches('x').trim().parse().ok(),
            "progress" => return true,
            _ => {}
        }
        false
    }

    /// The reading as progress of the whole job, of which this process is `pass`.
    pub(super) fn job_progress(&self, pass: Pass, duration: Option<f64>) -> JobProgress {
        let passes_after = pass.count - pass.index - 1;
        // The passes to come are taken to run at the current speed.
        let later = match (duration, self.speed.filter(|speed| *speed > 0.0)) {
            (Some(duration), Some(speed)) => f64::from(passes_after) * duration / speed,
            _ => 0.0,
        };
        JobProgress {
            percent: (pass.index * 100 + self.percent.min(100)) / pass.count,
            fps: self.fps,
            speed: self.speed,
            eta_seconds: self.eta.map(|eta| eta + later),
            frame: self.frame,
            output_bytes: self.output_bytes.filter(|_| pass.is_last()),
            pass_fraction: self.fraction,
            pass: pass.index + 1,
            passes: pass.count,
        }
    }
}

/// Runs one FFmpeg or mkvmerge process to its end, reporting progress as part of the job.
#[allow(clippy::too_many_arguments)]
pub(super) fn run_child_process(
    job: &JobSpec,
    executable: &Path,
    arguments: &[OsString],
    engine: RemuxEngine,
    control: &WorkerControl,
    events: &Events,
    temp_cwd: bool,
    pass: Pass,
) -> Result<ChildRun, String> {
    let mut command = tools::command(executable);
    command.args(arguments);
    if temp_cwd {
        command.current_dir(std::env::temp_dir());
    }
    let started = Instant::now();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Failed to start {}: {error}", engine.label()))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    control.register_child(job.id, child)?;

    let messages = Arc::new(Mutex::new(ToolMessages::default()));
    let output_reader = stdout.map(|stdout| {
        let events = events.clone();
        let duration = job.metadata.duration;
        let job_id = job.id;
        // mkvmerge writes its warnings and errors to stdout, between the progress lines.
        let messages = (engine == RemuxEngine::MkvToolNix).then(|| messages.clone());
        std::thread::spawn(move || {
            let mut reader = ProgressReader::default();
            each_line(stdout, |line| {
                if reader.read(&line, duration) {
                    let progress = reader.job_progress(pass, duration);
                    events.send(WorkerEvent::Progress { job_id, progress });
                } else if let Some(messages) = &messages {
                    keep_message(messages, line);
                }
            });
            reader
        })
    });
    let error_reader = stderr.map(|stderr| {
        let messages = messages.clone();
        std::thread::spawn(move || each_line(stderr, |line| keep_message(&messages, line)))
    });
    let progress = output_reader
        .and_then(|reader| reader.join().ok())
        .unwrap_or_default();
    if let Some(reader) = error_reader {
        let _ = reader.join();
    }
    let mut child = control
        .take_child(job.id)
        .ok_or_else(|| "Child process handle lost".to_owned())?;
    let status = child
        .wait()
        .map_err(|error| format!("Could not wait for {}: {error}", engine.label()))?;
    let messages = messages
        .lock()
        .map(|mut messages| std::mem::take(&mut *messages))
        .unwrap_or_default();
    Ok(ChildRun {
        status,
        diagnostic: trim_diagnostic(&Vec::from(messages.tail).join("\n")),
        warnings: messages.warnings,
        progress,
        elapsed_seconds: started.elapsed().as_secs_f64(),
    })
}

fn keep_message(messages: &Mutex<ToolMessages>, line: String) {
    if !line.trim().is_empty()
        && let Ok(mut messages) = messages.lock()
    {
        messages.read(line);
    }
}

/// Calls `each` for every line, also when a line is not valid UTF-8 (a tool may print a file
/// name in another encoding), so the pipe never fills up and blocks the tool.
fn each_line(reader: impl Read, mut each: impl FnMut(String)) {
    let mut reader = BufReader::new(reader);
    let mut line = Vec::new();
    while reader
        .read_until(b'\n', &mut line)
        .is_ok_and(|read| read > 0)
    {
        each(String::from_utf8_lossy(&line).trim_end().to_owned());
        line.clear();
    }
}

/// Keeps the useful end of a tool's messages: drops the FFmpeg version/build banner and keeps
/// the last few lines, where the actual error is.
pub(super) fn trim_diagnostic(text: &str) -> String {
    const KEEP: usize = 6;
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty() && !is_ffmpeg_banner_line(line))
        .collect();
    lines[lines.len().saturating_sub(KEEP)..].join("\n")
}

fn is_ffmpeg_banner_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("ffmpeg version")
        || trimmed.starts_with("built with")
        || trimmed.starts_with("configuration:")
        || (trimmed.starts_with("lib") && trimmed.contains(" / "))
}
