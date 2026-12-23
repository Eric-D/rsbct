//! Output folder handling

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use log::debug;

use crate::error::{CleanRefusal, FileError};

/// Position of the output folder inside `input_dir`, if it is there: its files
/// are not templates. The same folder for both is refused: the templates would
/// be overwritten.
pub(crate) fn output_inside_input(
    input_dir: &Path,
    output_dir: &Path,
) -> Result<Option<PathBuf>, FileError> {
    // A missing output folder contains nothing to ignore
    let (Ok(input), Ok(output)) = (fs::canonicalize(input_dir), fs::canonicalize(output_dir))
    else {
        return Ok(None);
    };
    match output.strip_prefix(&input) {
        Ok(relative) if relative.as_os_str().is_empty() => {
            Err(FileError::SameFolder(output_dir.to_path_buf()))
        }
        Ok(relative) => Ok(Some(input_dir.join(relative))),
        Err(_) => Ok(None),
    }
}

/// Creates the output folder, or empties it with `clean`. The folder itself is
/// kept: it may be a mounted volume, or its parent may be read-only.
pub(crate) fn prepare_output(dir: &Path, clean: bool) -> io::Result<()> {
    if clean && dir.is_dir() {
        debug!("Emptying {}", dir.display());
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                fs::remove_dir_all(entry.path())?;
            } else {
                fs::remove_file(entry.path())?;
            }
        }
    }
    fs::create_dir_all(dir)
}

/// Checks that the output folder can be emptied safely: refuses the root,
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
    let home = std::env::home_dir().and_then(|p| fs::canonicalize(p).ok());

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

    #[cfg(unix)]
    #[test]
    fn clean_empties_the_folder_without_deleting_it() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().join("parent");
        let dir = parent.join("out");
        let outside = tmp.path().join("outside");
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(dir.join("sub/a.txt"), "a").unwrap();
        fs::write(outside.join("kept.txt"), "k").unwrap();
        symlink(&outside, dir.join("link")).unwrap();
        let set_mode = |mode| fs::set_permissions(&parent, fs::Permissions::from_mode(mode));

        // Read-only parent: the folder itself cannot be deleted
        set_mode(0o555).unwrap();
        let result = prepare_output(&dir, true);
        set_mode(0o755).unwrap();
        result.unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        assert!(outside.join("kept.txt").exists());
    }

    #[test]
    fn output_folder_position() {
        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("in");
        fs::create_dir_all(input.join("out")).unwrap();
        fs::create_dir_all(tmp.path().join("in2")).unwrap();
        let position = |output: PathBuf| output_inside_input(&input, &output);

        assert_eq!(
            position(input.join("../in/out")).unwrap(),
            Some(input.join("out"))
        );
        assert_eq!(position(input.join("missing")).unwrap(), None);
        assert_eq!(position(tmp.path().join("in2")).unwrap(), None);
        assert_eq!(position(tmp.path().to_path_buf()).unwrap(), None);
        assert!(matches!(
            position(input.join("out/..")),
            Err(FileError::SameFolder(_))
        ));
    }

    #[test]
    fn prepare_output_fails_on_a_file() {
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(prepare_output(file.path(), false).is_err());
    }
}
