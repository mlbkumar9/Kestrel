//! Queue jobs and the reducers that fold worker events into them.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Instant;

use kestrel_core::mkv::MediaMetadata;
use kestrel_core::transcode::JobSettings;
use kestrel_core::worker::{
    FileStatus, JobExecution, JobProgress, JobReport, JobSpec, WorkerEvent,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JobKind {
    Remux,
    Transcode,
}

impl JobKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Remux => "Remux",
            Self::Transcode => "Transcode",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum JobStatus {
    Queued,
    Encoding,
    Done,
    Skipped,
    Failed(String),
    Cancelled,
}

impl JobStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Encoding => "Encoding",
            Self::Done => "Done",
            Self::Skipped => "Skipped",
            Self::Failed(_) => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self, Self::Queued | Self::Encoding)
    }
}

#[derive(Clone, Debug)]
pub struct QueueJob {
    pub id: u64,
    pub name: String,
    pub input: PathBuf,
    pub output: PathBuf,
    pub kind: JobKind,
    pub settings: JobSettings,
    pub metadata: MediaMetadata,
    /// Size of the source, read when the job was queued.
    pub source_bytes: Option<u64>,
    pub summary: String,
    /// Engine, existing-file policy and dry run as they were when the job was queued.
    pub execution: JobExecution,
    pub status: JobStatus,
    pub percent: u32,
    /// What the job is doing before it encodes, such as detecting the crop.
    pub note: Option<String>,
    /// Latest reading while the job runs.
    pub progress: Option<JobProgress>,
    /// What the job did, once it has ended.
    pub report: Option<Box<JobReport>>,
}

impl QueueJob {
    pub fn spec(&self) -> JobSpec {
        JobSpec {
            execution: Some(self.execution.clone()),
            id: self.id,
            input: self.input.clone(),
            output: self.output.clone(),
            metadata: self.metadata.clone(),
            settings: self.settings.clone(),
        }
    }

    /// The file the job wrote, or is meant to write.
    pub fn output_path(&self) -> &PathBuf {
        self.report
            .as_ref()
            .map_or(&self.output, |report| &report.output)
    }
}

/// Everything a new job is made of.
pub struct NewJob {
    pub input: PathBuf,
    pub output: PathBuf,
    pub kind: JobKind,
    pub settings: JobSettings,
    pub metadata: MediaMetadata,
    pub summary: String,
    pub execution: JobExecution,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiveStats {
    pub fps: Option<f64>,
    pub speed: Option<f64>,
    pub eta_seconds: Option<f64>,
}

/// What to do when the queue finishes.
pub const WHEN_DONE: [&str; 3] = ["Nothing", "Notify", "Open output folder"];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueueSummary {
    pub done: usize,
    pub failed: usize,
}

#[derive(Debug, Default)]
pub struct QueueState {
    pub jobs: Vec<QueueJob>,
    next_id: u64,
    pub running: bool,
    pub paused: bool,
    /// Jobs of the current run, or of the last one while nothing runs.
    run: BTreeSet<u64>,
    /// Jobs of that run that succeeded, in the order they finished.
    completed: Vec<u64>,
    pub started: Option<Instant>,
    pub when_done: usize,
}

impl QueueState {
    pub fn add(&mut self, job: NewJob) -> u64 {
        self.next_id += 1;
        let name = job
            .input
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.jobs.push(QueueJob {
            id: self.next_id,
            name,
            source_bytes: std::fs::metadata(&job.input).ok().map(|file| file.len()),
            input: job.input,
            output: job.output,
            kind: job.kind,
            settings: job.settings,
            metadata: job.metadata,
            summary: job.summary,
            execution: job.execution,
            status: JobStatus::Queued,
            percent: 0,
            note: None,
            progress: None,
            report: None,
        });
        self.next_id
    }

    /// Jobs that are running or waiting, shown as the sidebar badge.
    pub fn active_count(&self) -> usize {
        self.jobs
            .iter()
            .filter(|job| job.status.is_active())
            .count()
    }

    pub fn queued(&self) -> Vec<&QueueJob> {
        self.jobs
            .iter()
            .filter(|job| job.status == JobStatus::Queued)
            .collect()
    }

