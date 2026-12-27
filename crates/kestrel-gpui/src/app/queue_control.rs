//! Adding jobs to the queue, running it and following the jobs.

use std::sync::{Arc, mpsc};
use std::time::Duration;

use gpui::{AnyElement, Context, FontWeight, MouseButton, Window, div, prelude::*, px};
use kestrel_core::inputs::{OutputTarget, SourceFile};
use kestrel_core::mkv::MediaMetadata;
use kestrel_core::worker::{self, JobExecution, JobSpec, QueueSpec, WorkerEvent};

use super::Kestrel;
use super::outputs::{per_file_title, plan_remux_outputs, plan_transcode_outputs};
use crate::state::Page;
use crate::state::activity::Level;
use crate::state::format::format_clock;
use crate::state::library::Probe;
use crate::state::queue::{JobKind, JobStatus, NewJob};
use crate::state::remux::core_track_edits;
use crate::widgets::overlay::{overlay_panel, scrim};
use crate::widgets::{BtnKind, TagKind, button};

/// What a queue row's menu can do to its job.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JobAction {
    Details,
    Stop,
    Retry,
    Remove,
    Reveal,
}

impl Kestrel {
    /// Selected library files that have been read, with their metadata.
    pub(super) fn ready_selected(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Vec<(SourceFile, MediaMetadata)> {
        let selected = self.library.selected();
        if selected.is_empty() {
            self.toast("Select files in the Library first", TagKind::Warn, cx);
            return Vec::new();
        }
        let mut ready = Vec::new();
        let mut failure = None;
        for index in selected {
            let source = &self.library.sources[index];
            match &source.probe {
                Probe::Ready(meta) => ready.push((source.file(), (**meta).clone())),
                Probe::Pending => {}
                Probe::Failed(error) => failure = Some(format!("{}: {error}", source.name)),
            }
        }
        if ready.is_empty() {
            let text = failure.unwrap_or_else(|| "Selected files are not readable yet".to_owned());
            self.toast(text, TagKind::Warn, cx);
        }
        ready
    }

    /// Queues one remux job per selected library file. Returns how many were added.
    pub fn queue_remux(&mut self, cx: &mut Context<Self>) -> usize {
        let ready = self.ready_selected(cx);
        let sources: Vec<SourceFile> = ready.iter().map(|(source, _)| source.clone()).collect();
        let outputs = plan_remux_outputs(&sources, &self.remux.destination, self.remux.container);
        let settings = self.remux.job_settings();
        let summary = self.remux.summary();
        let mut count = 0;
        for ((SourceFile { path, .. }, meta), output) in ready.into_iter().zip(outputs) {
            let mut settings = settings.clone();
            if let Some(edits) = self.remux.edits.get(&path) {
                match core_track_edits(&meta, edits) {
                    Ok(track_edits) => settings.track_edits = track_edits,
                    Err(error) => {
                        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                        self.toast(
                            format!("{}: {error}", name.unwrap_or_default()),
                            TagKind::Bad,
                            cx,
                        );
                        continue;
                    }
                }
            }
            self.queue.add(NewJob {
                execution: self.execution_for(&output, self.remux.dry_run),
                input: path,
                output,
                kind: JobKind::Remux,
                settings,
                metadata: meta,
                summary: summary.clone(),
            });
            count += 1;
        }
        if count > 0 {
            self.toast(
                format!("Added {count} remux job(s) to the queue"),
                TagKind::Ok,
                cx,
            );
        }
        count
    }

    /// Queues transcode jobs for the current source, or every selected source when applying to all.
    pub fn queue_transcode(&mut self, cx: &mut Context<Self>) -> usize {
        let targets: Vec<(SourceFile, MediaMetadata)> = if self.form.apply_to_all {
            self.ready_selected(cx)
        } else {
            match self.library.current_source() {
                Some(source) => match source.metadata() {
                    Some(meta) => vec![(source.file(), meta.clone())],
                    None => {
                        self.toast("The source is still being probed", TagKind::Warn, cx);
                        Vec::new()
                    }
                },
                None => {
                    self.toast("Add a source in the Library first", TagKind::Warn, cx);
                    Vec::new()
                }
            }
        };
        let settings = self.form.to_job_settings();
        let summary = format!(
            "{} - {}",
            self.form.video_summary(),
            self.form.container.label()
        );
        let single = !self.form.apply_to_all;
        // The title field is seeded from the current source's file name. When applying to
        // several sources an untouched title follows each file instead of copying that name.
        let seeded_title = self
            .library
            .current_source()
            .and_then(|source| source.path.file_stem())
            .map(|stem| stem.to_string_lossy().trim().to_owned());
        let sources: Vec<SourceFile> = targets.iter().map(|(source, _)| source.clone()).collect();
        let name = (single && !self.form.save_as.trim().is_empty())
            .then(|| self.form.save_as.trim().to_owned());
        let outputs = plan_transcode_outputs(
            &sources,
            &self.form.folder,
            self.form.container,
            name.as_deref(),
        );
        let mut count = 0;
        for ((SourceFile { path, .. }, meta), output) in targets.into_iter().zip(outputs) {
            let mut settings = settings.clone();
            if !single && let Some(title) = per_file_title(&settings.title, &seeded_title, &path) {
                settings.title = Some(title);
            }
            self.queue.add(NewJob {
                // Dry run is a Remux page option; an encode is always the real thing.
                execution: self.execution_for(&output, false),
                input: path,
                output,
                kind: JobKind::Transcode,
                settings,
                metadata: meta,
                summary: summary.clone(),
            });
            count += 1;
        }
        if count > 0 {
            self.toast(
                format!("Added {count} transcode job(s) to the queue"),
                TagKind::Ok,
                cx,
            );
        }
        count
    }

    /// Ctrl+Enter: queue work for the page the user is on.
    pub fn add_to_queue_for_page(&mut self, cx: &mut Context<Self>) {
        let added = match self.page {
            Page::Remux | Page::Library => self.queue_remux(cx),
            Page::Transcode => self.queue_transcode(cx),
            _ => 0,
        };
        if added > 0 {
            cx.notify();
        }
    }

    /// The run options as they are now, kept with the job so later changes do not reach it.
    fn execution_for(&self, output: &std::path::Path, dry_run: bool) -> JobExecution {
        JobExecution {
            remux_engine: self.remux.engine,
            existing: self.remux.collision,
            dry_run,
            output_target: OutputTarget::File(output.to_path_buf()),
        }
    }

    pub fn start_queue(&mut self, cx: &mut Context<Self>) {
        if self.queue.running {
            let text = if self.queue.queued().is_empty() {
                "The queue is already running"
            } else {
                "The queue is running; waiting jobs start on their own"
            };
            self.toast(text, TagKind::Info, cx);
            return;
        }
        self.launch_queue(false, cx);
    }

    /// Starts the waiting jobs. `continuing` when they were added while the queue ran, so they
    /// belong to that run. Returns whether anything started.
    fn launch_queue(&mut self, continuing: bool, cx: &mut Context<Self>) -> bool {
        if self.queue.queued().is_empty() {
            self.toast("The queue has no waiting jobs", TagKind::Info, cx);
            return false;
        }
        // Detection runs on a worker thread for a few seconds after launch. Starting with an
        // empty set would make every transcode fail with "encoder unavailable", so wait for it.
        let Some(encoders) = self.encoders.clone() else {
            self.start_after_detection = true;
            self.toast(
                "Detecting encoders; the queue starts when detection finishes",
                TagKind::Info,
                cx,
            );
            return false;
        };
        if self.tools.ffmpeg.is_none() && self.tools.mkvmerge.is_none() {
            self.toast("FFmpeg and MKVToolNix were not found", TagKind::Bad, cx);
            return false;
        }
        // Without a detected encoder list every encode would fail as "unavailable". Say why.
        if let Some(reason) = self.encoder_error.clone() {
            for id in self.queue.fail_jobs_needing_encoder(&reason) {
                self.activity.record_failure(id, &reason, &self.queue);
            }
            if self.queue.queued().is_empty() {
                self.toast(reason, TagKind::Bad, cx);
                cx.notify();
                return false;
            }
        }
        let jobs: Vec<JobSpec> = self.queue.queued().iter().map(|job| job.spec()).collect();
        self.queue
            .begin_run(jobs.iter().map(|job| job.id), continuing);
        let spec = QueueSpec {
            jobs,
            tools: self.tools.clone(),
            encoders,
            // Every job carries its own snapshot of these three.
            remux_engine: self.remux.engine,
            existing: self.remux.collision,
            dry_run: false,
            parallel_jobs: self.settings.parallel_job_count(),
            keep_source_dates: self.settings.keep_source_dates,
        };
        let (sender, receiver) = mpsc::channel();
        self.worker_rx = Some(receiver);
        self.queue_done = None;
        worker::start_queue(spec, self.control.clone(), sender, Arc::new(|| {}));
        self.ensure_poller(cx);
        cx.notify();
        true
    }

    pub fn toggle_pause(&mut self, cx: &mut Context<Self>) {
        if self.queue.running {
            self.queue.paused = !self.queue.paused;
            self.control.set_paused(self.queue.paused);
        } else {
            self.start_queue(cx);
        }
        cx.notify();
    }

    pub fn stop_queue(&mut self, cx: &mut Context<Self>) {
        self.control.stop();
        cx.notify();
    }

    pub fn job_action(&mut self, id: u64, action: JobAction, cx: &mut Context<Self>) {
        match action {
            JobAction::Details => {
                self.activity.filter = self.activity.job(id).map(|record| record.id);
                self.go(Page::Activity, cx);
            }
            JobAction::Stop => {
                // The worker holds its own list, so it has to hear about waiting jobs too.
                self.control.stop_job(id);
                if let Some(job) = self.queue.find_mut(id)
                    && job.status == JobStatus::Queued
                {
                    job.status = JobStatus::Cancelled;
                }
            }
            JobAction::Retry => {
                self.queue.retry(id);
                if self.queue.running {
                    self.toast("The job runs after the current ones", TagKind::Info, cx);
                }
            }
            JobAction::Remove => {
                self.control.stop_job(id);
                self.queue.remove(id);
            }
            JobAction::Reveal => {
                if let Some(job) = self.queue.find(id) {
                    let output = job.output_path();
                    let path = if output.exists() {
                        output.clone()
                    } else {
                        output
                            .parent()
                            .filter(|folder| folder.exists())
                            .map_or_else(|| job.input.clone(), std::path::Path::to_path_buf)
                    };
                    cx.reveal_path(&path);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn on_worker_event(&mut self, event: WorkerEvent, cx: &mut Context<Self>) {
        self.activity.record(&event, &self.queue);
        self.queue.apply(&event);
        if let WorkerEvent::BatchFinished { cancelled, .. } = event {
            self.worker_rx = None;
            self.on_run_finished(cancelled, cx);
        }
    }

    fn on_run_finished(&mut self, cancelled: bool, cx: &mut Context<Self>) {
        // Jobs added or retried while the queue ran are still waiting: go on with them.
        if !cancelled && !self.queue.queued().is_empty() && self.launch_queue(true, cx) {
            return;
        }
        let text = if cancelled {
            "Queue stopped".to_owned()
        } else {
            let elapsed = format_clock(self.queue.elapsed_seconds());
            format!("Queue finished in {elapsed}")
        };
        self.activity.push(Level::Done, text.clone(), None);
        let summary = self.queue.summary();
        if !cancelled || summary.failed > 0 {
            self.queue_done = Some((std::time::Instant::now(), summary));
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs(crate::shell::DONE_PILL_SECONDS))
                    .await;
                this.update(cx, |_, cx| cx.notify()).ok();
            })
            .detach();
        }
        if self.settings.notify_when_done || self.queue.when_done == 1 {
            self.toast(text, TagKind::Ok, cx);
        }
        if self.queue.when_done == 2
            && !cancelled
            && let Some(path) = self.queue.last_output()
        {
            cx.reveal_path(&path);
        }
    }

    /// The worker went away without finishing the run, which only a crash in it can cause.
    pub(super) fn on_worker_lost(&mut self, cx: &mut Context<Self>) {
        self.worker_rx = None;
        if !self.queue.running {
            return;
        }
        let reason = "The queue ended unexpectedly";
        for id in self.queue.abandon_run(reason) {
            self.activity.record_failure(id, reason, &self.queue);
        }
        self.toast(reason, TagKind::Bad, cx);
    }

    /// Asked before the window closes. A running queue would be cut off, so the user decides.
    pub fn may_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.queue.running && !self.closing {
            self.close_dialog = true;
            cx.notify();
            return false;
        }
        self.shut_down(cx);
        true
    }

    /// Close button of the client-drawn title bar where the system does not handle it.
    pub fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.may_close(cx) {
            window.remove_window();
        }
    }

