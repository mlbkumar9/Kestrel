//! Runs the packaged MSI through Windows Installer without its own window. Windows shows only
//! the administrator question, progress and errors come back through a callback.

use std::ffi::{OsString, c_void};
use std::fs::OpenOptions;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INSTALL_ALREADY_RUNNING, ERROR_INSTALL_USEREXIT, ERROR_SUCCESS,
    ERROR_SUCCESS_REBOOT_INITIATED, ERROR_SUCCESS_REBOOT_REQUIRED, INVALID_HANDLE_VALUE, MAX_PATH,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, GetDiskFreeSpaceExW};
use windows_sys::Win32::System::ApplicationInstallationAndServicing as wi;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};

use crate::engine::{
    EXIT_FAILED, Installed, Job, Outcome, Progress, Situation, situation, target_folder,
};
use crate::package::Package;

/// UpgradeCodes of Kestrel and of version 2, and the component of Kestrel.exe, from
/// packaging/windows/kestrel.wxs.
const UPGRADE_CODES: [&str; 2] = [
    "{E110F64D-5C3D-5E2D-9B02-53217F2CAEA5}",
    "{BBA02AAF-78CA-41E3-8586-B84B471755ED}",
];
const EXE_COMPONENT: &str = "{5A0A83FB-0598-4B63-ABEF-7B399D4442F8}";

const IDCANCEL: i32 = 2;
const EXIT_BAD_ARGUMENT: i32 = 87;
const EXIT_NEWER_INSTALLED: i32 = 1638;

fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

fn from_wide(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|unit| *unit == 0);
    String::from_utf16_lossy(&buffer[..end.unwrap_or(buffer.len())])
}

pub fn default_folder() -> PathBuf {
    let programs = std::env::var_os("ProgramW6432")
        .or_else(|| std::env::var_os("ProgramFiles"))
        .unwrap_or_else(|| "C:\\Program Files".into());
    PathBuf::from(programs).join("Kestrel")
}

fn product_info(product: &[u16], name: &str) -> String {
    let mut buffer = [0u16; 1024];
    let mut length = buffer.len() as u32;
    // SAFETY: `product` and the name end in 0, and `length` is the size of `buffer`.
    let result = unsafe {
        wi::MsiGetProductInfoW(
            product.as_ptr(),
            wide(name).as_ptr(),
            buffer.as_mut_ptr(),
            &mut length,
        )
    };
    if result == ERROR_SUCCESS {
        from_wide(&buffer)
    } else {
        String::new()
    }
}

pub fn find_installed() -> Option<Installed> {
    UPGRADE_CODES.iter().find_map(|code| {
        let mut product = [0u16; 39];
        // SAFETY: the buffer has room for a product code (38 characters and a 0).
        let result =
            unsafe { wi::MsiEnumRelatedProductsW(wide(code).as_ptr(), 0, 0, product.as_mut_ptr()) };
        if result != ERROR_SUCCESS {
            return None;
        }
        let mut path = [0u16; 2048];
        let mut length = path.len() as u32;
        // SAFETY: all strings end in 0, and `length` is the size of `path`.
        let state = unsafe {
            wi::MsiGetComponentPathW(
                product.as_ptr(),
                wide(EXE_COMPONENT).as_ptr(),
                path.as_mut_ptr(),
                &mut length,
            )
        };
        let folder = (state == wi::INSTALLSTATE_LOCAL)
            .then(|| PathBuf::from(from_wide(&path)))
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        let feature = |name: &str| {
            // SAFETY: both strings end in 0.
            unsafe { wi::MsiQueryFeatureStateW(product.as_ptr(), wide(name).as_ptr()) }
        };
        Some(Installed {
            product_code: from_wide(&product),
            version: product_info(&product, "VersionString"),
            folder,
            // Versions before 4.3 have no such feature and always add the shortcut.
            start_menu: feature("StartMenuFeature") != wi::INSTALLSTATE_ABSENT,
            desktop: feature("DesktopFeature") == wi::INSTALLSTATE_LOCAL,
        })
    })
}

