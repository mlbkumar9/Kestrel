//! Output files of a job: temporary names, the final rename and copied dates.

use std::fs::OpenOptions;
use std::path::{Path, PathBuf};

use crate::mkv;

pub(super) fn validate_output_paths(input: &Path, output: &Path) -> Result<(), String> {
    if mkv::paths_resolve_to_same_file(input, output)? {
        return Err("Output path is the same as the input".to_owned());
    }
    Ok(())
}

pub(super) struct TemporaryOutput {
    path: PathBuf,
}

impl TemporaryOutput {
    pub(super) fn create(output: &Path) -> Result<Self, String> {
        for attempt in 0..1000 {
            let path = mkv::partial_output_path(output, std::process::id(), attempt);
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => {
                    drop(file);
                    return Ok(Self { path });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(format!(
                        "Could not reserve temporary output {}: {error}",
                        path.display()
                    ));
                }
            }
        }
        Err(format!(
            "Could not reserve a unique temporary output for {} after 1000 attempts",
            output.display()
        ))
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TemporaryOutput {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Gives `target` the modified and accessed times of `source`.
pub fn copy_file_times(source: &Path, target: &Path) -> Result<(), String> {
    let metadata = std::fs::metadata(source)
        .map_err(|error| format!("cannot read the source times: {error}"))?;
    let mut times = std::fs::FileTimes::new();
    if let Ok(modified) = metadata.modified() {
        times = times.set_modified(modified);
    }
    if let Ok(accessed) = metadata.accessed() {
        times = times.set_accessed(accessed);
    }
    OpenOptions::new()
        .write(true)
        .open(target)
        .and_then(|file| file.set_times(times))
        .map_err(|error| format!("cannot set the output times: {error}"))
}

pub(super) fn finalize_output(partial_output: &Path, output: &Path) -> Result<(), String> {
    #[cfg(windows)]
    if output.exists() {
        let backup = backup_output_path(output)?;
        std::fs::rename(output, &backup)
            .map_err(|error| format!("Could not preserve existing output file: {error}"))?;
        if let Err(error) = std::fs::rename(partial_output, output) {
            if let Err(restore_error) = std::fs::rename(&backup, output) {
                return Err(format!(
                    "Could not finalize output file: {error}; original output remains at {} ({restore_error})",
                    backup.display()
                ));
            }
            return Err(format!("Could not finalize output file: {error}"));
        }
        let _ = std::fs::remove_file(backup);
        return Ok(());
    }
    std::fs::rename(partial_output, output)
        .map_err(|error| format!("Could not finalize output file: {error}"))
}

#[cfg(windows)]
fn backup_output_path(output: &Path) -> Result<PathBuf, String> {
    let file_name = output
        .file_name()
        .ok_or_else(|| "Output path has no file name".to_owned())?;
    let parent = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    for index in 0..1000 {
        let mut candidate_name = file_name.to_os_string();
        candidate_name.push(format!(".kestrel-backup-{index}"));
        let candidate = parent.join(candidate_name);
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err("Could not create a temporary backup name for the output".to_owned())
}
