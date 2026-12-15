//! Typed errors per domain, propagated with `?` up to `main`, the only exit
//! point of the program (message + chain of causes, exit code 1).

use std::fmt::Write as _;
use std::path::PathBuf;

use thiserror::Error;

/// Any error that stops the program
#[derive(Debug, Error)]
pub enum AppError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Scc(#[from] SccError),
    #[error(transparent)]
    File(#[from] FileError),
    #[error(transparent)]
    Template(#[from] TemplateError),
}

/// Reading the local configuration files
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("cannot read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid YAML in {}", path.display())]
    Yaml {
        path: PathBuf,
        #[source]
        source: yaml_rust2::ScanError,
    },
    #[error(
        "{}: invalid profile expression in spring.config.activate.on-profile '{expression}': {reason}",
        path.display()
    )]
    ProfileExpression {
        path: PathBuf,
        expression: String,
        reason: String,
    },
}

impl ConfigError {
    /// A missing file is expected (not every profile has a file)
    #[must_use]
    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::Read { source, .. } if source.kind() == std::io::ErrorKind::NotFound)
    }
}

/// Fetching the configuration from the Spring Cloud Config server
#[derive(Debug, Error)]
pub enum SccError {
    #[error("cannot connect to {url}")]
    Connection {
        url: String,
        #[source]
        source: Box<ureq::Error>,
    },
    #[error("{url}: {}", status_hint(*.status))]
    Status { url: String, status: u16 },
    #[error("the response of {url} is not a valid Spring Cloud Config JSON")]
    InvalidResponse {
        url: String,
        #[source]
        source: Box<ureq::Error>,
    },
}

fn status_hint(status: u16) -> String {
    match status {
        401 | 403 => format!(
            "access denied (HTTP {status}), check SPRING_CLOUD_CONFIG_USERNAME / SPRING_CLOUD_CONFIG_PASSWORD or SPRING_CLOUD_CONFIG_TOKEN"
        ),
        404 => format!(
            "configuration not found (HTTP {status}), check the application, the profile and the label"
        ),
        _ => format!("the server answered HTTP {status}"),
    }
}

