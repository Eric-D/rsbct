use std::process::ExitCode;

use clap::Parser;
use log::error;
use rsbct::{Options, format_error_chain, run};

mod cli;

fn main() -> ExitCode {
    let cli = cli::Cli::parse();
    cli::logging::init(cli.verbose, cli.quiet);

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
