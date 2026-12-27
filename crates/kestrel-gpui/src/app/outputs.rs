//! Where jobs write their files.

use std::path::{Path, PathBuf};

use kestrel_core::formats::Container;
use kestrel_core::inputs::{self, OutputTarget, SourceFile};

/// Collision-free outputs of a Remux batch. With a destination, files added with a folder keep
/// their subfolders below it. Without one, every file goes to a `converted` folder next to it.
pub fn plan_remux_outputs(
    sources: &[SourceFile],
    destination: &str,
    container: Container,
) -> Vec<PathBuf> {
    let destination = destination.trim();
    if destination.is_empty() {
        plan_next_to_sources(sources, container)
    } else {
        plan_in_folder(sources, Path::new(destination), container)
    }
}

/// Output path for each source of a Transcode batch. A single source may take the name typed
/// in the form; every other output gets collision-free planning, so sources that share a file
/// stem do not overwrite one another. All files go straight into `folder`; with no folder set,
/// each goes to a `converted` folder next to its source.
pub fn plan_transcode_outputs(
    sources: &[SourceFile],
    folder: &str,
    container: Container,
    name: Option<&str>,
) -> Vec<PathBuf> {
    let folder = folder.trim();
    let flat: Vec<SourceFile> = sources.iter().map(without_subfolder).collect();
    if let ([source], Some(name)) = (sources, name) {
        let directory = if folder.is_empty() {
            converted_folder(&source.path)
        } else {
            PathBuf::from(folder)
        };
        return vec![directory.join(with_container_extension(name, container))];
    }
    if folder.is_empty() {
        plan_next_to_sources(sources, container)
    } else {
        plan_in_folder(&flat, Path::new(folder), container)
    }
}

/// `name` ending in the container's extension. Another container's extension is replaced;
/// anything else after a dot is part of the name (`Film.2024`).
pub fn with_container_extension(name: &str, container: Container) -> String {
    let wanted = container.extension();
    let is_container = |extension: &str| {
        [
            Container::Mkv,
            Container::Mp4,
            Container::Mov,
            Container::WebM,
        ]
        .iter()
        .any(|known| known.extension().eq_ignore_ascii_case(extension))
    };
    match name.rsplit_once('.') {
        Some((_, extension)) if extension.eq_ignore_ascii_case(wanted) => name.to_owned(),
        Some((stem, extension)) if !stem.is_empty() && is_container(extension) => {
            format!("{stem}.{wanted}")
        }
        _ => format!("{}.{wanted}", name.trim_end_matches('.')),
    }
}

fn plan_in_folder(sources: &[SourceFile], folder: &Path, container: Container) -> Vec<PathBuf> {
    inputs::plan_outputs(
        sources,
        &OutputTarget::Folder(folder.to_path_buf()),
        container,
    )
    .unwrap_or_default()
    .into_iter()
    .map(|planned| planned.output)
    .collect()
}

/// One plan per source folder, so each `converted` folder is planned on its own.
fn plan_next_to_sources(sources: &[SourceFile], container: Container) -> Vec<PathBuf> {
    let mut outputs = vec![PathBuf::new(); sources.len()];
    let mut groups: Vec<(PathBuf, Vec<usize>)> = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        let folder = converted_folder(&source.path);
        match groups.iter_mut().find(|(known, _)| *known == folder) {
            Some((_, members)) => members.push(index),
            None => groups.push((folder, vec![index])),
        }
    }
    for (folder, members) in groups {
        let group: Vec<SourceFile> = members
            .iter()
            .map(|index| without_subfolder(&sources[*index]))
            .collect();
        let planned = plan_in_folder(&group, &folder, container);
        for (index, output) in members.into_iter().zip(planned) {
            outputs[index] = output;
        }
    }
    outputs
}

fn converted_folder(source: &Path) -> PathBuf {
    source.parent().unwrap_or(Path::new("")).join("converted")
}

fn without_subfolder(source: &SourceFile) -> SourceFile {
    SourceFile {
        path: source.path.clone(),
        relative: source
            .path
            .file_name()
            .map(PathBuf::from)
            .unwrap_or_default(),
    }
}

