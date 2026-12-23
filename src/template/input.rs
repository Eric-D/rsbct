//! Files of `--input-dir`: templates, partials and files copied as is

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use log::{debug, warn};
use walkdir::{DirEntry, WalkDir};

use super::glob::Patterns;
use crate::error::FileError;

/// `--exclude` and `--copy` patterns
#[derive(Debug, Clone, Default)]
pub(crate) struct Selection {
    pub(crate) exclude: Patterns,
    pub(crate) copy: Patterns,
}

/// A file of `--input-dir` to render
pub(crate) struct Template {
    /// Relative name, with `/`
    pub(crate) name: String,
    pub(crate) content: String,
    /// `false` for an excluded file: usable by `include`, not generated
    pub(crate) generated: bool,
}

/// Files of `--input-dir`, according to `--exclude` / `--copy`
#[derive(Default)]
pub(crate) struct InputFiles {
    pub(crate) templates: Vec<Template>,
    /// Copied as is (relative names)
    pub(crate) copies: Vec<String>,
}

/// Regular files of `dir`, recursively, except the folder `ignored`. Symbolic links are not followed:
/// they are ignored, with a warning.
fn list_files(dir: &Path, ignored: Option<&Path>) -> Result<Vec<DirEntry>, walkdir::Error> {
    let entries = WalkDir::new(dir)
        .into_iter()
        .filter_entry(|e| Some(e.path()) != ignored)
        .collect::<Result<Vec<DirEntry>, walkdir::Error>>()?;
    Ok(entries
        .into_iter()
        .filter(|e| {
            if e.path_is_symlink() {
                warn!("Symbolic link ignored: {}", e.path().display());
            }
            e.file_type().is_file()
        })
        .collect())
}

/// Reads the files of `input_dir`, except the folder `ignored`. An excluded file is still a template
/// usable by `include`, but it is not generated.
pub(crate) fn read_input_files(
    input_dir: &Path,
    ignored: Option<&Path>,
    selection: &Selection,
) -> Result<InputFiles, FileError> {
    let files = list_files(input_dir, ignored).map_err(|source| FileError::ListTemplates {
        dir: input_dir.to_path_buf(),
        source,
    })?;

    let mut input = InputFiles::default();
    for file in files {
        let path = file.path();
        // walkdir returns paths under `input_dir`: the prefix is always there
        let name = path
            .strip_prefix(input_dir)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        let excluded = selection.exclude.matches(&name);
        if !excluded && selection.copy.matches(&name) {
            input.copies.push(name);
            continue;
        }
        match fs::read_to_string(path) {
            Ok(content) => input.templates.push(Template {
                name,
                content,
                generated: !excluded,
            }),
            // An excluded non text file (image...) is useless as a template
            Err(err) if excluded && err.kind() == ErrorKind::InvalidData => {
                debug!("{name}: excluded and not UTF-8, ignored");
            }
            Err(err) if err.kind() == ErrorKind::InvalidData => {
                return Err(FileError::NotText(path.to_path_buf()));
            }
            Err(source) => {
                return Err(FileError::ReadTemplate {
                    path: path.to_path_buf(),
                    source,
                });
            }
        }
    }
    input.templates.sort_by(|a, b| a.name.cmp(&b.name));
    input.copies.sort();
    Ok(input)
}

#[cfg(test)]
mod tests {
    use super::list_files;

    #[test]
    fn list_files_recursively() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        std::fs::write(dir.join("sub/b.txt"), "b").unwrap();
        std::fs::create_dir(dir.join("ignored")).unwrap();
        std::fs::write(dir.join("ignored/c.txt"), "c").unwrap();

        let mut files: Vec<String> = list_files(dir, Some(&dir.join("ignored")))
            .unwrap()
            .iter()
            .map(|e| e.file_name().to_str().unwrap().to_string())
            .collect();
        files.sort();
        assert_eq!(files, vec!["a.txt", "b.txt"]);
    }
}
