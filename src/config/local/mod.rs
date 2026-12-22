//! Local `application*` files (`.yml`, `.yaml`, `.properties`), read in the
//! Spring Cloud Config order

use std::fs;
use std::io::ErrorKind;

use log::{debug, info, trace};
use yaml_rust2::ScanError;

use super::Source;
use crate::Options;
use crate::error::ConfigError;
use crate::redact::shown;

mod profiles;
mod properties;
mod yaml;

const FILE_PREFIX: &str = "application";

/// A file contains one or several documents, applied in order
#[derive(Debug, Default)]
struct Document {
    /// Flattened keys and values, in order (the last one wins)
    values: Vec<(String, String)>,
    empty_lists: Vec<String>,
}

/// Parser of a file format: (content, file name for the warnings)
type Parser = fn(&str, &str) -> Result<Vec<Document>, ScanError>;

/// Extensions read for a given name, in this order: the `.properties` wins,
/// as in Spring Boot
const FORMATS: [(&str, Parser); 3] = [
    ("yml", yaml::parse),
    ("yaml", yaml::parse),
    ("properties", properties::parse),
];

/// Documents of the local files that apply to the active profiles, from the
/// lowest to the highest priority
pub(crate) fn load(options: &Options) -> Result<Vec<Source>, ConfigError> {
    let profiles = options.profiles();
    let names = file_names(&options.spring_application_name, &profiles);
    let mut sources = Vec::new();
    let mut found = Vec::new();

    for name in &names {
        for (extension, parse) in FORMATS {
            let file_name = format!("{name}.{extension}");
            let path = options.config_dir.join(&file_name);
            let content = match fs::read_to_string(&path) {
                Ok(content) => content,
                // A missing file is expected, any other error (permissions,
                // YAML syntax...) stops the program
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    debug!("{file_name}: not found");
                    continue;
                }
                Err(source) => return Err(ConfigError::Read { path, source }),
            };
            // Byte order mark written by some Windows editors
            let content = content.strip_prefix('\u{feff}').unwrap_or(&content);
            let documents = match parse(content, &file_name) {
                Ok(documents) => documents,
                Err(source) => return Err(ConfigError::Yaml { path, source }),
            };
            for (index, document) in documents.into_iter().enumerate() {
                let active = profiles::is_active(&document.values, &profiles).map_err(|e| {
                    ConfigError::ProfileExpression {
                        path: path.clone(),
                        expression: e.expression,
                        reason: e.reason,
                    }
                })?;
                let number = index + 1;
                if !active {
                    debug!("{file_name}: document {number} skipped, its profiles are not active");
                    continue;
                }
                debug!(
                    "{file_name}: document {number}, {} keys",
                    document.values.len()
                );
                for (key, value) in &document.values {
                    trace!("  {key} = {}", shown(value));
                }
                sources.push(
                    Source::new(&file_name, document.values).with_empty_lists(document.empty_lists),
                );
            }
            found.push(file_name);
        }
    }

    if found.is_empty() {
        info!(
            "Local files: none found in {} ({})",
            options.config_dir.display(),
            names.join(", ")
        );
    } else {
        info!("Local files: {}", found.join(", "));
    }
    Ok(sources)
}

/// Increasing priority (the last one wins), as in Spring Cloud Config:
/// `application` < `application-<app>` < for each profile (the last one
/// wins): `application-<profile>` < `application-<app>-<profile>`.
/// A profile file therefore wins over an application file without profile.
fn file_names(application: &str, profiles: &[String]) -> Vec<String> {
    // Default application `application`: no `application-application*` files
    let named_app = application != FILE_PREFIX;
    let mut names = vec![FILE_PREFIX.to_string()];
    if named_app {
        names.push(format!("{FILE_PREFIX}-{application}"));
    }
    for profile in profiles {
        names.push(format!("{FILE_PREFIX}-{profile}"));
        if named_app {
            names.push(format!("{FILE_PREFIX}-{application}-{profile}"));
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::file_names;

    fn names(application: &str, profiles: &[&str]) -> Vec<String> {
        let profiles: Vec<String> = profiles.iter().map(|p| (*p).to_string()).collect();
        file_names(application, &profiles)
    }

    #[test]
    fn file_order_as_spring_cloud_config() {
        assert_eq!(
            names("app", &["a", "b"]),
            [
                "application",
                "application-app",
                "application-a",
                "application-app-a",
                "application-b",
                "application-app-b",
            ]
        );
    }

    #[test]
    fn default_application_without_duplicate() {
        assert_eq!(
            names("application", &["default"]),
            ["application", "application-default"]
        );
    }
}