/// Free bytes on the drive of `folder`, which need not exist yet.
pub fn free_space(folder: &Path) -> Option<u64> {
    let existing = folder.ancestors().find(|path| path.is_dir())?;
    let mut free = 0;
    // SAFETY: the path ends in 0 and `free` outlives the call.
    let result = unsafe {
        GetDiskFreeSpaceExW(
            wide(existing).as_ptr(),
            &mut free,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    (result != 0).then_some(free)
}

/// Whether the installed Kestrel is running, which would keep its files in use.
pub fn kestrel_is_open() -> bool {
    let Some(exe) = find_installed()
        .and_then(|installed| installed.folder)
        .map(|folder| folder.join("Kestrel.exe"))
    else {
        return false;
    };
    let exe = exe.to_string_lossy().into_owned();
    // SAFETY: plain Win32 calls. The snapshot and every process handle are closed below.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more && !found {
            if from_wide(&entry.szExeFile).eq_ignore_ascii_case("Kestrel.exe") {
                let process =
                    OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
                if !process.is_null() {
                    let mut path = [0u16; 4 * MAX_PATH as usize];
                    let mut length = path.len() as u32;
                    found = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length)
                        != 0
                        && from_wide(&path).eq_ignore_ascii_case(&exe);
                    CloseHandle(process);
                }
            }
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        found
    }
}

/// What the callback needs. It only runs inside the installer calls of [`run`].
struct Watcher<'a> {
    progress: &'a Progress,
    /// Units of the current part, and how many are done.
    total: f64,
    done: f64,
    /// Units that each `ACTIONDATA` message stands for.
    per_message: f64,
    /// The stretch of the bar that the current part fills.
    from: f32,
    span: f32,
    error: Option<String>,
}

impl Watcher<'_> {
    /// Handles a message such as `1: 0 2: 5000 3: 0 4: 1`.
    fn count(&mut self, message: &str) {
        let field = |number: u32| -> f64 {
            let key = format!("{number}:");
            message
                .split_whitespace()
                .skip_while(|word| *word != key)
                .nth(1)
                .and_then(|value| value.parse().ok())
                .unwrap_or(0.0)
        };
        match field(1) as i32 {
            // A new part begins. The part that copies the files counts bytes and is by far the longest.
            0 => {
                self.total = field(2);
                self.done = 0.0;
                self.per_message = 0.0;
                self.from = self.progress.percent() / 100.0;
                let share = if self.total > 1e8 { 0.92 } else { 0.08 };
                self.span = if field(3) as i32 == 0 {
                    (1.0 - self.from) * share
                } else {
                    0.0
                };
            }
            1 => {
                self.per_message = if field(3) as i32 == 0 { 0.0 } else { field(2) };
            }
            2 => self.advance(field(2)),
            3 => self.total += field(2),
            _ => {}
        }
    }

    fn advance(&mut self, units: f64) {
        self.done += units;
        if self.total > 0.0 {
            let part = (self.done / self.total).min(1.0) as f32;
            self.progress.raise(self.from + self.span * part);
        }
    }

    /// Handles a message such as `Action 5:18:09: InstallFiles. Copying new files`.
    fn action(&mut self, message: &str) {
        let name = message
            .rsplit_once(": ")
            .map_or(message, |(_, rest)| rest)
            .split('.')
            .next()
            .unwrap_or_default();
        let step = match name {
            "InstallValidate" => "Checking disk space",
            "RemoveExistingProducts" => "Removing the earlier version",
            "RemoveFiles" => "Removing files",
            "InstallFiles" => "Copying files",
            "CreateShortcuts" => "Creating shortcuts",
            "Rollback" => "Undoing the changes",
            "InstallFinalize" | "RegisterProduct" => "Finishing",
            _ if self.progress.step().is_empty() => "Preparing",
            _ => return,
        };
        self.progress.set_step(step);
    }
}

