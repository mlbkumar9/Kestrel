//! What the setup window asks of Windows Installer. The Windows code is in `msi`; other systems
//! get a stand-in, so that the window can be drawn and tested there.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

/// The Kestrel that is on this computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    pub product_code: String,
    pub version: String,
    pub folder: Option<PathBuf>,
    pub start_menu: bool,
    pub desktop: bool,
}

/// How the package relates to what is installed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Situation {
    New,
    Update,
    /// Exactly this package is installed.
    Same,
    /// A newer version is installed.
    Newer,
}

pub fn situation(installed: Option<&Installed>, version: &str, product_code: &str) -> Situation {
    let Some(installed) = installed else {
        return Situation::New;
    };
    if installed.product_code.eq_ignore_ascii_case(product_code) {
        Situation::Same
    } else if parts(&installed.version) > parts(version) {
        Situation::Newer
    } else {
        Situation::Update
    }
}

fn parts(version: &str) -> [u32; 3] {
    let mut numbers = version.split('.').map(|part| part.parse().unwrap_or(0));
    std::array::from_fn(|_| numbers.next().unwrap_or(0))
}

/// The folder Kestrel goes into when the user picks `chosen`. It is always one of its own, so its
/// README.md or LICENSE cannot replace another file. An update may stay where Kestrel is now.
pub fn target_folder(chosen: &str, current: Option<&Path>) -> Option<PathBuf> {
    let chosen = chosen.trim().trim_matches('"');
    let path = PathBuf::from(chosen);
    if !path.is_absolute() || chosen.contains(['"', '<', '>', '|', '?', '*']) {
        return None;
    }
    // Part by part, so a trailing slash makes no difference.
    let same = |a: &Path, b: &Path| {
        let parts = |path: &Path| {
            path.components()
                .map(|part| part.as_os_str().to_ascii_lowercase())
                .collect::<Vec<_>>()
        };
        parts(a) == parts(b)
    };
    let own = path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("Kestrel"))
        || current.is_some_and(|current| same(current, &path));
    Some(if own { path } else { path.join("Kestrel") })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Job {
    Install {
        /// `None` keeps the folder of the installed Kestrel, or takes the standard one.
        folder: Option<PathBuf>,
        /// Start menu and desktop shortcut. `None` keeps the choice made before.
        shortcuts: Option<(bool, bool)>,
    },
    Repair,
    Remove,
}

/// The code of Windows Installer for a failed installation.
pub const EXIT_FAILED: i32 = 1603;

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Done {
        restart: bool,
    },
    Cancelled,
    /// `code` is the exit code of Windows Installer, or 1603 when setup itself failed.
    Failed {
        reason: String,
        code: i32,
    },
}

/// Shared between the window and the thread that runs the job.
#[derive(Clone, Default)]
pub struct Progress(Arc<Shared>);

#[derive(Default)]
struct Shared {
    permille: AtomicU32,
    cancel: AtomicBool,
    step: Mutex<&'static str>,
}

impl Progress {
    pub fn percent(&self) -> f32 {
        self.0.permille.load(Ordering::Relaxed) as f32 / 10.0
    }

    /// The bar never goes back, although Windows Installer starts counting again for each part.
    pub fn raise(&self, fraction: f32) {
        let permille = (fraction.clamp(0.0, 1.0) * 1000.0) as u32;
        self.0.permille.fetch_max(permille, Ordering::Relaxed);
    }

    pub fn step(&self) -> &'static str {
        *self.0.step.lock().unwrap()
    }

    pub fn set_step(&self, step: &'static str) {
        *self.0.step.lock().unwrap() = step;
    }

    pub fn cancel(&self) {
        self.0.cancel.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.0.cancel.load(Ordering::Relaxed)
    }
}

#[cfg(windows)]
pub use crate::msi::{default_folder, find_installed, free_space, kestrel_is_open, run};

#[cfg(not(windows))]
mod stand_in {
    use super::*;
    use crate::package::Package;

    pub fn default_folder() -> PathBuf {
        PathBuf::from("/opt/Kestrel")
    }

    /// `KESTREL_SETUP_INSTALLED=4.2.0` pretends that this version is installed.
    pub fn find_installed() -> Option<Installed> {
        let version = std::env::var("KESTREL_SETUP_INSTALLED").ok()?;
        Some(Installed {
            product_code: if version == env!("CARGO_PKG_VERSION") {
                String::new()
            } else {
                "old".into()
            },
            version,
            folder: Some(default_folder()),
            start_menu: true,
            desktop: false,
        })
    }

    pub fn free_space(_: &Path) -> Option<u64> {
        Some(212_000_000_000)
    }

    pub fn kestrel_is_open() -> bool {
        false
    }

    pub fn run(_: &Package, _: &Job, progress: &Progress) -> Outcome {
        progress.set_step("Copying files");
        for step in 0..60 {
            if progress.cancelled() {
                return Outcome::Cancelled;
            }
            progress.raise(step as f32 / 60.0);
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Outcome::Done { restart: false }
    }
}
#[cfg(not(windows))]
pub use stand_in::{default_folder, find_installed, free_space, kestrel_is_open, run};

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(version: &str) -> Installed {
        Installed {
            product_code: "{OLD}".into(),
            version: version.into(),
            folder: None,
            start_menu: true,
            desktop: false,
        }
    }

    #[test]
    fn versions_are_compared_by_number() {
        let check = |version| situation(Some(&installed(version)), "4.10.0", "{NEW}");
        assert_eq!(check("4.9.0"), Situation::Update);
        assert_eq!(check("4.10.0"), Situation::Update);
        assert_eq!(check("4.10.1"), Situation::Newer);
        assert_eq!(situation(None, "4.10.0", "{NEW}"), Situation::New);
        assert_eq!(
            situation(Some(&installed("4.10.0")), "4.10.0", "{old}"),
            Situation::Same
        );
    }

    #[test]
    fn kestrel_gets_a_folder_of_its_own() {
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        let folder = |path: &str| target_folder(&format!("{root}{path}"), None);
        let at = |path: &str| Some(PathBuf::from(root).join(path));
        assert_eq!(folder("kestrel"), at("kestrel"));
        assert_eq!(
            folder("Apps"),
            at("Apps").map(|apps: PathBuf| apps.join("Kestrel"))
        );
        assert_eq!(
            folder("My Kestrel"),
            at("My Kestrel").map(|mine: PathBuf| mine.join("Kestrel"))
        );
        let current = PathBuf::from(root).join("Tools");
        for typed in ["tools", "Tools/"] {
            assert_eq!(
                target_folder(&format!("{root}{typed}"), Some(&current)),
                at(typed)
            );
        }
        assert_eq!(target_folder("Apps", None), None);
        assert_eq!(folder("a\"b"), None);
    }

    #[test]
    fn the_bar_never_goes_back() {
        let progress = Progress::default();
        progress.raise(0.5);
        progress.raise(0.2);
        assert_eq!(progress.percent(), 50.0);
    }
}