/// Reading the templates and writing the generated files
#[derive(Debug, Error)]
pub enum FileError {
    #[error("the templates folder {} does not exist", .0.display())]
    InputDirMissing(PathBuf),
    #[error("cannot list the templates of {}", dir.display())]
    ListTemplates {
        dir: PathBuf,
        #[source]
        source: walkdir::Error,
    },
    #[error(
        "{} is not a UTF-8 text file: use --copy to copy it as is (image, keystore...)",
        .0.display()
    )]
    NotText(PathBuf),
    #[error("cannot read the template {}", path.display())]
    ReadTemplate {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The reason is part of the message (no `#[from]`, which would also
    /// make it a cause displayed a second time)
    #[error("--clean-output refused: {0}")]
    UnsafeClean(CleanRefusal),
    #[error("cannot prepare the output folder {}", dir.display())]
    PrepareOutput {
        dir: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot create the parent folder of {}", path.display())]
    CreateParent {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot write the file {}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// Why `--clean-output` refuses to delete the output folder
#[derive(Debug, Error, PartialEq, Eq)]
pub enum CleanRefusal {
    #[error("{} is the filesystem root", .0.display())]
    Root(PathBuf),
    #[error("{} is the user's home folder", .0.display())]
    Home(PathBuf),
    #[error("{} is the current folder or one of its parents", .0.display())]
    CurrentDir(PathBuf),
    #[error("{} contains the templates folder", .0.display())]
    ContainsTemplates(PathBuf),
}

/// Parsing and rendering the templates
#[derive(Debug, Error)]
pub enum TemplateError {
    /// Every invalid template, with its message (name, message)
    #[error("{} invalid template(s) out of {total}{}", errors.len(), list_invalid(errors))]
    Invalid {
        errors: Vec<(String, String)>,
        total: usize,
    },
    #[error("cannot build the template context")]
    Context(#[source] tera::Error),
    #[error("cannot render the template {name}: {message}")]
    Render { name: String, message: String },
    /// Several templates failed to render: all of them are listed
    #[error(
        "{} template(s) failed to render out of {total}{}",
        errors.len(),
        list_errors(errors)
    )]
    Rendering {
        errors: Vec<TemplateError>,
        total: usize,
    },
    /// The output uses keys whose `${...}` could not be resolved (key, reason)
    #[error("the template {name} uses unresolved keys{}", list_unresolved(keys))]
    Unresolved {
        name: String,
        keys: Vec<(String, String)>,
    },
}

fn list_errors(errors: &[TemplateError]) -> String {
    errors.iter().fold(String::new(), |mut list, err| {
        let _ = write!(list, "\n- {}", err.to_string().replace('\n', "\n  "));
        list
    })
}

fn list_unresolved(keys: &[(String, String)]) -> String {
    keys.iter().fold(String::new(), |mut list, (key, reason)| {
        let _ = write!(list, "\n- {key}: {reason}");
        list
    })
}

fn list_invalid(errors: &[(String, String)]) -> String {
    errors
        .iter()
        .fold(String::new(), |mut list, (name, message)| {
            let _ = write!(list, "\n- invalid template {name}: {message}");
            list
        })
}

/// Concatenates the message of an error and of all its causes (Tera and ureq
/// errors often wrap the useful message in `source`).
#[must_use]
pub fn format_error_chain(err: &dyn std::error::Error) -> String {
    let mut message = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        message.push_str("\n  ↳ ");
        message.push_str(&cause.to_string());
        source = cause.source();
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_status_message() {
        let status = |status| {
            SccError::Status {
                url: "http://scc/app/prod".to_string(),
                status,
            }
            .to_string()
        };

        assert!(status(401).contains("SPRING_CLOUD_CONFIG_USERNAME"));
        assert!(status(403).contains("access denied"));
        assert!(status(404).contains("the profile and the label"));
        assert!(status(500).contains("HTTP 500"));
        assert!(status(404).starts_with("http://scc/app/prod: "));
    }

    #[test]
    fn missing_file_is_recognized() {
        let read = |kind| ConfigError::Read {
            path: PathBuf::from("application.yml"),
            source: std::io::Error::from(kind),
        };
        assert!(read(std::io::ErrorKind::NotFound).is_not_found());
        assert!(!read(std::io::ErrorKind::PermissionDenied).is_not_found());
    }

    #[test]
    fn chain_of_causes_up_to_main() {
        let err = AppError::from(ConfigError::Read {
            path: PathBuf::from("application.yml"),
            source: std::io::Error::from(std::io::ErrorKind::PermissionDenied),
        });
        assert_eq!(
            format_error_chain(&err),
            "cannot read application.yml\n  ↳ permission denied"
        );
    }

    #[test]
    fn chain_with_tera_causes() {
        let err = tera::Error::chain(
            "Failed to render 't.txt'",
            tera::Error::message("root cause"),
        );
        assert_eq!(
            format_error_chain(&err),
            "Failed to render 't.txt'\n  ↳ root cause"
        );
        assert_eq!(format_error_chain(&tera::Error::message("alone")), "alone");
    }

    #[test]
    fn every_invalid_template_is_listed() {
        let err = TemplateError::Invalid {
            errors: vec![
                ("a.txt".to_string(), "unclosed tag".to_string()),
                ("b.txt".to_string(), "unknown filter".to_string()),
            ],
            total: 3,
        };
        assert_eq!(
            err.to_string(),
            "2 invalid template(s) out of 3\n\
             - invalid template a.txt: unclosed tag\n\
             - invalid template b.txt: unknown filter"
        );
    }

    #[test]
    fn clean_refusal() {
        let err = FileError::UnsafeClean(CleanRefusal::Root(PathBuf::from("/")));
        assert_eq!(
            format_error_chain(&err),
            "--clean-output refused: / is the filesystem root"
        );
    }
}
