//! Logs on stderr

use env_logger::{Builder, Env, Logger};
use log::{Level, LevelFilter, Log, Metadata, Record};

/// Log level set by -v / -q (otherwise `RUST_LOG`, then info)
fn level(verbose: u8, quiet: u8) -> Option<LevelFilter> {
    match (verbose, quiet) {
        (0, 0) => None,
        (1, _) => Some(LevelFilter::Debug),
        (v, _) if v >= 2 => Some(LevelFilter::Trace),
        (_, 1) => Some(LevelFilter::Warn),
        _ => Some(LevelFilter::Error),
    }
}

/// Never logs the traces of the HTTP client: they dump the requests and the
/// responses, with the credentials and the configuration values
struct SafeLogger(Logger);

impl Log for SafeLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        let http_dump = metadata.level() == Level::Trace && metadata.target().starts_with("ureq");
        !http_dump && self.0.enabled(metadata)
    }

    fn log(&self, record: &Record) {
        if self.enabled(record.metadata()) {
            self.0.log(record);
        }
    }

    fn flush(&self) {
        self.0.flush();
    }
}

pub(crate) fn init(verbose: u8, quiet: u8) {
    let mut builder = Builder::from_env(Env::default().default_filter_or("info"));
    if let Some(level) = level(verbose, quiet) {
        builder.filter_level(level);
    }
    let logger = builder.build();
    let max_level = logger.filter();
    // Only fails if a logger is already set: called once, by `main`
    if log::set_boxed_logger(Box::new(SafeLogger(logger))).is_ok() {
        log::set_max_level(max_level);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_levels() {
        assert_eq!(level(0, 0), None);
        assert_eq!(level(1, 0), Some(LevelFilter::Debug));
        assert_eq!(level(3, 0), Some(LevelFilter::Trace));
        assert_eq!(level(0, 1), Some(LevelFilter::Warn));
        assert_eq!(level(0, 2), Some(LevelFilter::Error));
    }
}
