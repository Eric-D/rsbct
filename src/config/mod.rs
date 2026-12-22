//! Configuration sources (local files, environment, Spring Cloud Config),
//! their merge and the resolution of the `${...}` placeholders.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use log::info;
use regex::Regex;

use crate::redact::shown;
use crate::static_regex;

pub(crate) mod env;
pub(crate) mod local;
pub(crate) mod resolver;
pub mod scc;

static INDEX: LazyLock<Regex> = LazyLock::new(|| static_regex(r"\[(\d+)\]"));

/// Configuration values by canonical key (see [`canonical_key`])
pub(crate) type Values = BTreeMap<String, String>;

/// `server[0].name` and `server.0.name` are the same key: the second form is
/// the one used internally
pub(crate) fn canonical_key(key: &str) -> Cow<'_, str> {
    if key.contains('[') {
        INDEX.replace_all(key, ".$1")
    } else {
        Cow::Borrowed(key)
    }
}

/// Configuration source to merge: a document of a file, the environment, a
/// property source of the Spring Cloud Config server
#[derive(Debug, Default)]
pub(crate) struct Source {
    name: String,
    values: Values,
    /// Lists defined by the source (keys written with `[0]`, YAML lists):
    /// they replace the whole list of the previous sources
    lists: BTreeSet<String>,
    empty_lists: BTreeSet<String>,
    /// Values are taken as is, their `${...}` are not resolved
    /// (environment variables)
    literal: bool,
}

impl Source {
    /// The last value of a key wins
    pub(crate) fn new(
        name: impl Into<String>,
        values: impl IntoIterator<Item = (String, String)>,
    ) -> Self {
        let mut source = Source {
            name: name.into(),
            ..Source::default()
        };
        for (key, value) in values {
            for index in INDEX.find_iter(&key) {
                let list = canonical_key(&key[..index.start()]);
                source.lists.insert(list.into_owned());
            }
            source
                .values
                .insert(canonical_key(&key).into_owned(), value);
        }
        source
    }

    pub(crate) fn with_empty_lists(mut self, keys: impl IntoIterator<Item = String>) -> Self {
        let keys = keys.into_iter().map(|k| canonical_key(&k).into_owned());
        self.empty_lists.extend(keys);
        self
    }

    pub(crate) fn literal(mut self) -> Self {
        self.literal = true;
        self
    }
}

/// Merged sources
#[derive(Debug, Default)]
pub(crate) struct Merged {
    pub(crate) values: Values,
    /// Keys whose final value comes from a literal source
    pub(crate) literal_keys: BTreeSet<String>,
    /// Lists without any item
    pub(crate) empty_lists: BTreeSet<String>,
}

impl Merged {
    /// Removes the list `list` (its items, or its simple value `a,b`) and
    /// returns the number of removed keys
    fn remove_list(&mut self, list: &str) -> usize {
        let in_list = |key: &str| {
            key.strip_prefix(list).is_some_and(|rest| {
                rest.is_empty()
                    || rest.strip_prefix('.').is_some_and(|rest| {
                        let index = rest.split('.').next().unwrap_or(rest);
                        !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit())
                    })
            })
        };
        let before = self.values.len();
        self.values.retain(|key, _| !in_list(key));
        self.literal_keys.retain(|key| !in_list(key));
        self.empty_lists.retain(|key| !in_list(key));
        before - self.values.len()
    }

    fn add(&mut self, source: Source, show_overrides: bool) {
        let name = &source.name;
        for list in source.lists.iter().chain(&source.empty_lists) {
            let removed = self.remove_list(list);
            if show_overrides && removed > 0 {
                info!("List '{list}' from '{name}' replaces the previous one ({removed} keys)");
            }
        }
        for (key, value) in source.values {
            if source.literal {
                self.literal_keys.insert(key.clone());
            } else {
                self.literal_keys.remove(&key);
            }
            if show_overrides
                && let Some(old_value) = self.values.get(&key)
                && *old_value != value
            {
                info!(
                    "Key '{key}' (value '{}') from '{name}' overrides the previous value '{}'",
                    shown(&value),
                    shown(old_value)
                );
            }
            self.values.insert(key, value);
        }
        self.empty_lists.extend(source.empty_lists);
    }
}

/// Merges the sources in order, the last one wins
pub(crate) fn merge(sources: impl IntoIterator<Item = Source>, show_overrides: bool) -> Merged {
    let mut merged = Merged::default();
    for source in sources {
        merged.add(source, show_overrides);
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::values;

    fn source(pairs: &[(&str, &str)]) -> Source {
        Source::new(
            "test",
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string())),
        )
    }

    #[test]
    fn last_source_wins() {
        let merged = merge(
            [
                source(&[("key1", "local"), ("key2", "local")]),
                source(&[("key2", "env"), ("key3", "env")]).literal(),
                source(&[("key3", "scc")]),
            ],
            false,
        );
        assert_eq!(
            merged.values,
            values(&[("key1", "local"), ("key2", "env"), ("key3", "scc")])
        );
        // key2 comes from the environment; key3 too, but SCC overrode it
        assert_eq!(merged.literal_keys, BTreeSet::from(["key2".to_string()]));
    }

    #[test]
    fn one_key_for_both_index_notations() {
        assert_eq!(canonical_key("a[0].b[12][3]"), "a.0.b.12.3");
        assert_eq!(canonical_key("a[x]"), "a[x]");
        let merged = merge([source(&[("a[0].b", "1"), ("a.0.b", "2")])], false);
        assert_eq!(merged.values, values(&[("a.0.b", "2")]));
    }

    #[test]
    fn a_list_replaces_the_whole_previous_list() {
        let base = || {
            source(&[
                ("l[0].x", "a"),
                ("l[1].x", "b"),
                ("l[1].sub[0]", "c"),
                ("list", "other"),
                ("l.name", "kept"),
            ])
        };
        let merged = merge([base(), source(&[("l[0].x", "z")])], false);
        assert_eq!(
            merged.values,
            values(&[("l.0.x", "z"), ("l.name", "kept"), ("list", "other")])
        );
        // The dotted form only overrides the given item
        let merged = merge([base(), source(&[("l.1.x", "z")])], false);
        assert_eq!(merged.values["l.0.x"], "a");
        assert_eq!(merged.values["l.1.x"], "z");
        assert_eq!(merged.values["l.1.sub.0"], "c");
    }

    #[test]
    fn a_list_replaces_a_simple_value_and_an_empty_list_removes_the_items() {
        let merged = merge([source(&[("l", "a,b")]), source(&[("l[0]", "z")])], false);
        assert_eq!(merged.values, values(&[("l.0", "z")]));

        let empty = source(&[]).with_empty_lists(["l".to_string()]);
        let merged = merge([source(&[("l[0]", "a"), ("l[1]", "b")]), empty], false);
        assert!(merged.values.is_empty());
        assert_eq!(merged.empty_lists, BTreeSet::from(["l".to_string()]));

        let empty = source(&[]).with_empty_lists(["l".to_string()]);
        let merged = merge([empty, source(&[("l[0]", "a")])], false);
        assert_eq!(merged.values, values(&[("l.0", "a")]));
        assert!(merged.empty_lists.is_empty());
    }
}