    /// Fails the waiting jobs that re-encode video, with `reason`. Used when encoder detection
    /// failed, so the user sees why instead of a misleading "encoder unavailable". Jobs that
    /// copy the video do not need an encoder and stay queued. Returns the failed jobs' ids.
    pub fn fail_jobs_needing_encoder(&mut self, reason: &str) -> Vec<u64> {
        let mut failed = Vec::new();
        for job in &mut self.jobs {
            if job.status == JobStatus::Queued
                && matches!(
                    job.settings.video,
                    kestrel_core::transcode::VideoSettings::Encode(_)
                )
            {
                job.status = JobStatus::Failed(reason.to_owned());
                failed.push(job.id);
            }
        }
        failed
    }

    pub fn current(&self) -> Option<&QueueJob> {
        self.jobs
            .iter()
            .find(|job| job.status == JobStatus::Encoding)
    }

    /// Jobs of the current run that were not cancelled.
    fn run_jobs(&self) -> impl Iterator<Item = &QueueJob> {
        self.jobs
            .iter()
            .filter(|job| self.run.contains(&job.id) && job.status != JobStatus::Cancelled)
    }

    /// Position of the running job among the jobs of this run, as `(index, total)`. Jobs added
    /// meanwhile count too, as they run next.
    pub fn position(&self) -> Option<(usize, usize)> {
        let current = self
            .run_jobs()
            .position(|job| job.status == JobStatus::Encoding)?;
        let added = self
            .jobs
            .iter()
            .filter(|job| job.status == JobStatus::Queued && !self.run.contains(&job.id))
            .count();
        Some((current + 1, self.run_jobs().count() + added))
    }

    pub fn find(&self, id: u64) -> Option<&QueueJob> {
        self.jobs.iter().find(|job| job.id == id)
    }

    pub fn find_mut(&mut self, id: u64) -> Option<&mut QueueJob> {
        self.jobs.iter_mut().find(|job| job.id == id)
    }

    pub fn remove(&mut self, id: u64) {
        self.jobs
            .retain(|job| job.id != id || job.status == JobStatus::Encoding);
    }

    /// Queues a failed, cancelled or skipped job again. It gets a new id, so nothing meant for
    /// the earlier attempt (a stop request, a late event) reaches the new one.
    pub fn retry(&mut self, id: u64) {
        let next = self.next_id + 1;
        if let Some(job) = self.find_mut(id)
            && matches!(
                job.status,
                JobStatus::Failed(_) | JobStatus::Cancelled | JobStatus::Skipped
            )
        {
            job.id = next;
            job.status = JobStatus::Queued;
            job.percent = 0;
            job.note = None;
            job.progress = None;
            job.report = None;
            self.next_id = next;
        }
    }

    pub fn clear_finished(&mut self) {
        self.jobs.retain(|job| job.status.is_active());
    }

    /// Marks the queue as running `jobs`. `continuing` keeps the clock and the job count of the
    /// run before it: the jobs were added while that one was going.
    pub fn begin_run(&mut self, jobs: impl IntoIterator<Item = u64>, continuing: bool) {
        if !continuing || self.started.is_none() {
            self.run.clear();
            self.completed.clear();
            self.started = Some(Instant::now());
        }
        self.run.extend(jobs);
        self.running = true;
        self.paused = false;
    }

    /// Combined stats of the running jobs: throughput adds up, the time left is the longest.
    pub fn live(&self) -> LiveStats {
        let readings: Vec<&JobProgress> = self
            .jobs
            .iter()
            .filter(|job| job.status == JobStatus::Encoding)
            .filter_map(|job| job.progress.as_ref())
            .collect();
        let sum = |pick: fn(&JobProgress) -> Option<f64>| {
            let values: Vec<f64> = readings.iter().copied().filter_map(pick).collect();
            (!values.is_empty()).then(|| values.iter().sum())
        };
        LiveStats {
            // The first readings come before any frame is through.
            fps: sum(|reading| reading.fps.filter(|fps| *fps >= 0.05)),
            speed: sum(|reading| reading.speed),
            eta_seconds: readings
                .iter()
                .filter_map(|reading| reading.eta_seconds)
                .reduce(f64::max),
        }
    }

