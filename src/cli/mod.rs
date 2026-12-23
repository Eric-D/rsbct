//! Command line: options, environment variables and logs

use std::path::PathBuf;
use std::time::Duration;

use clap::{ArgAction, Parser};
use rsbct::{Options, SccOptions};

pub(crate) mod ai_help;
pub(crate) mod logging;

/// Generates files from Tera templates and the Spring configuration
/// (application* files, environment variables, Spring Cloud Config).
///
/// Examples:
///
///   1. Local configuration only:
///      $ rsbct --active-profile dev
///
///   2. With a Spring Cloud Config server:
///      $ rsbct --spring-cloud-config-uri <http://config-server:8888> --spring-application-name my-app --active-profile prod
///
///   3. With environment variables (Spring names, RSBCT_* for the others):
///      $ export `SPRING_CLOUD_CONFIG_URI=http://localhost:8888` `SPRING_PROFILES_ACTIVE=prod`
///      $ rsbct
///
///   4. Check the templates without writing anything:
///      $ rsbct --dry-run
///
/// Full documentation (templates, extensions, errors): rsbct --help-ai
// Shown as is by `--help` (verbatim_doc_comment): the indentation is wanted
#[allow(clippy::doc_overindented_list_items)]
#[derive(Parser, Debug, Clone)]
#[command(name = "rsbct", version, about, long_about, verbatim_doc_comment)]
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct Cli {
    /// Spring Cloud Config server URL (without URL: local configuration only)
    // May contain a password: its value is not shown by `--help`
    #[arg(long, env = "SPRING_CLOUD_CONFIG_URI", hide_env_values = true)]
    spring_cloud_config_uri: Option<String>,
    /// Spring Cloud Config user (Basic Auth)
    #[arg(long, env = "SPRING_CLOUD_CONFIG_USERNAME")]
    spring_cloud_config_username: Option<String>,
    /// Spring Cloud Config password (Basic Auth); prefer the environment variable
    #[arg(long, env = "SPRING_CLOUD_CONFIG_PASSWORD", hide_env_values = true)]
    spring_cloud_config_password: Option<String>,
    /// Spring Cloud Config token, sent as `Authorization: Bearer <token>`
    #[arg(long, env = "SPRING_CLOUD_CONFIG_TOKEN", hide_env_values = true)]
    spring_cloud_config_token: Option<String>,
    /// Header carrying the token instead of `Authorization` (e.g. X-Config-Token)
    #[arg(long, env = "RSBCT_SPRING_CLOUD_CONFIG_TOKEN_HEADER")]
    spring_cloud_config_token_header: Option<String>,
    /// Spring Cloud Config label (branch / tag); without label, the server default
    #[arg(long, env = "SPRING_CLOUD_CONFIG_LABEL")]
    label: Option<String>,
    /// Timeout of each request to the Spring Cloud Config server, in seconds
    #[arg(long, default_value = "5", env = "RSBCT_SPRING_CLOUD_CONFIG_TIMEOUT")]
    spring_cloud_config_timeout: u64,
    /// Duration during which transient server errors are retried, in seconds
    #[arg(
        long,
        default_value = "15",
        env = "RSBCT_SPRING_CLOUD_CONFIG_RETRY_DURATION"
    )]
    spring_cloud_config_retry_duration: u64,
    /// Does not check the TLS certificate of the Spring Cloud Config server
    #[arg(short = 'k', long, env = "RSBCT_INSECURE", value_parser = flag)]
    insecure: bool,
    /// Spring application name (application-<app>* files and Spring Cloud Config path)
    #[arg(long, default_value = "application", env = "SPRING_APPLICATION_NAME")]
    spring_application_name: String,
    /// Active profile(s), comma separated (`ACTIVE_PROFILE` variable also accepted) [default: default]
    #[arg(short, long, env = "SPRING_PROFILES_ACTIVE")]
    active_profile: Option<String>,
    /// Folder of the application*.properties / .yml / .yaml files
    #[arg(long, default_value = ".", env = "RSBCT_CONFIG_DIR")]
    config_dir: PathBuf,
    /// Only reads the environment variables starting with this prefix (all by default)
    #[arg(long, env = "RSBCT_ENV_PREFIX")]
    env_prefix: Option<String>,
    /// Templates folder
    #[arg(long, default_value = "templates", env = "RSBCT_INPUT_DIR")]
    input_dir: PathBuf,
    /// Output folder of the generated files
    #[arg(long, default_value = "./output", env = "RSBCT_OUTPUT_DIR")]
    output_dir: PathBuf,
    /// Glob of the --input-dir files never generated, e.g. included partials (repeatable or comma separated)
    #[arg(long, value_delimiter = ',', env = "RSBCT_EXCLUDE")]
    exclude: Vec<String>,
    /// Glob of the --input-dir files copied as is, without rendering, e.g. binaries (repeatable or comma separated)
    #[arg(long, value_delimiter = ',', env = "RSBCT_COPY")]
    copy: Vec<String>,
    /// Empties the output folder before writing
    #[arg(long, env = "RSBCT_CLEAN_OUTPUT", value_parser = flag)]
    clean_output: bool,
    /// Loads the configuration and renders every template without writing anything (check)
    #[arg(long, env = "RSBCT_DRY_RUN", value_parser = flag)]
    dry_run: bool,
    /// Shows the keys overridden while merging the configuration sources
    #[arg(long, env = "RSBCT_SHOW_OVERRIDES", value_parser = flag)]
    show_overrides: bool,
    /// Shows the configuration values in the logs (masked by default: secrets)
    #[arg(long, env = "RSBCT_SHOW_VALUES", value_parser = flag)]
    show_values: bool,
    /// More logs: -v (debug), -vv (trace); overrides `RUST_LOG`
    #[arg(short, long, action = ArgAction::Count, conflicts_with = "quiet")]
    pub(crate) verbose: u8,
    /// Fewer logs: -q (warnings and errors), -qq (errors only)
    #[arg(short, long, action = ArgAction::Count)]
    pub(crate) quiet: u8,
    /// Prints a full Markdown documentation tailored for AI agents, then exits
    #[arg(long)]
    pub(crate) help_ai: bool,
}

