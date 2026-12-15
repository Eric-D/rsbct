//! Configuration sources (local files, environment, Spring Cloud Config),
//! their merge and the resolution of the `${...}` placeholders.

use std::collections::{HashMap, HashSet};

use log::info;

use crate::redact::shown;

pub(crate) mod env;
pub(crate) mod local;
pub(crate) mod resolver;
pub mod scc;

/// Configuration source to merge
pub(crate) struct Source<'a> {
    pub(crate) name: &'a str,
    pub(crate) values: HashMap<String, String>,
    /// Values are taken as is, their `${...}` are not resolved
    /// (environment variables)
    pub(crate) literal: bool,
}

/// Merges the sources in order (the last one wins). Also returns the keys
/// whose final value comes from a literal source.
pub(crate) fn merge(
    sources: Vec<Source>,
    show_overrides: bool,
) -> (HashMap<String, String>, HashSet<String>) {
    let mut merged = HashMap::new();
    let mut literal_keys = HashSet::new();

    for source in sources {
        for key in source.values.keys() {
            if source.literal {
                literal_keys.insert(key.clone());
            } else {
                literal_keys.remove(key);
            }
        }
        merge_into(&mut merged, source.values, source.name, show_overrides);
    }

    (merged, literal_keys)
}

/// Adds `source` to `target`, overriding the existing keys
pub(crate) fn merge_into(
    target: &mut HashMap<String, String>,
    source: HashMap<String, String>,
    source_name: &str,
    show_overrides: bool,
) {
    for (key, value) in source {
        if show_overrides
            && let Some(old_value) = target.get(&key)
            && old_value != &value
        {
            info!(
                "Key '{key}' (value '{}') from '{source_name}' overrides the previous value '{}'",
                shown(&value),
                shown(old_value)
            );
        }
        target.insert(key, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    #[test]
    fn last_source_wins() {
        let source = |name, values, literal| Source {
            name,
            values,
            literal,
        };
        let (merged, literal) = merge(
            vec![
                source("local", map(&[("key1", "local"), ("key2", "local")]), false),
                source("env", map(&[("key2", "env"), ("key3", "env")]), true),
                source("scc", map(&[("key3", "scc")]), false),
            ],
            false,
        );

        assert_eq!(merged["key1"], "local");
        assert_eq!(merged["key2"], "env");
        assert_eq!(merged["key3"], "scc");
        // key2 comes from the environment; key3 too, but SCC overrode it
        assert_eq!(literal, HashSet::from(["key2".to_string()]));
    }
}