    /// Finished and failed jobs of the last run, for the top bar's status pill.
    pub fn summary(&self) -> QueueSummary {
        QueueSummary {
            done: self
                .run_jobs()
                .filter(|job| job.status == JobStatus::Done)
                .count(),
            failed: self
                .run_jobs()
                .filter(|job| matches!(job.status, JobStatus::Failed(_)))
                .count(),
        }
    }

    /// The newest file the last run wrote. A retried job keeps its row, so the lowest row is not
    /// always the last to finish.
    pub fn last_output(&self) -> Option<PathBuf> {
        self.completed
            .iter()
            .rev()
            .filter_map(|id| self.jobs.iter().find(|job| job.id == *id))
            .map(|job| job.output_path().clone())
            .find(|path| path.exists())
    }

    pub fn elapsed_seconds(&self) -> f64 {
        self.started
            .map_or(0.0, |started| started.elapsed().as_secs_f64())
    }

    /// Folds one worker event into the queue. Events of jobs the user removed are ignored.
    pub fn apply(&mut self, event: &WorkerEvent) {
        match event {
            WorkerEvent::JobUpdated {
                job_id,
                status,
                percent,
                detail,
            } => {
                let Some(job) = self.find_mut(*job_id) else {
                    return;
                };
                job.percent = (*percent).min(100);
                job.status = match status {
                    FileStatus::Pending => JobStatus::Queued,
                    FileStatus::Processing => JobStatus::Encoding,
                    FileStatus::Success => JobStatus::Done,
                    FileStatus::Skipped => JobStatus::Skipped,
                    FileStatus::Error => {
                        JobStatus::Failed(detail.clone().unwrap_or_else(|| "Failed".into()))
                    }
                    FileStatus::Cancelled => JobStatus::Cancelled,
                };
                if *status == FileStatus::Processing {
                    job.note.clone_from(detail);
                } else {
                    job.note = None;
                    job.progress = None;
                }
                if *status == FileStatus::Success && !self.completed.contains(job_id) {
                    self.completed.push(*job_id);
                }
            }
            WorkerEvent::JobNote {
                job_id,
                text,
                percent,
            } => {
                if let Some(job) = self.find_mut(*job_id) {
                    job.note = Some(text.clone());
                    job.percent = (*percent).min(100);
                    // Speed and time left belong to the encode, not to what runs now.
                    job.progress = None;
                }
            }
            WorkerEvent::Progress { job_id, progress } => {
                if let Some(job) = self.find_mut(*job_id) {
                    job.percent = progress.percent.min(100);
                    job.status = JobStatus::Encoding;
                    job.note = None;
                    job.progress = Some(*progress);
                }
            }
            WorkerEvent::JobFinished { job_id, report } => {
                if let Some(job) = self.find_mut(*job_id) {
                    job.report = Some(report.clone());
                }
            }
            WorkerEvent::BatchFinished { cancelled, .. } => self.end_run(*cancelled),
            _ => {}
        }
    }

    fn end_run(&mut self, cancelled: bool) {
        self.running = false;
        self.paused = false;
        if cancelled {
            // Jobs added while the queue ran were not part of what was stopped; they stay.
            for job in &mut self.jobs {
                if job.status.is_active() && self.run.contains(&job.id) {
                    job.status = JobStatus::Cancelled;
                    job.progress = None;
                }
            }
        }
    }

    /// The worker ended without saying so: nothing will report on its jobs any more. Returns
    /// the jobs that were running.
    pub fn abandon_run(&mut self, reason: &str) -> Vec<u64> {
        self.end_run(false);
        let mut lost = Vec::new();
        for job in &mut self.jobs {
            if job.status == JobStatus::Encoding {
                job.status = JobStatus::Failed(reason.to_owned());
                job.progress = None;
                lost.push(job.id);
            }
        }
        lost
    }
}

#[cfg(test)]
pub mod fixtures {
    use super::*;
    use kestrel_core::inputs::{ExistingPolicy, OutputTarget};
    use kestrel_core::worker::RemuxEngine;