unsafe extern "system" fn on_message(context: *mut c_void, kind: u32, message: *const u16) -> i32 {
    // SAFETY: `context` is the watcher that `run` keeps alive while the installer works.
    let watcher = unsafe { &mut *context.cast::<Watcher>() };
    if watcher.progress.cancelled() {
        return IDCANCEL;
    }
    let text = if message.is_null() {
        String::new()
    } else {
        // SAFETY: Windows Installer passes a string that ends in 0.
        unsafe {
            let length = (0..).take_while(|index| *message.add(*index) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(message, length))
        }
    };
    match (kind & 0xFF00_0000) as i32 {
        wi::INSTALLMESSAGE_PROGRESS => watcher.count(&text),
        wi::INSTALLMESSAGE_ACTIONSTART => watcher.action(&text),
        wi::INSTALLMESSAGE_ACTIONDATA => watcher.advance(watcher.per_message),
        wi::INSTALLMESSAGE_ERROR | wi::INSTALLMESSAGE_FATALEXIT => {
            watcher.error = Some(text.trim().to_owned());
            // The silent handling of Windows Installer decides, which ends the job.
            return 0;
        }
        _ => return 0,
    }
    1
}

/// The property list for an install, as on the `msiexec` command line.
fn install_properties(folder: Option<&Path>, shortcuts: Option<(bool, bool)>) -> String {
    let mut properties = String::from("REBOOT=ReallySuppress");
    if let Some(folder) = folder {
        properties += &format!(" INSTALLFOLDER=\"{}\"", folder.display());
    }
    if let Some((start_menu, desktop)) = shortcuts {
        properties += " ADDLOCAL=ProductFeature";
        if start_menu {
            properties += ",StartMenuFeature";
        }
        if desktop {
            properties += ",DesktopFeature";
        }
    }
    properties
}

pub fn run(package: &Package, job: &Job, progress: &Progress) -> Outcome {
    let product = package.info.product_code.clone();
    // A repair must find the MSI under the name it was first installed with.
    let name = match job {
        Job::Repair => Path::new(&product_info(&wide(&product), "PackageName"))
            .file_name()
            .map(ToOwned::to_owned),
        _ => None,
    }
    .unwrap_or_else(|| "Kestrel.msi".into());
    let unpacked = tempfile::Builder::new()
        .prefix("kestrel-setup-")
        .tempdir()
        .and_then(|directory| {
            let path = directory.path().join(name);
            if *job != Job::Remove {
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)?;
                package.write_msi(&mut file)?;
                file.flush()?;
            }
            Ok((directory, path))
        });
    let (directory, msi) = match unpacked {
        Ok(unpacked) => unpacked,
        Err(error) => {
            return Outcome::Failed {
                reason: format!("Setup could not unpack its files: {error}."),
                code: EXIT_FAILED,
            };
        }
    };
    // Nobody may change the file between the administrator question and the install.
    let guard = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&msi);

    let mut watcher = Watcher {
        progress,
        total: 0.0,
        done: 0.0,
        per_message: 0.0,
        from: 0.0,
        span: 0.0,
        error: None,
    };
    let filter = wi::INSTALLLOGMODE_PROGRESS
        | wi::INSTALLLOGMODE_ACTIONSTART
        | wi::INSTALLLOGMODE_ACTIONDATA
        | wi::INSTALLLOGMODE_ERROR
        | wi::INSTALLLOGMODE_FATALEXIT;
    // SAFETY: every string ends in 0. The callback gets `watcher`, which outlives the calls, and
    // is taken off again before `watcher` goes away.
    let code = unsafe {
        wi::MsiSetInternalUI(
            wi::INSTALLUILEVEL_NONE | wi::INSTALLUILEVEL_UACONLY,
            ptr::null_mut(),
        );
        wi::MsiSetExternalUIW(
            Some(on_message),
            filter as u32,
            (&raw mut watcher).cast::<c_void>(),
        );
        if let Some(log) = std::env::var_os("KESTREL_SETUP_LOG") {
            wi::MsiEnableLogW(
                wi::INSTALLLOGMODE_VERBOSE as u32 | 0x3FFF,
                wide(log).as_ptr(),
                0,
            );
        }
        let msi = wide(&msi);
        let code = match job {
            Job::Install { folder, shortcuts } => wi::MsiInstallProductW(
                msi.as_ptr(),
                wide(install_properties(folder.as_deref(), *shortcuts)).as_ptr(),
            ),
            Job::Repair => wi::MsiInstallProductW(
                msi.as_ptr(),
                wide("REINSTALL=ALL REINSTALLMODE=vamus REBOOT=ReallySuppress").as_ptr(),
            ),
            Job::Remove => wi::MsiConfigureProductExW(
                wide(&product).as_ptr(),
                wi::INSTALLLEVEL_DEFAULT,
                wi::INSTALLSTATE_ABSENT,
                wide("REBOOT=ReallySuppress").as_ptr(),
            ),
        };
        wi::MsiSetExternalUIW(None, 0, ptr::null());
        code
    };
    drop(guard);
    drop(directory);
    match code {
        ERROR_SUCCESS => Outcome::Done { restart: false },
        ERROR_SUCCESS_REBOOT_REQUIRED | ERROR_SUCCESS_REBOOT_INITIATED => {
            Outcome::Done { restart: true }
        }
        ERROR_INSTALL_USEREXIT => Outcome::Cancelled,
        _ if progress.cancelled() => Outcome::Cancelled,
        ERROR_INSTALL_ALREADY_RUNNING => Outcome::Failed {
            reason: "Windows is installing another program. Wait until it has finished, then run this setup again.".into(),
            code: code as i32,
        },
        code => Outcome::Failed {
            reason: match watcher.error {
                Some(error) => format!("{error} (error {code})"),
                None => format!("Windows Installer stopped with error {code}."),
            },
            code: code as i32,
        },
    }
}