/// The file's own stem when `title` is still the one seeded from the current source (compared
/// without surrounding spaces), so an untouched title follows each file of a batch.
pub fn per_file_title(
    title: &Option<String>,
    seeded: &Option<String>,
    path: &Path,
) -> Option<String> {
    let current = title.as_deref()?.trim();
    (Some(current) == seeded.as_deref().map(str::trim))
        .then(|| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sources added one by one, so without a folder of their own.
    fn files(names: &[&str]) -> Vec<SourceFile> {
        let file = |name: &&str| SourceFile {
            path: PathBuf::from(name),
            relative: PathBuf::from(name),
        };
        names
            .iter()
            .map(file)
            .map(|f| without_subfolder(&f))
            .collect()
    }

    #[test]
    fn a_destination_mirrors_subfolders_and_none_writes_next_to_each_source() {
        let mut sources = files(&["/tv/s1/a.mkv", "/tv/s2/a.mkv"]);
        for (source, relative) in sources.iter_mut().zip(["s1/a.mkv", "s2/a.mkv"]) {
            source.relative = relative.into();
        }
        assert_eq!(
            plan_remux_outputs(&sources, " /out ", Container::Mp4),
            paths(&["/out/s1/a.mp4", "/out/s2/a.mp4"])
        );
        assert_eq!(
            plan_remux_outputs(&sources, "", Container::Mp4),
            paths(&["/tv/s1/converted/a.mp4", "/tv/s2/converted/a.mp4"])
        );
        // Transcode writes straight into its folder.
        assert_eq!(
            plan_transcode_outputs(&sources, "/out", Container::Mkv, None),
            paths(&["/out/a.mkv", "/out/a (2).mkv"])
        );
    }

    #[test]
    fn a_typed_name_always_ends_in_the_container_extension() {
        let name = |name| with_container_extension(name, Container::Mkv);
        assert_eq!(name("Final"), "Final.mkv");
        assert_eq!(name("Final.MKV"), "Final.MKV");
        assert_eq!(name("Final.mp4"), "Final.mkv");
        assert_eq!(name("Film.2024"), "Film.2024.mkv");
        assert_eq!(name("Final."), "Final.mkv");
    }

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn transcode_outputs_do_not_collide_for_sources_sharing_a_stem() {
        let sources = files(&[
            "/media/a/movie.mkv",
            "/media/a/movie.mp4",
            "/media/b/movie.mkv",
        ]);
        let outputs = plan_transcode_outputs(&sources, "/out", Container::Mkv, None);
        assert_eq!(
            outputs,
            paths(&["/out/movie.mkv", "/out/movie (2).mkv", "/out/movie (3).mkv"])
        );
        // Without a folder each source folder gets its own `converted` folder, planned alone.
        let outputs = plan_transcode_outputs(&sources, "  ", Container::Mp4, None);
        assert_eq!(
            outputs,
            paths(&[
                "/media/a/converted/movie.mp4",
                "/media/a/converted/movie (2).mp4",
                "/media/b/converted/movie.mp4",
            ])
        );
    }

    #[test]
    fn a_single_source_takes_the_typed_name() {
        let one = files(&["/media/a/movie.mkv"]);
        assert_eq!(
            plan_transcode_outputs(&one, "/out", Container::Mkv, Some("Final.mkv")),
            paths(&["/out/Final.mkv"])
        );
        assert_eq!(
            plan_transcode_outputs(&one, "", Container::Mkv, Some("Final.mkv")),
            paths(&["/media/a/converted/Final.mkv"])
        );
        assert_eq!(
            plan_transcode_outputs(&one, "", Container::Mkv, None),
            paths(&["/media/a/converted/movie.mkv"])
        );
    }

    #[test]
    fn an_untouched_title_follows_each_file_even_with_stray_spaces() {
        let seeded = Some("Movie One ".to_owned());
        let title = |text: &str| Some(text.to_owned());
        let path = Path::new("/media/Second.mkv");
        assert_eq!(
            per_file_title(&title("Movie One"), &seeded, path),
            Some("Second".to_owned())
        );
        assert_eq!(per_file_title(&title("My own title"), &seeded, path), None);
        assert_eq!(per_file_title(&None, &seeded, path), None);
    }
}
