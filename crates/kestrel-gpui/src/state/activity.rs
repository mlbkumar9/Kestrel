//! Activity: what each job did, and the log lines with time, level and message.

use kestrel_core::worker::{FileStatus, LogLevel, WorkerEvent};

use super::job_details::{self, JobRecord};
use super::queue::QueueState;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Level {
    Info,
    Cmd,
    Done,
    Warn,
    Error,
}

impl Level {
    pub fn label(self) -> &'static str {
        match self {
            Self::Info => "INFO ",
            Self::Cmd => "CMD  ",
            Self::Done => "DONE ",
            Self::Warn => "WARN ",
            Self::Error => "ERROR",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LogLine {
    pub time: String,
    pub level: Level,
    pub message: String,
    /// The job this line belongs to, when it belongs to one.
    pub job: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct ActivityLog {
    pub lines: Vec<LogLine>,
    /// Every job that has run, oldest first. They outlive the queue's own list, which the user
    /// can clear.
    pub records: Vec<JobRecord>,
    /// Job the view is filtered to; `None` shows everything.
    pub filter: Option<u64>,
    /// Shows the quality table in place of the job list.
    pub show_quality: bool,
    /// Warnings and errors logged since Activity was last opened.
    pub unread: usize,
}

const MAX_LINES: usize = 5000;

impl ActivityLog {
    pub fn push(&mut self, level: Level, message: impl Into<String>, job: Option<u64>) {
        if matches!(level, Level::Warn | Level::Error) {
            self.unread += 1;
        }
        self.lines.push(LogLine {
            time: clock_time(),
            level,
            message: message.into(),
            job,
        });
        if self.lines.len() > MAX_LINES {
            self.lines.drain(..self.lines.len() - MAX_LINES);
        }
    }

    pub fn mark_read(&mut self) {
        self.unread = 0;
    }

    /// Writes down one worker event. Call it before the queue takes the event in.
    pub fn record(&mut self, event: &WorkerEvent, queue: &QueueState) {
        match event {
            WorkerEvent::Log(text) => self.push(Level::Info, text.clone(), None),
            WorkerEvent::Command {
                job_id, display, ..
            } => self.push(Level::Cmd, display.clone(), Some(*job_id)),
            WorkerEvent::JobLog {
                job_id,
                level,
                text,
            } => {
                let level = match level {
                    LogLevel::Info => Level::Info,
                    LogLevel::Warning => Level::Warn,
                    LogLevel::Error => Level::Error,
                };
                self.push(level, text.clone(), Some(*job_id));
            }
            WorkerEvent::JobFinished { job_id, report } => {
                for warning in &report.warnings {
                    self.push(Level::Warn, warning.clone(), Some(*job_id));
                }
                if report.error.is_none() {
                    let text = job_details::done_line(report);
                    self.push(Level::Done, text, Some(*job_id));
                }
                if let Some(record) = self.record_mut(*job_id) {
                    record.report = Some(report.clone());
                }
            }
            WorkerEvent::JobUpdated {
                job_id,
                status,
                detail,
                ..
            } => self.record_status(*job_id, *status, detail.as_deref(), queue),
            WorkerEvent::Progress { .. }
            | WorkerEvent::JobNote { .. }
            | WorkerEvent::BatchFinished { .. } => {}
        }
    }

    fn record_status(
        &mut self,
        id: u64,
        status: FileStatus,
        detail: Option<&str>,
        queue: &QueueState,
    ) {
        if self.record_mut(id).is_none() {
            // Jobs stopped or removed before they started leave no trace.
            let Some(job) = queue.find(id).filter(|_| status != FileStatus::Cancelled) else {
                return;
            };
            self.records.push(JobRecord::new(job, clock_time()));
        }
        let detail = detail.unwrap_or_default();
        match status {
            FileStatus::Processing => {
                let text = if detail.is_empty() { "Started" } else { detail };
                self.push(Level::Info, text, Some(id));
            }
            FileStatus::Error => self.push(Level::Error, detail, Some(id)),
            FileStatus::Skipped => {
                self.push(Level::Warn, format!("Skipped: {detail}"), Some(id));
            }
            FileStatus::Cancelled => self.push(Level::Info, detail, Some(id)),
            FileStatus::Pending | FileStatus::Success => {}
        }
        if let Some(record) = self.record_mut(id) {
            record.set_status(status, detail, clock_time());
        }
    }

    /// Notes a job that failed before or without the worker saying so.
    pub fn record_failure(&mut self, id: u64, reason: &str, queue: &QueueState) {
        self.record_status(id, FileStatus::Error, Some(reason), queue);
    }

    pub fn job(&self, id: u64) -> Option<&JobRecord> {
        self.records.iter().find(|record| record.id == id)
    }

    fn record_mut(&mut self, id: u64) -> Option<&mut JobRecord> {
        self.records.iter_mut().find(|record| record.id == id)
    }

    /// The job the view is filtered to.
    pub fn shown_job(&self) -> Option<&JobRecord> {
        self.filter.and_then(|id| self.job(id))
    }

    pub fn visible(&self) -> Vec<&LogLine> {
        self.lines
            .iter()
            .filter(|line| self.filter.is_none() || line.job == self.filter)
            .collect()
    }

    /// The message as the view shows it: named after its job unless only that job is shown.
    pub fn line_text(&self, line: &LogLine) -> String {
        match line.job.filter(|_| self.filter.is_none()) {
            Some(id) => match self.job(id) {
                Some(record) => format!("{}: {}", record.name, line.message),
                None => line.message.clone(),
            },
            None => line.message.clone(),
        }
    }

    /// What the view shows, as text: the details of the jobs and the log.
    pub fn as_text(&self) -> String {
        let mut parts: Vec<String> = self
            .records
            .iter()
            .filter(|record| self.filter.is_none_or(|id| id == record.id))
            .map(JobRecord::as_text)
            .collect();
        if self.filter.is_none()
            && let Some(table) = job_details::score_table(&self.records)
        {
            parts.insert(0, table);
        }
        let lines: Vec<String> = self
            .visible()
            .iter()
            .map(|line| {
                let text = self.line_text(line);
                format!("{}  {}  {text}", line.time, line.level.label())
            })
            .collect();
        parts.push(lines.join("\n"));
        parts.join("\n\n")
    }

    /// Empties the log and forgets the jobs that have ended.
    pub fn clear(&mut self) {
        self.lines.clear();
        self.records.retain(|record| !record.ended());
        self.filter = None;
        self.show_quality = false;
        self.unread = 0;
    }
}

#[cfg(windows)]
fn local_hms() -> (u32, u32, u32) {
    #[repr(C)]
    #[derive(Default)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    unsafe extern "system" {
        fn GetLocalTime(time: *mut SystemTime);
    }
    let mut time = SystemTime::default();
    // SAFETY: GetLocalTime only writes a SYSTEMTIME through the valid pointer it is given.
    unsafe { GetLocalTime(&mut time) };
    (
        u32::from(time.hour),
        u32::from(time.minute),
        u32::from(time.second),
    )
}

#[cfg(unix)]
fn local_hms() -> (u32, u32, u32) {
    // SAFETY: `time` accepts a null pointer, and `localtime_r` only writes the `tm` it is given.
    let time = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut time: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut time);
        time
    };
    (time.tm_hour as u32, time.tm_min as u32, time.tm_sec as u32)
}

