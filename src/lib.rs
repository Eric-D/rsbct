//! Generates files from Tera templates and Spring configuration (local
//! `application*` files, environment variables, Spring Cloud Config).
//!
//! The binary (`main.rs`) only parses the command line, builds the
//! [`Options`] and calls [`run`].

use std::path::PathBuf;

use log::{debug, info, warn};

use crate::config::Source;
use crate::template::context::TemplateConfig;
use crate::template::engine::Generation;
use crate::template::glob::Patterns;
use crate::template::input::Selection;

mod config;
pub mod error;
mod redact;
mod template;
#[cfg(test)]
mod test_util;

pub use config::scc::SccOptions;
pub use error::{AppError, format_error_chain};

/// Options of a run, independent from the command line
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)] // one field per CLI flag
pub struct Options {
    /// Spring Cloud Config server (`uri` set to `None`: local configuration only)
    pub scc: SccOptions,
    pub spring_application_name: String,
    /// Active profile(s), comma separated
    pub active_profile: String,
    pub show_overrides: bool,
    /// Shows configuration values in the logs (masked otherwise)
    pub show_values: bool,
    /// Only reads the environment variables starting with this prefix
    pub env_prefix: Option<String>,
    /// Folder of the `application*.properties` / `.yml` / `.yaml` files
    pub config_dir: PathBuf,
    pub input_dir: PathBuf,
    pub output_dir: PathBuf,
    pub clean_output: bool,
    /// Renders every template without writing anything
    pub dry_run: bool,
    /// Glob patterns of the `input_dir` files that are never generated (partials...)
    pub exclude: Vec<String>,
    /// Glob patterns of the `input_dir` files copied as is (binaries...)
    pub copy: Vec<String>,
}

impl Options {
    /// Active profiles, in order (the last one has the highest priority)
    #[must_use]
    pub fn profiles(&self) -> Vec<String> {
        self.active_profile
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect()
    }
}

/// Loads the configuration, then generates the files from the templates.
///
/// # Errors
///
/// Any blocking error: unreadable configuration file, Spring Cloud Config
/// failure, invalid template, rendering error, unwritable output...
pub fn run(options: &Options) -> Result<(), AppError> {
    redact::set_show_values(options.show_values);

    debug!("Loading the configuration");
    let local_files = config::local::load(options)?;
    let environment = config::env::load(options.env_prefix.as_deref());
    let remote = config::scc::load(options)?;

    let (merged, literal_keys) = config::merge(
        vec![
            Source {
                name: "local files",
                values: local_files,
                literal: false,
            },
            // Environment variable values are never resolved
            Source {
                name: "environment",
                values: environment,
                literal: true,
            },
            Source {
                name: "Spring Cloud Config",
                values: remote,
                literal: false,
            },
        ],
        options.show_overrides,
    );

    let resolved = config::resolver::resolve(&merged, &literal_keys);
    for (key, reason) in &resolved.unresolved {
        warn!("Key '{key}' is unresolved ({reason}): error if a template uses it");
    }
    info!("Configuration loaded: {} keys", resolved.values.len());

    let config = TemplateConfig::with_unresolved(resolved.values, resolved.unresolved);
    template::engine::generate(
        &config,
        &Generation {
            input_dir: &options.input_dir,
            output_dir: &options.output_dir,
            clean_output: options.clean_output,
            dry_run: options.dry_run,
            selection: Selection {
                exclude: Patterns::new(&options.exclude),
                copy: Patterns::new(&options.copy),
            },
        },
    )?;
    Ok(())
}

/// Compiles a regex hard-coded in the source. An invalid pattern is a
/// programming error (caught by the unit tests using the regex), not a user
/// error: stop with the faulty pattern.
pub(crate) fn static_regex(pattern: &str) -> regex::Regex {
    match regex::Regex::new(pattern) {
        Ok(regex) => regex,
        Err(e) => panic!("invalid regex `{pattern}`: {e}"),
    }
}