    /// The user chose to stop the queue and close.
    pub fn stop_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.closing = true;
        self.close_dialog = false;
        self.request_close(window, cx);
    }

    /// Ends everything that must not outlive the window. The app then waits for the queue to
    /// clean up after itself (see `main`).
    pub(super) fn shut_down(&mut self, cx: &mut Context<Self>) {
        self.control.stop();
        self.preview.clear();
        self.metrics.cancel();
        self.flush_settings(cx);
    }

    pub(super) fn render_close_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.close_dialog {
            return None;
        }
        let t = self.theme();
        let panel = overlay_panel(&t)
            .w(px(420.0))
            .gap(px(14.0))
            .p(px(18.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("The queue is still running"),
            )
            .child(div().text_color(t.muted).child(
                "Closing Kestrel stops the jobs that are running and deletes their unfinished files.",
            ))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        button("close-stop", &t, BtnKind::Default, false)
                            .child("Stop and close")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.stop_and_close(window, cx);
                            })),
                    )
                    .child(
                        button("close-keep", &t, BtnKind::Primary, false)
                            .child("Keep running")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_overlays(window, cx);
                            })),
                    ),
            );
        Some(
            scrim(&t)
                .flex()
                .items_start()
                .justify_center()
                .pt(px(160.0))
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.close_overlays(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(panel)
                .into_any_element(),
        )
    }
}