    pub fn job(input: &str, output: &str) -> NewJob {
        NewJob {
            input: input.into(),
            output: output.into(),
            kind: JobKind::Transcode,
            settings: JobSettings::default(),
            metadata: MediaMetadata::default(),
            summary: "x265".to_owned(),
            execution: JobExecution {
                remux_engine: RemuxEngine::Ffmpeg,
                existing: ExistingPolicy::Rename,
                dry_run: false,
                output_target: OutputTarget::File(output.into()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue_with_jobs(count: usize) -> QueueState {
        let mut queue = QueueState::default();
        for index in 0..count {
            queue.add(fixtures::job(
                &format!("in{index}.mkv"),
                &format!("out{index}.mkv"),
            ));
        }
        queue
    }

    #[test]
    fn detection_failure_fails_encode_jobs_but_not_copy_jobs() {
        use kestrel_core::transcode::{VideoEncode, VideoSettings};
        let mut queue = queue_with_jobs(2);
        queue.jobs[0].settings.video = VideoSettings::Encode(VideoEncode::default());
        let reason = "Encoder detection failed: timed out after 15 s";
        let failed = queue.fail_jobs_needing_encoder(reason);
        assert_eq!(failed, vec![1]);
        assert_eq!(queue.jobs[0].status, JobStatus::Failed(reason.to_owned()));
        assert_eq!(queue.jobs[1].status, JobStatus::Queued);
        assert_eq!(queue.queued().len(), 1);
    }

    #[test]
    fn badge_counts_active_and_queued_jobs() {
        let mut queue = queue_with_jobs(3);
        assert_eq!(queue.active_count(), 3);
        queue.apply(&WorkerEvent::JobUpdated {
            job_id: 1,
            status: FileStatus::Success,
            percent: 100,
            detail: None,
        });
        queue.apply(&WorkerEvent::JobUpdated {
            job_id: 2,
            status: FileStatus::Error,
            percent: 0,
            detail: Some("boom".to_owned()),
        });
        assert_eq!(queue.active_count(), 1);
        assert_eq!(queue.jobs[1].status, JobStatus::Failed("boom".to_owned()));
    }

    fn progress(job_id: u64, fps: f64, eta: f64) -> WorkerEvent {
        WorkerEvent::Progress {
            job_id,
            progress: JobProgress {
                percent: 10,
                fps: Some(fps),
                speed: Some(1.0),
                eta_seconds: Some(eta),
                ..JobProgress::default()
            },
        }
    }

    #[test]
    fn a_step_before_or_after_the_encode_moves_the_bar_and_drops_the_encode_figures() {
        let mut queue = queue_with_jobs(1);
        queue.apply(&progress(1, 30.0, 12.0));
        queue.apply(&WorkerEvent::JobNote {
            job_id: 1,
            text: "VMAF 95: test 1 at CRF 23".to_owned(),
            percent: 40,
        });
        assert_eq!(queue.jobs[0].percent, 40);
        assert_eq!(queue.jobs[0].progress, None);
        assert!(queue.jobs[0].note.as_ref().unwrap().contains("test 1"));
    }

    fn update(job_id: u64, status: FileStatus) -> WorkerEvent {
        WorkerEvent::JobUpdated {
            job_id,
            status,
            percent: 0,
            detail: None,
        }
    }

    #[test]
    fn progress_updates_the_running_job_and_live_stats() {
        let mut queue = queue_with_jobs(2);
        queue.begin_run([1, 2], false);
        queue.apply(&progress(2, 71.4, 862.0));
        assert_eq!(queue.current().map(|job| job.id), Some(2));
        assert_eq!(queue.jobs[1].percent, 10);
        assert_eq!(queue.live().fps, Some(71.4));
        assert_eq!(queue.position(), Some((2, 2)));
    }

    #[test]
    fn parallel_jobs_add_up_their_live_stats() {
        let mut queue = queue_with_jobs(3);
        queue.apply(&progress(1, 30.0, 100.0));
        queue.apply(&progress(2, 20.0, 400.0));
        let live = queue.live();
        assert_eq!((live.fps, live.speed), (Some(50.0), Some(2.0)));
        assert_eq!(live.eta_seconds, Some(400.0));
        // A finished job leaves the totals.
        queue.apply(&update(2, FileStatus::Success));
        let live = queue.live();
        assert_eq!((live.fps, live.eta_seconds), (Some(30.0), Some(100.0)));
        assert_eq!(queue.jobs[1].status, JobStatus::Done);
    }

    #[test]
    fn a_cancelled_run_leaves_jobs_added_meanwhile_and_retry_gets_a_new_id() {
        let mut queue = queue_with_jobs(2);
        queue.begin_run([1, 2], false);
        queue.add(fixtures::job("late.mkv", "late-out.mkv"));
        queue.apply(&WorkerEvent::BatchFinished {
            cancelled: true,
            elapsed_seconds: 1.0,
        });
        assert!(!queue.running);
        let statuses: Vec<_> = queue.jobs.iter().map(|job| job.status.clone()).collect();
        assert_eq!(
            statuses,
            [
                JobStatus::Cancelled,
                JobStatus::Cancelled,
                JobStatus::Queued
            ]
        );
        queue.retry(1);
        assert_eq!((queue.jobs[0].id, queue.jobs[0].percent), (4, 0));
        assert_eq!(queue.jobs[0].status, JobStatus::Queued);
        // A late event of the first attempt no longer reaches the job.
        queue.apply(&update(1, FileStatus::Cancelled));
        assert_eq!(queue.jobs[0].status, JobStatus::Queued);
        queue.remove(2);
        assert_eq!(queue.jobs.len(), 2);
    }

    #[test]
    fn position_and_summary_cover_only_the_current_run() {
        let mut queue = queue_with_jobs(1);
        queue.begin_run([1], false);
        queue.apply(&update(1, FileStatus::Success));
        queue.apply(&WorkerEvent::BatchFinished {
            cancelled: false,
            elapsed_seconds: 1.0,
        });
        queue.add(fixtures::job("b.mkv", "b-out.mkv"));
        queue.begin_run([2], false);
        queue.apply(&progress(2, 1.0, 1.0));
        assert_eq!(queue.position(), Some((1, 1)));
        assert_eq!(queue.summary().done, 0);
        // A job added while it runs is counted, and joins the same run when it starts.
        queue.add(fixtures::job("c.mkv", "c-out.mkv"));
        assert_eq!(queue.position(), Some((1, 2)));
        queue.apply(&update(2, FileStatus::Success));
        queue.begin_run([3], true);
        queue.apply(&progress(3, 1.0, 1.0));
        assert_eq!(queue.position(), Some((2, 2)));
        assert_eq!(queue.summary().done, 1);
    }

    #[test]
    fn the_last_output_is_the_one_that_finished_last() {
        // Files that exist, so the outputs count as written.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let [first, second] = ["Cargo.toml", "src/main.rs"].map(|name| root.join(name));
        let mut queue = QueueState::default();
        for output in [&first, &second] {
            queue.add(fixtures::job("in.mkv", &output.to_string_lossy()));
        }
        queue.begin_run([1, 2], false);
        assert_eq!(queue.last_output(), None);
        queue.apply(&update(1, FileStatus::Error));
        queue.retry(1);
        queue.apply(&update(2, FileStatus::Success));
        assert_eq!(queue.last_output(), Some(second));
        // The retried job keeps the first row and finishes last.
        queue.begin_run([3], true);
        queue.apply(&update(3, FileStatus::Success));
        assert_eq!(queue.last_output(), Some(first));
        queue.begin_run([], false);
        assert_eq!(queue.last_output(), None);
    }

    #[test]
    fn a_lost_worker_fails_the_jobs_it_was_running() {
        let mut queue = queue_with_jobs(2);
        queue.begin_run([1, 2], false);
        queue.apply(&progress(1, 1.0, 1.0));
        assert_eq!(queue.abandon_run("gone"), vec![1]);
        assert_eq!(queue.jobs[0].status, JobStatus::Failed("gone".to_owned()));
        assert_eq!(queue.jobs[1].status, JobStatus::Queued);
        assert!(!queue.running);
    }

    #[test]
    fn running_jobs_are_not_removed() {
        let mut queue = queue_with_jobs(1);
        queue.jobs[0].status = JobStatus::Encoding;
        queue.remove(1);
        assert_eq!(queue.jobs.len(), 1);
    }
}
