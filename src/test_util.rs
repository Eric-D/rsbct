//! Helpers shared by the unit tests

use std::collections::HashMap;

/// Configuration from `(key, value)` pairs
pub(crate) fn values(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}
