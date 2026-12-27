//! Which job runs next, and which output paths running jobs hold.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::encoders::EncoderSet;
use crate::inputs::ExistingPolicy;
use crate::transcode::JobSettings;

use super::{HARDWARE_ENCODER_SESSIONS, JobSpec, QueueSpec, WorkerControl};

/// Hands queue jobs to the worker threads in order, holding back hardware encoder jobs beyond
/// [`HARDWARE_ENCODER_SESSIONS`].
pub(super) struct Scheduler {
    state: Mutex<SchedulerState>,
    released: std::sync::Condvar,
    hardware: Vec<bool>,
}

struct SchedulerState {
    pending: std::collections::VecDeque<usize>,
    hardware_running: usize,
}

impl Scheduler {
    pub(super) fn new(spec: &QueueSpec) -> Self {
        Self {
            state: Mutex::new(SchedulerState {
                pending: (0..spec.jobs.len()).collect(),
                hardware_running: 0,
            }),
            released: std::sync::Condvar::new(),
            hardware: spec
                .jobs
                .iter()
                .map(|job| uses_hardware_encoder(job, &spec.encoders))
                .collect(),
        }
    }

    /// The next job to run, or `None` when the queue is cancelled or empty. Waits while the
    /// queue is paused and while only hardware jobs remain and every session is taken.
    pub(super) fn next(&self, control: &WorkerControl) -> Option<usize> {
        loop {
            if !control.wait_while_paused() {
                return None;
            }
            let mut state = self.state.lock().ok()?;
            if state.pending.is_empty() {
                return None;
            }
            let free = state.hardware_running < HARDWARE_ENCODER_SESSIONS;
            if let Some(position) = state
                .pending
                .iter()
                .position(|index| free || !self.hardware[*index])
            {
                let index = state.pending.remove(position)?;
                if self.hardware[index] {
                    state.hardware_running += 1;
                }
                return Some(index);
            }
            let _ = self
                .released
                .wait_timeout(state, std::time::Duration::from_millis(100));
        }
    }

    pub(super) fn finish(&self, index: usize) {
        if self.hardware[index]
            && let Ok(mut state) = self.state.lock()
        {
            state.hardware_running = state.hardware_running.saturating_sub(1);
        }
        self.released.notify_all();
    }

    pub(super) fn take_pending(&self) -> Vec<usize> {
        self.state
            .lock()
            .map(|mut state| state.pending.drain(..).collect())
            .unwrap_or_default()
    }
}

fn uses_hardware_encoder(job: &JobSpec, encoders: &EncoderSet) -> bool {
    matches!(
        crate::transcode::resolve_job_settings(&job.settings, encoders),
        Ok(JobSettings {
            video: crate::transcode::VideoSettings::Encode(crate::transcode::VideoEncode {
                encoder: crate::transcode::VideoEncoder::Hardware { .. },
                ..
            }),
            ..
        })
    )
}

/// Output paths that running jobs are writing, so two parallel jobs never pick the same name.
#[derive(Debug, Default)]
pub(super) struct OutputClaims {
    pub(super) paths: Mutex<std::collections::HashSet<PathBuf>>,
}

/// Releases a claimed output path when the job ends.
#[derive(Debug)]
pub(super) struct OutputClaim<'a> {
    claims: &'a OutputClaims,
    path: PathBuf,
}

impl Drop for OutputClaim<'_> {
    fn drop(&mut self) {
        if let Ok(mut paths) = self.claims.paths.lock() {
            paths.remove(&self.path);
        }
    }
}

/// Picks the output path for a job under the existing-file policy and claims it for the
/// job's lifetime. `Ok(None)` means the job is skipped because the output is taken.
pub(super) fn queue_output<'a>(
    output: &Path,
    existing: ExistingPolicy,
    dry_run: bool,
    claims: &'a OutputClaims,
) -> Result<Option<(PathBuf, Option<OutputClaim<'a>>)>, String> {
    let mut claimed = claims
        .paths
        .lock()
        .map_err(|_| "Output reservation lock is poisoned".to_owned())?;
    // A dry run writes nothing, so only files on disk count as taken.
    let taken = |path: &Path| path.exists() || (!dry_run && claimed.contains(path));
    let chosen = if dry_run || existing != ExistingPolicy::Skip || !taken(output) {
        if existing == ExistingPolicy::Rename && taken(output) {
            let stem = output.file_stem().unwrap_or_default().to_string_lossy();
            let extension = output.extension().unwrap_or_default().to_string_lossy();
            (2..1000)
                .map(|suffix| output.with_file_name(format!("{stem} ({suffix}).{extension}")))
                .find(|candidate| !taken(candidate))
                .ok_or_else(|| "Could not find an unused output name".to_owned())?
        } else if existing == ExistingPolicy::Overwrite && !dry_run && claimed.contains(output) {
            return Err(format!(
                "Another running job is already writing {}",
                output.display()
            ));
        } else {
            output.to_path_buf()
        }
    } else {
        return Ok(None);
    };
    if dry_run {
        return Ok(Some((chosen, None)));
    }
    claimed.insert(chosen.clone());
    Ok(Some((
        chosen.clone(),
        Some(OutputClaim {
            claims,
            path: chosen,
        }),
    )))
}
