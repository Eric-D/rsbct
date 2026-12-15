//! Input files listing and output folder handling

use std::fs;
use std::io;
use std::path::Path;

use log::{debug, warn};
use walkdir::{DirEntry, WalkDir};

use crate::error::{CleanRefusal, FileError};

/// Regular files of `dir`, recursively. Symbolic links are not followed:
/// they are ignored, with a warning.
pub(crate) fn list_files(dir: &Path) -> Result<Vec<DirEntry>, walkdir::Error> {
    let entries = WalkDir::new(dir)
        .into_iter()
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

/// Creates the output folder, after emptying it with `clean`
pub(crate) fn prepare_output(dir: &Path, clean: bool) -> io::Result<()> {
    if clean && dir.is_dir() {
        debug!("Deleting {}", dir.display());
        fs::remove_dir_all(dir)?;
    }
    fs::create_dir_all(dir)
}

/// Checks that the output folder can be deleted safely: refuses the root,
/// the home folder, the current folder (or one of its parents) and a folder
/// containing the templates.
pub(crate) fn check_clean_is_safe(output_dir: &Path, input_dir: &Path) -> Result<(), CleanRefusal> {
    // A missing folder has nothing to delete
    let Ok(output) = fs::canonicalize(output_dir) else {
        return Ok(());
    };
    let input = fs::canonicalize(input_dir).ok();
    let cwd = std::env::current_dir()
        .ok()
        .and_then(|p| fs::canonicalize(p).ok());
    let home = std::env::var_os("HOME").and_then(|p| fs::canonicalize(p).ok());

    is_clean_safe(&output, input.as_deref(), cwd.as_deref(), home.as_deref())
}

fn is_clean_safe(
    output: &Path,
    input: Option<&Path>,
    cwd: Option<&Path>,
    home: Option<&Path>,
) -> Result<(), CleanRefusal> {
    let output_buf = output.to_path_buf();
    if output.parent().is_none() {
        return Err(CleanRefusal::Root(output_buf));
    }
    if home == Some(output) {
        return Err(CleanRefusal::Home(output_buf));
    }
    if cwd.is_some_and(|c| c.starts_with(output)) {
        return Err(CleanRefusal::CurrentDir(output_buf));
    }
    if input.is_some_and(|i| i.starts_with(output)) {
        return Err(CleanRefusal::ContainsTemplates(output_buf));
    }
    Ok(())
}

/// Creates the parent folder; an existing read-only file (read-only template
/// already generated) is removed so that it can be written again
pub(crate) fn prepare_destination(destination: &Path) -> Result<(), FileError> {
    if let Some(parent) = destination.parent()
        && !parent.is_dir()
    {
        fs::create_dir_all(parent).map_err(|source| FileError::CreateParent {
            path: destination.to_path_buf(),
            source,
        })?;
    }
    if fs::metadata(destination).is_ok_and(|m| m.permissions().readonly()) {
        fs::remove_file(destination).map_err(|source| FileError::Write {
            path: destination.to_path_buf(),
            source,
        })?;
    }
    Ok(())
}

/// The generated file gets the permissions of the template (e.g. executable
/// script)
pub(crate) fn copy_permissions(source: &Path, destination: &Path) -> Result<(), FileError> {
    let write_error = |source| FileError::Write {
        path: destination.to_path_buf(),
        source,
    };
    let permissions = fs::metadata(source).map_err(write_error)?.permissions();
    fs::set_permissions(destination, permissions).map_err(write_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn clean_refuses_root() {
        assert_eq!(
            is_clean_safe(Path::new("/"), None, None, None),
            Err(CleanRefusal::Root(PathBuf::from("/")))
        );
    }

    #[test]
    fn clean_refuses_home() {
        let home = Path::new("/home/user");
        assert_eq!(
            is_clean_safe(home, None, None, Some(home)),
            Err(CleanRefusal::Home(home.to_path_buf()))
        );
    }

    #[test]
    fn clean_refuses_current_folder_and_parents() {
        let cwd = Some(Path::new("/home/user/project"));
        assert_eq!(
            is_clean_safe(Path::new("/home/user/project"), None, cwd, None),
            Err(CleanRefusal::CurrentDir(PathBuf::from(
                "/home/user/project"
            )))
        );
        assert_eq!(
            is_clean_safe(Path::new("/home/user"), None, cwd, None),
            Err(CleanRefusal::CurrentDir(PathBuf::from("/home/user")))
        );
    }

    #[test]
    fn clean_refuses_folder_containing_the_templates() {
        let input = Some(Path::new("/data/out/templates"));
        assert_eq!(
            is_clean_safe(Path::new("/data/out"), input, None, None),
            Err(CleanRefusal::ContainsTemplates(PathBuf::from("/data/out")))
        );
    }

    #[test]
    fn clean_accepts_a_sub_folder() {
        assert!(
            is_clean_safe(
                Path::new("/home/user/project/output"),
                Some(Path::new("/home/user/project/templates")),
                Some(Path::new("/home/user/project")),
                Some(Path::new("/home/user")),
            )
            .is_ok()
        );
    }

    #[test]
    fn prepare_output_keeps_the_content_unless_clean() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("keep");

        prepare_output(&dir, false).unwrap();
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        prepare_output(&dir, false).unwrap();
        assert!(dir.join("a.txt").exists());

        prepare_output(&dir, true).unwrap();
        assert!(dir.is_dir());
        assert!(!dir.join("a.txt").exists());
    }

    #[test]
    fn prepare_output_fails_on_a_file() {
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(prepare_output(file.path(), false).is_err());
    }

    #[test]
    fn list_files_recursively() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        std::fs::write(dir.join("sub/b.txt"), "b").unwrap();

        let mut files: Vec<String> = list_files(dir)
            .unwrap()
            .iter()
            .map(|e| e.file_name().to_str().unwrap().to_string())
            .collect();
        files.sort();
        assert_eq!(files, vec!["a.txt", "b.txt"]);
    }
}
