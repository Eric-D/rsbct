//! Configuration seen by the templates: the context (nested objects) and the
//! `get_config` filter / function (flat keys)

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde_json::Value;
use tera::{Kwargs, State, TeraResult};

use super::tree::to_tree;
use crate::config::resolver::Unresolved;

/// Marker replacing, in the template context, the value of an unresolved
/// key: `\u{E000}<index>\u{E001}`. Private use Unicode characters, unchanged
/// by `upper`, `lower`, `json_encode`... A rendered file containing it used
/// the key: the rendering fails.
const MARK_START: char = '\u{E000}';
const MARK_END: char = '\u{E001}';

#[derive(Clone)]
pub(crate) struct TemplateConfig {
    values: Arc<HashMap<String, String>>,
    tree: Arc<Value>,
    /// Unresolved keys, the index is used in the marker
    unresolved: Arc<Vec<(String, Unresolved)>>,
}

impl TemplateConfig {
    #[cfg(test)]
    pub(crate) fn new(values: HashMap<String, String>) -> Self {
        Self::with_unresolved(values, BTreeMap::new())
    }

    /// Configuration where some keys could not be resolved: they only cause
    /// an error when a template uses them.
    pub(crate) fn with_unresolved(
        values: HashMap<String, String>,
        unresolved: BTreeMap<String, Unresolved>,
    ) -> Self {
        let unresolved: Vec<(String, Unresolved)> = unresolved.into_iter().collect();
        let mut for_templates = values.clone();
        for (index, (key, _)) in unresolved.iter().enumerate() {
            for_templates.insert(key.clone(), format!("{MARK_START}{index}{MARK_END}"));
        }
        Self {
            values: Arc::new(values),
            tree: Arc::new(to_tree(&for_templates)),
            unresolved: Arc::new(unresolved),
        }
    }

    /// Unresolved keys whose value appears in a rendered file: (key, reason)
    pub(crate) fn unresolved_in(&self, rendered: &str) -> Vec<(String, String)> {
        let mut indexes: Vec<usize> = rendered
            .split(MARK_START)
            .skip(1)
            .filter_map(|part| part.split_once(MARK_END))
            .filter_map(|(index, _)| index.parse().ok())
            .collect();
        indexes.sort_unstable();
        indexes.dedup();
        indexes
            .into_iter()
            .filter_map(|index| self.unresolved.get(index))
            .map(|(key, reason)| (key.clone(), reason.to_string()))
            .collect()
    }

    /// Template context: keys as nested objects and lists
    pub(crate) fn tree(&self) -> &Value {
        &self.tree
    }

    pub(crate) fn get(&self, name: &str) -> TeraResult<String> {
        if let Some((_, reason)) = self.unresolved.iter().find(|(key, _)| key == name) {
            return Err(tera::Error::message(format!(
                "get_config: key '{name}' is unresolved: {reason}"
            )));
        }
        self.values.get(name).cloned().ok_or_else(|| {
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
    use super::*;

    fn config(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    #[test]
    fn existing_key() {
        let config = TemplateConfig::new(config(&[("myKey", "myVal")]));
        assert_eq!(config.get("myKey").unwrap(), "myVal");
    }

    #[test]
    fn missing_key() {
        let config = TemplateConfig::new(config(&[("myKey", "myVal")]));
        let err = config.get("myKey2").unwrap_err();
        assert!(err.to_string().contains("'myKey2' does not exist"));
    }

    #[test]
    fn unresolved_key() {
        let config = TemplateConfig::with_unresolved(
            config(&[("ok", "v")]),
            BTreeMap::from([(
                "a.b".to_string(),
                Unresolved::Missing("missing".to_string()),
            )]),
        );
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
}
