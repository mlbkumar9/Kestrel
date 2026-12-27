//! Runs queues of remux and transcode jobs on worker threads and reports what they do.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::encoders::EncoderSet;
use crate::inputs::ExistingPolicy;
use crate::mkv::MediaMetadata;
use crate::tools::Toolchain;
use crate::transcode::JobSettings;

mod command;
mod control;
mod job;
mod output;
mod process;
mod report;
mod schedule;
#[cfg(test)]
mod tests;

pub use control::WorkerControl;
pub use output::copy_file_times;
pub use report::{JobProgress, JobReport};

use schedule::{OutputClaims, Scheduler};

/// Callback invoked after an event is sent to wake the host event loop.
pub type EventNotifier = Arc<dyn Fn() + Send + Sync>;

/// Most queue jobs that may run at once; a larger request is lowered to this.
pub const MAX_PARALLEL_JOBS: usize = 4;

/// Hardware encoder jobs allowed at the same time. Consumer GPUs cap the number of concurrent
/// encode sessions (NVENC historically allows two or three), and a refused session makes the
/// job fail, so hardware jobs queue behind each other beyond this count.
pub const HARDWARE_ENCODER_SESSIONS: usize = 2;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum RemuxEngine {
    #[default]
    MkvToolNix,
    Ffmpeg,
}

impl RemuxEngine {
    pub fn label(self) -> &'static str {
        match self {
            Self::MkvToolNix => "MKVToolNix",
            Self::Ffmpeg => "FFmpeg",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FileStatus {
    #[default]
    Pending,
    Processing,
    Success,
    Skipped,
    Error,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warning,
    Error,
}

/// Queue updates delivered to the caller over its event channel.
pub enum WorkerEvent {
    JobUpdated {
        job_id: u64,
        status: FileStatus,
        percent: u32,
        /// Why a job failed, stopped or was skipped, or what a running job is doing.
        detail: Option<String>,
    },
    Progress {
        job_id: u64,
        progress: JobProgress,
    },
    /// What a running job is doing right now. Changes often, so it is shown and not logged.
    JobNote {
        job_id: u64,
        text: String,
        /// Progress of this step alone, from 0 to 100.
        percent: u32,
    },
    /// The command line of one pass, sent before the first pass starts.
    Command {
        job_id: u64,
        executable: PathBuf,
        arguments: Vec<OsString>,
        display: String,
    },
    /// Something worth knowing about one job.
    JobLog {
        job_id: u64,
        level: LogLevel,
        text: String,
    },
    /// What a job that started did. Sent before its final `JobUpdated`, however it ended.
    JobFinished {
        job_id: u64,
        report: Box<JobReport>,
    },
    /// Something worth knowing about the queue.
    Log(String),
    BatchFinished {
        /// The queue was stopped before it was through. Stopping single jobs does not count.
        cancelled: bool,
        elapsed_seconds: f64,
    },
}

/// Sends events to the host and wakes it.
#[derive(Clone)]
struct Events {
    sender: mpsc::Sender<WorkerEvent>,
    notify: EventNotifier,
}

impl Events {
    fn send(&self, event: WorkerEvent) {
        if self.sender.send(event).is_ok() {
            (self.notify)();
        }
    }

    fn update(&self, job_id: u64, status: FileStatus, percent: u32, detail: Option<String>) {
        self.send(WorkerEvent::JobUpdated {
            job_id,
            status,
            percent,
            detail,
        });
    }

    fn job_log(&self, job_id: u64, level: LogLevel, text: String) {
        self.send(WorkerEvent::JobLog {
            job_id,
            level,
            text,
        });
    }
}

#[derive(Clone)]
/// One queue job, including source metadata and an independent settings snapshot.
pub struct JobSpec {
    pub execution: Option<JobExecution>,
    pub id: u64,
    pub input: PathBuf,
    pub output: PathBuf,
    pub metadata: MediaMetadata,
    pub settings: JobSettings,
}

#[derive(Clone, Debug)]
pub struct JobExecution {
    pub remux_engine: RemuxEngine,
    pub existing: ExistingPolicy,
    pub dry_run: bool,
    pub output_target: crate::inputs::OutputTarget,
}

#[derive(Clone)]
/// Ordered jobs and execution policies shared by one queue run.
pub struct QueueSpec {
    pub jobs: Vec<JobSpec>,
    pub tools: Toolchain,
    pub encoders: EncoderSet,
    pub remux_engine: RemuxEngine,
    pub existing: ExistingPolicy,
    pub dry_run: bool,
    /// Jobs that may run at once; 1 runs the queue one job at a time (capped at
    /// [`MAX_PARALLEL_JOBS`]).
    pub parallel_jobs: usize,
    /// Give each finished output its source file's modified and accessed times.
    pub keep_source_dates: bool,
}

/// Starts a queue on a worker thread and notifies the host after each progress event.
pub fn start_queue(
    spec: QueueSpec,
    control: WorkerControl,
    sender: mpsc::Sender<WorkerEvent>,
    notify: EventNotifier,
) {
    control.reset();
    let active = control.mark_active();
    std::thread::spawn(move || {
        let _active = active;
        run_queue(spec, control, sender, notify);
    });
}

/// Runs a queue on the calling thread and collects all emitted events.
pub fn run_queue_blocking(spec: QueueSpec) -> Vec<WorkerEvent> {
    let (sender, receiver) = mpsc::channel();
    run_queue(spec, WorkerControl::default(), sender, Arc::new(|| {}));
    receiver.into_iter().collect()
}

fn run_queue(
    spec: QueueSpec,
    control: WorkerControl,
    sender: mpsc::Sender<WorkerEvent>,
    notify: EventNotifier,
) {
    let started = Instant::now();
    let events = Events { sender, notify };
    let count = spec.jobs.len();
    let plural = if count == 1 { "" } else { "s" };
    events.send(WorkerEvent::Log(format!(
        "Queue started with {count} job{plural}"
    )));
    let workers = spec
        .parallel_jobs
        .clamp(1, MAX_PARALLEL_JOBS)
        .min(count.max(1));
    if workers > 1 {
        events.send(WorkerEvent::Log(format!(
            "Running up to {workers} jobs at a time"
        )));
    }
    let scheduler = Scheduler::new(&spec);
    let claims = OutputClaims::default();
    let cancelled = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some(index) = scheduler.next(&control) {
                    let stopped =
                        job::run_job(&spec.jobs[index], &spec, &control, &events, &claims);
                    // Stopping one job does not cancel the queue; the others go on.
                    if stopped && control.is_cancelled() {
                        cancelled.store(true, Ordering::SeqCst);
                    }
                    scheduler.finish(index);
                }
            });
        }
    });
    let not_started = scheduler.take_pending();
    let cancelled = cancelled.load(Ordering::SeqCst) || !not_started.is_empty();
    for index in not_started {
        let detail = Some("Not started".to_owned());
        events.update(spec.jobs[index].id, FileStatus::Cancelled, 0, detail);
    }
    events.send(WorkerEvent::BatchFinished {
        cancelled,
        elapsed_seconds: started.elapsed().as_secs_f64(),
    });
}
