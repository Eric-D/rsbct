//! Configuration seen by the templates: the context (nested objects) and the
//! `get_config` filter / function (flat keys)

use std::fmt::Display;
use std::sync::Arc;

use serde_json::Value;
use tera::{Kwargs, State, TeraResult};

use super::tree::to_tree;
use crate::config::resolver::{Resolved, Unresolved};
use crate::config::{Values, canonical_key};

/// Marker replacing, in the template context, the value of an unresolved key:
/// start, index in hexadecimal, end. It is made of Unicode noncharacters,
/// absent from any text and unchanged by `upper`, `lower`, `json_encode`...: a
/// rendered file containing one of them used an unresolved key.
const MARK_START: char = '\u{FDE0}';
const MARK_END: char = '\u{FDE1}';
const MARK_DIGITS: std::ops::RangeInclusive<char> = '\u{FDD0}'..='\u{FDDF}';

fn is_mark(c: char) -> bool {
    MARK_DIGITS.contains(&c) || c == MARK_START || c == MARK_END
}

fn marker(index: usize) -> String {
    let digits = format!("{index:x}");
    let digits = digits
        .chars()
        .filter_map(|c| MARK_DIGITS.clone().nth(c.to_digit(16)? as usize));
    std::iter::once(MARK_START)
        .chain(digits)
        .chain(std::iter::once(MARK_END))
        .collect()
}

#[derive(Clone)]
pub(crate) struct TemplateConfig {
    values: Arc<Values>,
    tree: Arc<Value>,
    /// Unresolved keys, the index is used in the marker
    unresolved: Arc<Vec<(String, Unresolved)>>,
}

fn unresolved_error(key: &str, reason: impl Display) -> tera::Error {
    tera::Error::message(format!("key '{key}' is unresolved: {reason}"))
}

impl TemplateConfig {
    /// The keys that could not be resolved only cause an error when a
    /// template uses them
    pub(crate) fn new(resolved: Resolved) -> Self {
        let Resolved {
            values,
            unresolved,
            empty_lists,
        } = resolved;
        let unresolved: Vec<(String, Unresolved)> = unresolved.into_iter().collect();
        let mut for_templates = values.clone();
        for (index, (key, _)) in unresolved.iter().enumerate() {
            for_templates.insert(key.clone(), marker(index));
        }
        Self {
            values: Arc::new(values),
            tree: Arc::new(to_tree(&for_templates, &empty_lists)),
            unresolved: Arc::new(unresolved),
        }
    }

    #[cfg(test)]
    pub(crate) fn from_pairs(pairs: &[(&str, &str)]) -> Self {
        Self::new(Resolved {
            values: crate::test_util::values(pairs),
            ..Resolved::default()
        })
    }

    /// Unresolved keys whose value appears in a text: (key, reason). All of
    /// them if a marker was cut by a filter (`truncate`, `split`...).
    pub(crate) fn unresolved_in(&self, text: &str) -> Vec<(String, String)> {
        let marks: String = text.chars().filter(|c| is_mark(*c)).collect();
        if marks.is_empty() {
            return Vec::new();
        }
        let mut left = marks.clone();
        let mut found = Vec::new();
        for (index, (key, reason)) in self.unresolved.iter().enumerate() {
            let marker = marker(index);
            if marks.contains(&marker) {
                left = left.replace(&marker, "");
                found.push((key.clone(), reason.to_string()));
            }
        }
        if !left.is_empty() {
            let all = self.unresolved.iter();
            return all.map(|(k, r)| (k.clone(), r.to_string())).collect();
        }
        found
    }

    /// Error if a text contains an unresolved value: check of the filters whose
    /// output does not contain their input (`sha256`, `b64_encode`...)
    pub(crate) fn check_resolved(&self, text: &str) -> TeraResult<()> {
        match self.unresolved_in(text).first() {
            Some((key, reason)) => Err(unresolved_error(key, reason)),
            None => Ok(()),
        }
    }

    /// Template context: keys as nested objects and lists
    pub(crate) fn tree(&self) -> &Value {
        &self.tree
    }

    pub(crate) fn get(&self, name: &str) -> TeraResult<String> {
        let key = canonical_key(name);
        if let Some((_, reason)) = self.unresolved.iter().find(|(k, _)| *k == key) {
            return Err(unresolved_error(name, reason));
        }
        self.values.get(key.as_ref()).cloned().ok_or_else(|| {
            tera::Error::message(format!(
                "get_config: key '{name}' does not exist in the configuration"
            ))
        })
    }

    /// Filter `{{ "my.key" | get_config }}`
    pub(crate) fn filter(&self, name: &str, _: Kwargs, _: &State) -> TeraResult<String> {
        self.get(name)
    }

    /// Function `{{ get_config(value="my.key") }}`
    pub(crate) fn function(&self, kwargs: Kwargs, _: &State) -> TeraResult<String> {
        match kwargs.get::<&str>("value")? {
            Some(name) => self.get(name),
            None => Err(tera::Error::message(
                "get_config: the 'value' argument is required, e.g. get_config(value=\"my.key\")",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::test_util::values;

    #[test]
    fn existing_key() {
        let config = TemplateConfig::from_pairs(&[("myKey", "myVal"), ("l.0", "a")]);
        assert_eq!(config.get("myKey").unwrap(), "myVal");
        assert_eq!(config.get("l.0").unwrap(), "a");
        assert_eq!(config.get("l[0]").unwrap(), "a");
    }

    #[test]
    fn missing_key() {
        let config = TemplateConfig::from_pairs(&[("myKey", "myVal"), ("l.0", "a")]);
        let err = config.get("myKey2").unwrap_err();
        assert!(err.to_string().contains("'myKey2' does not exist"));
    }

    #[test]
    fn unresolved_key() {
        let config = TemplateConfig::new(Resolved {
            values: values(&[("ok", "v")]),
            unresolved: BTreeMap::from([(
                "a.b".to_string(),
                Unresolved::Missing("missing".to_string()),
            )]),
            ..Resolved::default()
        });
        let err = config.get("a.b").unwrap_err();
        assert!(err.to_string().contains("'a.b' is unresolved"));

        // The context value is a marker found back in the rendered output
        let marker = config.tree()["a"]["b"].as_str().unwrap().to_uppercase();
        let found = config.unresolved_in(&format!("x={marker} y={marker}"));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "a.b");
        assert!(found[0].1.contains("${missing}"));
        assert_eq!(
            config.unresolved_in("x=v"),
            [] as [(std::string::String, std::string::String); 0]
        );
    }

    #[test]
    fn markers_found_even_when_cut() {
        let unresolved = |i: usize| (format!("k{i:02}"), Unresolved::Missing("m".to_string()));
        let config = TemplateConfig::new(Resolved {
            unresolved: (0..20).map(unresolved).collect(),
            ..Resolved::default()
        });
        let found = |text: &str| -> Vec<String> {
            let keys = config.unresolved_in(text).into_iter();
            keys.map(|(key, _)| key).collect()
        };
        assert_eq!(
            found(&format!("{}{}", marker(17), marker(1))),
            ["k01", "k17"]
        );
        // Truncated: the key is unknown, all of them are listed
        assert_eq!(found(&marker(1)[..3]).len(), 20);
        assert_eq!(found("any text \u{E000}").len(), 0);
        assert!(config.check_resolved("text").is_ok());
        assert!(config.check_resolved(&marker(3)).is_err());
    }
}
