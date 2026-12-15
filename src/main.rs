use std::process::ExitCode;

use clap::Parser;
use env_logger::{Builder, Env};
use log::error;
use rsbct::{Options, format_error_chain, run};

mod cli;

fn main() -> ExitCode {
    let cli = cli::Cli::parse();
    let mut logger = Builder::from_env(Env::default().default_filter_or("info"));
    if let Some(level) = cli::log_level(cli.verbose, cli.quiet) {
        logger.filter_level(level);
    }
    logger.init();

    if cli.help_ai {
        print!("{}", cli::ai_help::render());
        return ExitCode::SUCCESS;
    }

    // Single error exit point: message and chain of causes, exit code 1
    match run(&Options::from(cli)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            error!("{}", format_error_chain(&err));
            ExitCode::FAILURE
        }
    }
}