/// Runs without a window when there are arguments, and returns the exit code:
/// `/quiet [/folder <path>] [/desktop]` or `/uninstall`.
pub fn run_silent(
    package: Option<&Package>,
    arguments: impl Iterator<Item = OsString>,
) -> Option<i32> {
    let mut arguments = arguments.peekable();
    arguments.peek()?;
    let (mut quiet, mut remove, mut desktop, mut folder) = (false, false, false, None);
    while let Some(argument) = arguments.next() {
        match argument.to_string_lossy().to_lowercase().as_str() {
            "/quiet" => quiet = true,
            "/uninstall" => remove = true,
            "/desktop" => desktop = true,
            "/folder" => match arguments.next() {
                Some(path) => folder = Some(path),
                None => return Some(EXIT_BAD_ARGUMENT),
            },
            _ => return Some(EXIT_BAD_ARGUMENT),
        }
    }
    if !quiet && !remove {
        return Some(EXIT_BAD_ARGUMENT);
    }
    let Some(package) = package else {
        return Some(EXIT_FAILED);
    };
    let installed = find_installed();
    let mut package = package.clone();
    let job = if remove {
        let Some(installed) = &installed else {
            return Some(0);
        };
        package.info.product_code = installed.product_code.clone();
        Job::Remove
    } else {
        let info = &package.info;
        match situation(installed.as_ref(), &info.version, &info.product_code) {
            Situation::Newer => return Some(EXIT_NEWER_INSTALLED),
            Situation::Same => return Some(0),
            Situation::New | Situation::Update => {}
        }
        let current = installed.as_ref().and_then(|found| found.folder.as_deref());
        let folder = match folder {
            None => None,
            Some(folder) => match target_folder(&folder.to_string_lossy(), current) {
                Some(folder) => Some(folder),
                None => return Some(EXIT_BAD_ARGUMENT),
            },
        };
        let start_menu = installed.as_ref().is_none_or(|found| found.start_menu);
        Job::Install {
            folder,
            shortcuts: desktop.then_some((start_menu, true)),
        }
    };
    Some(match run(&package, &job, &Progress::default()) {
        Outcome::Done { restart: false } => 0,
        Outcome::Done { restart: true } => ERROR_SUCCESS_REBOOT_REQUIRED as i32,
        Outcome::Cancelled => ERROR_INSTALL_USEREXIT as i32,
        Outcome::Failed { code, .. } => code,
    })
}
