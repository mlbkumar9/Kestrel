//! Screenshot and debugging switches read from the environment.

use std::path::PathBuf;

use crate::state::Page;
use crate::state::transcode::Tab;
use crate::theme::Appearance;

/// Screenshot and debugging switches read from the environment.
#[derive(Default)]
pub struct DebugOptions {
    pub page: Option<Page>,
    pub appearance: Option<Appearance>,
    pub tab: Option<Tab>,
    pub palette: bool,
    /// 1 queues the loaded files once probed, 2 also starts the queue.
    pub queue: u8,
    /// Retitles the second audio track of each source and makes it the default one, so the
    /// queued remux carries a track edit.
    pub edit: bool,
    /// Reference and encodes the Metrics page starts with.
    pub metrics: Option<(PathBuf, Vec<PathBuf>)>,
    /// Starts the Metrics run as soon as the files are set.
    pub metrics_run: bool,
}

impl DebugOptions {
    /// Any switch set: such runs must not rewrite the user's saved settings.
    pub fn active(&self) -> bool {
        self.page.is_some()
            || self.appearance.is_some()
            || self.tab.is_some()
            || self.palette
            || self.queue > 0
            || self.edit
            || self.metrics.is_some()
    }

    pub fn from_env() -> Self {
        let var = |name: &str| std::env::var(name).ok();
        Self {
            page: var("KESTREL_DEBUG_PAGE").and_then(|name| Page::from_name(&name)),
            appearance: var("KESTREL_DEBUG_THEME").and_then(|name| {
                Appearance::ALL
                    .into_iter()
                    .find(|appearance| appearance.label().eq_ignore_ascii_case(&name))
            }),
            tab: var("KESTREL_DEBUG_TAB").and_then(|name| {
                Tab::ALL
                    .into_iter()
                    .find(|tab| tab.label().eq_ignore_ascii_case(&name))
            }),
            palette: var("KESTREL_DEBUG_PALETTE").as_deref() == Some("1"),
            queue: match var("KESTREL_DEBUG_QUEUE").as_deref() {
                Some("1") => 1,
                Some("run") => 2,
                _ => 0,
            },
            edit: var("KESTREL_DEBUG_EDIT").as_deref() == Some("1"),
            metrics: var("KESTREL_DEBUG_METRICS")
                .and_then(|list| crate::state::metrics::parse_debug_files(&list)),
            metrics_run: var("KESTREL_DEBUG_METRICS_RUN").as_deref() == Some("1"),
        }
    }
}
