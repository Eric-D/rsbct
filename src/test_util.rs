//! Helpers shared by the unit tests

use crate::config::Values;

/// Configuration from `(key, value)` pairs
pub(crate) fn values(pairs: &[(&str, &str)]) -> Values {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}
