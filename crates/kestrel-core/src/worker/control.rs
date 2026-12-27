//! Pausing and stopping a queue, and the tool processes it has running.

use std::collections::{HashMap, HashSet};
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::target_quality::TargetControl;

/// Shared switchboard of one queue. Clones control the same queue.
#[derive(Clone, Default)]
pub struct WorkerControl {
    /// Jobs asked to stop on their own, by id.
    stopped_jobs: Arc<Mutex<HashSet<u64>>>,
    paused: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    /// Running tool processes by job id (a queue runs several jobs at once).
    pub(super) children: Arc<Mutex<HashMap<u64, Child>>>,
    /// Running VMAF searches by job id; each ends its own tool processes.
    searches: Arc<Mutex<HashMap<u64, Arc<TargetControl>>>>,
    /// Queue threads that have not ended yet.
    active: Arc<AtomicUsize>,
}

impl WorkerControl {
    pub fn reset(&self) {
        if let Ok(mut jobs) = self.stopped_jobs.lock() {
            jobs.clear();
        }
        self.paused.store(false, Ordering::SeqCst);
        self.cancelled.store(false, Ordering::SeqCst);
    }

    /// Holds back jobs that have not started; a running job goes on to its end.
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Stops the whole queue and ends every running tool process.
    pub fn stop(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Ok(mut children) = self.children.lock() {
            for child in children.values_mut() {
                let _ = child.kill();
            }
        }
        if let Ok(searches) = self.searches.lock() {
            for search in searches.values() {
                search.cancel();
            }
        }
    }

    /// Stops one job, running or waiting; the rest of the queue goes on.
    pub fn stop_job(&self, id: u64) {
        if let Ok(mut jobs) = self.stopped_jobs.lock() {
            jobs.insert(id);
            if let Ok(mut children) = self.children.lock()
                && let Some(child) = children.get_mut(&id)
            {
                let _ = child.kill();
            }
        }
        if let Ok(searches) = self.searches.lock()
            && let Some(search) = searches.get(&id)
        {
            search.cancel();
        }
    }

    /// Waits until the queue has ended and removed its partial files. False when it is still
    /// running after `timeout`.
    pub fn wait_until_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while self.active.load(Ordering::SeqCst) > 0 {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        true
    }

    /// Counts a queue as running until the returned guard is dropped.
    pub(super) fn mark_active(&self) -> ActiveQueue {
        self.active.fetch_add(1, Ordering::SeqCst);
        ActiveQueue(self.active.clone())
    }

    /// Sleeps while the queue is paused. False when it was stopped.
    pub(super) fn wait_while_paused(&self) -> bool {
        while self.paused.load(Ordering::SeqCst) && !self.is_cancelled() {
            std::thread::sleep(Duration::from_millis(80));
        }
        !self.is_cancelled()
    }

    pub(super) fn job_stopped(&self, id: u64) -> bool {
        self.stopped_jobs
            .lock()
            .is_ok_and(|jobs| jobs.contains(&id))
    }

    /// The job, or the queue it belongs to, was asked to stop.
    pub(super) fn stop_requested(&self, id: u64) -> bool {
        self.is_cancelled() || self.job_stopped(id)
    }

    /// Hands a started process over, ending it at once when its job was stopped meanwhile.
    pub(super) fn register_child(&self, job_id: u64, mut child: Child) -> Result<(), String> {
        // Same lock order as `stop_job`, so a stop request either sees the child or is seen here.
        let jobs = self.stopped_jobs.lock().ok();
        let mut children = match self.children.lock() {
            Ok(children) => children,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(
                    "Could not register child process: process-control lock is poisoned".to_owned(),
                );
            }
        };
        if self.is_cancelled() || jobs.as_ref().is_some_and(|jobs| jobs.contains(&job_id)) {
            let _ = child.kill();
        }
        children.insert(job_id, child);
        Ok(())
    }

    /// Lets a stop request reach the VMAF search of a job until the returned guard is dropped.
    pub(super) fn begin_search(&self, job_id: u64) -> SearchGuard<'_> {
        let search = Arc::new(TargetControl::default());
        if let Ok(mut searches) = self.searches.lock() {
            searches.insert(job_id, search.clone());
        }
        // A stop that came before the search was registered is seen here.
        if self.stop_requested(job_id) {
            search.cancel();
        }
        SearchGuard {
            control: self,
            job_id,
            search,
        }
    }

    /// Removes and returns the process registered for `id`.
    pub(super) fn take_child(&self, id: u64) -> Option<Child> {
        self.children
            .lock()
            .ok()
            .and_then(|mut children| children.remove(&id))
    }
}

pub(super) struct SearchGuard<'a> {
    control: &'a WorkerControl,
    job_id: u64,
    pub search: Arc<TargetControl>,
}

impl Drop for SearchGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut searches) = self.control.searches.lock() {
            searches.remove(&self.job_id);
        }
    }
}

pub(super) struct ActiveQueue(Arc<AtomicUsize>);

impl Drop for ActiveQueue {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}
