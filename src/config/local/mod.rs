//! Local `application*` files (`.yml`, `.yaml`, `.properties`), read in the
//! Spring Cloud Config order

use std::collections::HashMap;
use std::path::Path;

use log::{debug, info};

use crate::Options;
use crate::error::ConfigError;

pub(crate) mod properties;
pub(crate) mod yaml;

use properties::PropertiesParser;
use yaml::YamlParser;

const FILE_PREFIX: &str = "application";

/// Parser of one configuration file format
pub(crate) trait FileParser {
    /// Flattened keys and values of the file, in order
    fn parse_file(&self, file: &Path) -> Result<Vec<(String, String)>, ConfigError>;
    /// Extensions read for each file name, in this order
    fn extensions(&self) -> &'static [&'static str];
}

/// Merged local files. For a given name, `.yml` then `.yaml` then
/// `.properties` are read: the `.properties` wins, as in Spring Boot.
pub(crate) fn load(options: &Options) -> Result<HashMap<String, String>, ConfigError> {
    let parsers: [&dyn FileParser; 2] = [&YamlParser::new(options.profiles()), &PropertiesParser];
    let names = file_names(&options.spring_application_name, &options.profiles());
    let config = load_files(
        &names,
        &parsers,
        &options.config_dir,
        options.show_overrides,
    )?;
    Ok(config)
}

/// Loads the files in the order of `names` (the last one wins). For a given
/// name, the parsers (and their extensions) are applied in the given order.
fn load_files(
    names: &[String],
    parsers: &[&dyn FileParser],
    base_dir: &Path,
    show_overrides: bool,
) -> Result<HashMap<String, String>, ConfigError> {
    let mut config = HashMap::new();
    let mut found = Vec::new();

    for name in names {
        for parser in parsers {
            for extension in parser.extensions() {
                let file_name = format!("{name}.{extension}");
                match parser.parse_file(&base_dir.join(&file_name)) {
                    Ok(values) => {
                        debug!("{file_name}: {} keys", values.len());
                        super::merge_into(
                            &mut config,
                            values.into_iter().collect(),
                            &file_name,
                            show_overrides,
                        );
                        found.push(file_name);
                    }
                    // A missing file is expected, any other error (permissions,
                    // YAML syntax...) stops the program
                    Err(e) if e.is_not_found() => debug!("{file_name}: not found"),
                    Err(e) => return Err(e),
                }
            }
        }
    }

    if found.is_empty() {
        info!(
            "Local files: none found in {} ({})",
            base_dir.display(),
            names.join(", ")
        );
    } else {
        info!("Local files: {}", found.join(", "));
    }
    Ok(config)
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
    use super::*;

    fn profiles(list: &[&str]) -> Vec<String> {
        list.iter().map(|p| (*p).to_string()).collect()
    }

    #[test]
    fn missing_file_is_ignored_but_not_an_invalid_yaml() {
        let parser = YamlParser::new(vec![]);
        let missing = parser
            .parse_file(Path::new("file_that_does_not_exist.yml"))
            .unwrap_err();
        assert!(missing.is_not_found());

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("application.yml");
        std::fs::write(&path, "a: [\n").unwrap();
        let invalid = parser.parse_file(&path).unwrap_err();
        assert!(!invalid.is_not_found());
        assert!(matches!(invalid, ConfigError::Yaml { .. }));
    }

    #[test]
    fn file_priority() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        // The profile file wins over the base file, whatever the format
        std::fs::write(
            dir.join("application.yml"),
            "a: base_yml\nb: base_yml\nc: base_yml\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("application-prod.properties"),
            "a=prod_properties\n",
        )
        .unwrap();
        // For a given name, the .properties wins over the .yml
        std::fs::write(dir.join("application.properties"), "b=base_properties\n").unwrap();

        let yaml = YamlParser::new(vec![]);
        let parsers: [&dyn FileParser; 2] = [&yaml, &PropertiesParser];
        let names = file_names("app", &profiles(&["prod"]));
        let config = load_files(&names, &parsers, dir, false).unwrap();

        assert_eq!(config["a"], "prod_properties");
        assert_eq!(config["b"], "base_properties");
        assert_eq!(config["c"], "base_yml");
    }

    #[test]
    fn file_order_as_spring_cloud_config() {
        assert_eq!(
            file_names("app", &profiles(&["a", "b"])),
            vec![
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
            file_names("application", &profiles(&["default"])),
            vec!["application", "application-default"]
        );
    }
}
