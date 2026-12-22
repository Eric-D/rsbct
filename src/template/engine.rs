//! Template generation: reads `--input-dir`, renders every template in
//! memory, then writes the output folder

use std::fs;
use std::path::Path;

use log::{debug, info};

use super::context::TemplateConfig;
use super::input::{Selection, read_input_files};
use super::output::{
    check_clean_is_safe, copy_permissions, output_inside_input, prepare_destination, prepare_output,
};
use super::render::render_all;
use crate::error::{AppError, FileError};

/// What to generate, and where
pub(crate) struct Generation<'a> {
    pub(crate) input_dir: &'a Path,
    pub(crate) output_dir: &'a Path,
    pub(crate) clean_output: bool,
    pub(crate) dry_run: bool,
    pub(crate) selection: Selection,
}

/// Generates the output folder from the templates. Nothing is written if a
/// template fails.
pub(crate) fn generate(config: &TemplateConfig, generation: &Generation) -> Result<(), AppError> {
    let Generation {
        input_dir,
        output_dir,
        clean_output,
        dry_run,
        selection,
    } = generation;
    if !input_dir.is_dir() {
        return Err(FileError::InputDirMissing(input_dir.to_path_buf()).into());
    }

    let previous_output = output_inside_input(input_dir, output_dir)?;
    let input = read_input_files(input_dir, previous_output.as_deref(), selection)?;
    let rendered = render_all(config, &input.templates)?;
    if *clean_output {
        check_clean_is_safe(output_dir, input_dir).map_err(FileError::UnsafeClean)?;
    }

    if *dry_run {
        for (name, _) in &rendered {
            info!(
                "[dry-run] would generate: {}",
                output_dir.join(name).display()
            );
        }
        for name in &input.copies {
            info!("[dry-run] would copy: {}", output_dir.join(name).display());
        }
        info!(
            "[dry-run] {} file(s) to generate, {} to copy: nothing written",
            rendered.len(),
            input.copies.len()
        );
        return Ok(());
    }

    // Everything is rendered: the output folder is only touched from here
    prepare_output(output_dir, *clean_output).map_err(|source| FileError::PrepareOutput {
        dir: output_dir.to_path_buf(),
        source,
    })?;

    for (name, content) in &rendered {
        let source = input_dir.join(name);
        let destination = output_dir.join(name);
        prepare_destination(&destination)?;
        fs::write(&destination, content).map_err(|source| FileError::Write {
            path: destination.clone(),
            source,
        })?;
        copy_permissions(&source, &destination)?;
        debug!("Generated: {}", destination.display());
    }

    for name in &input.copies {
        let source = input_dir.join(name);
        let destination = output_dir.join(name);
        prepare_destination(&destination)?;
        // fs::copy keeps the permissions
        fs::copy(&source, &destination).map_err(|source| FileError::Write {
            path: destination.clone(),
            source,
        })?;
        debug!("Copied: {}", destination.display());
    }
    info!(
        "{} file(s) generated, {} copied in {}",
        rendered.len(),
        input.copies.len(),
        output_dir.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    /// Generates `files` (name -> content) in a temporary folder
    fn generate(
        files: &[(&str, &str)],
        prepare: impl Fn(&std::path::Path),
    ) -> (tempfile::TempDir, Result<(), crate::AppError>) {
        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("in");
        for (name, content) in files {
            let path = input.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        prepare(tmp.path());
        let config = crate::template::context::TemplateConfig::from_pairs(&[("name", "app")]);
        let output = tmp.path().join("out");
        let result = super::generate(
            &config,
            &super::Generation {
                input_dir: &input,
                output_dir: &output,
                clean_output: false,
                dry_run: false,
                selection: crate::template::input::Selection::default(),
            },
        );
        (tmp, result)
    }

    #[cfg(unix)]
    #[test]
    fn permissions_kept_and_read_only_output_rewritten() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;

        let set_modes = |dir: &std::path::Path| {
            let script = dir.join("in/run.sh");
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            let readonly = dir.join("in/readonly.txt");
            std::fs::set_permissions(&readonly, std::fs::Permissions::from_mode(0o444)).unwrap();
            // Output already generated, read-only: must be rewritten
            std::fs::create_dir_all(dir.join("out")).unwrap();
            std::fs::write(dir.join("out/readonly.txt"), "old").unwrap();
            std::fs::set_permissions(
                dir.join("out/readonly.txt"),
                std::fs::Permissions::from_mode(0o444),
            )
            .unwrap();
        };
        let (tmp, result) = generate(
            &[
                ("run.sh", "echo {{ name }}"),
                ("readonly.txt", "{{ name }}"),
            ],
            set_modes,
        );
        result.unwrap();
        let out = tmp.path().join("out");
        assert_eq!(
            std::fs::read_to_string(out.join("run.sh")).unwrap(),
            "echo app"
        );
        assert_eq!(mode(&out.join("run.sh")), 0o755);
        assert_eq!(
            std::fs::read_to_string(out.join("readonly.txt")).unwrap(),
            "app"
        );
        assert_eq!(mode(&out.join("readonly.txt")), 0o444);
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_link_ignored() {
        let link = |dir: &std::path::Path| {
            std::os::unix::fs::symlink(dir.join("in/a.txt"), dir.join("in/link.txt")).unwrap();
        };
        let (tmp, result) = generate(&[("a.txt", "{{ name }}")], link);
        result.unwrap();
        assert!(tmp.path().join("out/a.txt").is_file());
        assert!(!tmp.path().join("out/link.txt").exists());
    }
}