/// Value of a boolean option in an environment variable. Empty: not set, as
/// for the other options.
fn flag(value: &str) -> Result<bool, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "" | "false" | "0" | "no" | "off" => Ok(false),
        _ => Err("expected true or false".to_string()),
    }
}

/// An empty value (`SPRING_CLOUD_CONFIG_URI=${URI:-}` in a CI job) is the same
/// as no value
fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

impl From<Cli> for Options {
    fn from(cli: Cli) -> Self {
        // SPRING_PROFILES_ACTIVE (through clap), then ACTIVE_PROFILE, then `default`
        let active_profile = non_empty(cli.active_profile)
            .or_else(|| non_empty(std::env::var("ACTIVE_PROFILE").ok()))
            .unwrap_or_else(|| "default".to_string());
        Options {
            scc: SccOptions {
                uri: non_empty(cli.spring_cloud_config_uri),
                username: non_empty(cli.spring_cloud_config_username),
                password: non_empty(cli.spring_cloud_config_password),
                token: non_empty(cli.spring_cloud_config_token),
                token_header: non_empty(cli.spring_cloud_config_token_header),
                label: non_empty(cli.label),
                insecure: cli.insecure,
                timeout: Duration::from_secs(cli.spring_cloud_config_timeout),
                retry_duration: Duration::from_secs(cli.spring_cloud_config_retry_duration),
            },
            spring_application_name: non_empty(Some(cli.spring_application_name))
                .unwrap_or_else(|| "application".to_string()),
            active_profile,
            show_overrides: cli.show_overrides,
            show_values: cli.show_values,
            env_prefix: non_empty(cli.env_prefix),
            config_dir: cli.config_dir,
            input_dir: cli.input_dir,
            output_dir: cli.output_dir,
            clean_output: cli.clean_output,
            dry_run: cli.dry_run,
            exclude: cli.exclude,
            copy: cli.copy,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn consistent_cli() {
        Cli::command().debug_assert();
    }

    #[test]
    fn boolean_variables() {
        for value in ["true", "1", "YES", " on "] {
            assert_eq!(flag(value), Ok(true), "{value}");
        }
        for value in ["false", "0", "no", "off", ""] {
            assert_eq!(flag(value), Ok(false), "{value}");
        }
        assert!(flag("flase").is_err());
    }

    #[test]
    fn empty_values_are_ignored() {
        let options = |args: &[&str]| {
            Options::from(Cli::try_parse_from([&["rsbct"], args].concat()).unwrap())
        };
        let empty = options(&[
            "--spring-cloud-config-uri=",
            "--spring-cloud-config-username=",
            "--spring-cloud-config-token= ",
            "--spring-application-name=",
            "--label=",
            "--env-prefix=",
        ]);
        assert_eq!(empty.scc.uri, None);
        assert_eq!(empty.scc.username, None);
        assert_eq!(empty.scc.token, None);
        assert_eq!(empty.scc.label, None);
        assert_eq!(empty.env_prefix, None);
        assert_eq!(empty.spring_application_name, "application");

        let set = options(&["--spring-cloud-config-uri=http://h", "--dry-run"]);
        assert_eq!(set.scc.uri.as_deref(), Some("http://h"));
        assert!(set.dry_run && !set.clean_output);
    }
}