pub fn clock_time() -> String {
    let (hour, minute, second) = local_hms();
    format!("{hour:02}:{minute:02}:{second:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::queue::fixtures;

    #[test]
    fn only_warnings_and_errors_count_as_unread() {
        let mut log = ActivityLog::default();
        log.push(Level::Info, "a", None);
        log.push(Level::Cmd, "b", None);
        log.push(Level::Done, "c", None);
        assert_eq!(log.unread, 0);
        log.push(Level::Warn, "d", None);
        log.push(Level::Error, "e", None);
        assert_eq!(log.unread, 2);
        log.mark_read();
        log.push(Level::Warn, "f", None);
        assert_eq!(log.unread, 1);
        log.clear();
        assert_eq!((log.unread, log.lines.len()), (0, 0));
    }

    #[test]
    fn unread_survives_the_line_cap() {
        let mut log = ActivityLog::default();
        for _ in 0..(MAX_LINES + 10) {
            log.push(Level::Warn, "w", None);
        }
        assert_eq!(log.lines.len(), MAX_LINES);
        assert_eq!(log.unread, MAX_LINES + 10);
    }

    #[test]
    fn jobs_with_one_name_keep_separate_records_and_lines() {
        let mut queue = QueueState::default();
        for folder in ["a", "b"] {
            queue.add(fixtures::job(&format!("{folder}/film.mkv"), "out.mkv"));
        }
        let mut log = ActivityLog::default();
        let update = |job_id, status, detail: Option<&str>| WorkerEvent::JobUpdated {
            job_id,
            status,
            percent: 0,
            detail: detail.map(str::to_owned),
        };
        log.record(&update(1, FileStatus::Processing, None), &queue);
        log.record(&update(2, FileStatus::Processing, None), &queue);
        log.record(
            &WorkerEvent::Command {
                job_id: 2,
                executable: "ffmpeg".into(),
                arguments: Vec::new(),
                display: "ffmpeg -i error.mkv".to_owned(),
            },
            &queue,
        );
        // A command line is a command line, whatever words are in it.
        assert_eq!(log.lines[2].level, Level::Cmd);
        assert_eq!(log.unread, 0);
        assert!(log.as_text().contains("film.mkv: ffmpeg -i error.mkv"));
        // A failure is logged once, also after the queue was cleared.
        queue.jobs.clear();
        log.record(&update(1, FileStatus::Error, Some("boom")), &queue);
        assert_eq!(log.unread, 1);
        log.filter = Some(1);
        assert_eq!(log.visible().len(), 2);
        assert!(!log.as_text().contains("ffmpeg"));
        assert!(log.shown_job().unwrap().ended());
        // Clearing keeps the job that still runs.
        log.clear();
        assert_eq!(log.records.len(), 1);
        assert_eq!((log.records[0].id, log.filter), (2, None));
    }

    #[test]
    fn clock_has_hh_mm_ss_shape() {
        let clock = clock_time();
        assert_eq!(clock.len(), 8);
        assert_eq!(clock.matches(':').count(), 2);
    }
}
