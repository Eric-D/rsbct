//! Flat configuration keys (`a.b.0.c`) turned into the nested objects and
//! lists of the template context

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

use log::warn;
use regex::Regex;
use serde_json::Value;

use crate::static_regex;

static INDEX_KEY: LazyLock<Regex> = LazyLock::new(|| static_regex(r"\[(\d+)\]"));

/// Turns a key like `server[x].name` into `server.x.name`
fn normalize_key(key: &str) -> Cow<'_, str> {
    if key.contains('[') {
        INDEX_KEY.replace_all(key, ".$1")
    } else {
        Cow::Borrowed(key)
    }
}

fn warn_conflict(property_key: &str, key: &str) {
    warn!(
        "Key '{property_key}' is left out of the template objects: '{key}' cannot be added because its parent is already a simple value or a list (conflict between 'x=...' and 'x.y=...'). It is still available through get_config"
    );
}

/// Tree built from the flat keys, before the conversion to JSON. Lists are
/// indexed by a sorted map: no allocation depends on the value of an index
/// (`id.99999999999999=x` creates a single element).
enum Node {
    Leaf(String),
    Object(BTreeMap<String, Node>),
    List(BTreeMap<usize, Node>),
}

impl Node {
    /// Container to create for the next key
    fn container_for(next_key: &str) -> Node {
        if next_key.parse::<usize>().is_ok() {
            Node::List(BTreeMap::new())
        } else {
            Node::Object(BTreeMap::new())
        }
    }

    /// Lists are compacted: the items keep the order of their indexes but the
    /// holes are removed (`a.3=x` gives `a[0] = x`).
    fn into_value(self) -> Value {
        match self {
            Node::Leaf(value) => Value::String(value),
            Node::Object(map) => Value::Object(
                map.into_iter()
                    .map(|(key, node)| (key, node.into_value()))
                    .collect(),
            ),
            Node::List(items) => Value::Array(items.into_values().map(Node::into_value).collect()),
        }
    }
}

/// Recursively inserts in the tree, creating lists and objects from the keys
fn insert_into_tree(property_key: &str, node: &mut Node, keys: &[&str], value: &str) {
    let Some((&key, rest)) = keys.split_first() else {
        return;
    };

    let Some(&next_key) = rest.first() else {
        let replaced = match node {
            Node::List(items) => {
                if let Ok(index) = key.parse::<usize>() {
                    items.insert(index, Node::Leaf(value.to_string()))
                } else {
                    warn_conflict(property_key, key);
                    None
                }
            }
            Node::Object(map) => map.insert(key.to_string(), Node::Leaf(value.to_string())),
            Node::Leaf(_) => {
                warn_conflict(property_key, key);
                None
            }
        };
        if matches!(replaced, Some(Node::Object(_) | Node::List(_))) {
            warn!(
                "Key '{property_key}' overrides the sub-keys '{property_key}.*' in the template objects (conflict between 'x=...' and 'x.y=...'). They are still available through get_config"
            );
        }
        return;
    };

    let child = match node {
        Node::Object(map) => map
            .entry(key.to_string())
            .or_insert_with(|| Node::container_for(next_key)),
        Node::List(items) => {
            if let Ok(index) = key.parse::<usize>() {
                items
                    .entry(index)
                    .or_insert_with(|| Node::container_for(next_key))
            } else {
                warn_conflict(property_key, key);
                return;
            }
        }
        Node::Leaf(_) => {
            warn_conflict(property_key, key);
            return;
        }
    };

    insert_into_tree(property_key, child, rest, value);
}

/// Template context built from the flat configuration keys
pub(crate) fn to_tree(config: &HashMap<String, String>) -> Value {
    let mut root = Node::Object(BTreeMap::new());

    for (property_key, value) in config {
        let normalized_key = normalize_key(property_key);
        let keys: Vec<&str> = normalized_key.split('.').collect();
        insert_into_tree(property_key, &mut root, &keys, value);
    }

    root.into_value()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::to_tree;

    #[test]
    fn easy_test() {
        let map_config: HashMap<String, String> = HashMap::from([
            ("server.uri[1]".to_string(), "s1".to_string()),
            ("server.uri[2]".to_string(), "s2".to_string()),
            ("server.uri[3]".to_string(), "s3".to_string()),
            ("server.uri[9]".to_string(), "s4".to_string()),
            ("server.name.9.bob".to_string(), "sponge".to_string()),
        ]);

        assert_eq!(
            serde_json::to_string(&to_tree(&map_config)).unwrap(),
            "{\"server\":{\"name\":[{\"bob\":\"sponge\"}],\"uri\":[\"s1\",\"s2\",\"s3\",\"s4\"]}}"
                .to_string()
        );
    }

    #[test]
    /// `server.name.9.bob` and `server.name[9].bob` are the same key once
    /// normalized: one of them wins (`HashMap` iteration order)
    fn same_key_written_two_ways() {
        let map_config: HashMap<String, String> = HashMap::from([
            ("server.name.9.bob".to_string(), "sponge".to_string()),
            ("server.name[9].bob".to_string(), "arf".to_string()),
        ]);

        let result = serde_json::to_string(&to_tree(&map_config)).unwrap();
        assert!(
            result == "{\"server\":{\"name\":[{\"bob\":\"sponge\"}]}}"
                || result == "{\"server\":{\"name\":[{\"bob\":\"arf\"}]}}"
        );
    }

    #[test]
    fn get_scalar_with_empty_path() {
        let map_config: HashMap<String, String> = HashMap::from([
            ("server.uri[0].name".to_string(), "s1".to_string()),
            ("server.uri[0].password".to_string(), "s2".to_string()),
            ("server.uri[1].hey".to_string(), "s3".to_string()),
            ("server.uri[1].ho".to_string(), "s4".to_string()),
        ]);

        let a = to_tree(&map_config);

        assert_eq!(serde_json::to_string(&a).unwrap(),
                   "{\"server\":{\"uri\":[{\"name\":\"s1\",\"password\":\"s2\"},{\"hey\":\"s3\",\"ho\":\"s4\"}]}}".to_string()
        );
    }

    #[test]
    fn test_k8s_vars() {
        let map_config: HashMap<String, String> = HashMap::from([
            ("server.uri.0.name".to_string(), "s1".to_string()),
            ("server.uri.0.password".to_string(), "s2".to_string()),
            ("server.uri.1.hey".to_string(), "s3".to_string()),
            ("server.uri.1.ho".to_string(), "s4".to_string()),
        ]);

        let a = to_tree(&map_config);

        assert_eq!(serde_json::to_string(&a).unwrap(),
                   "{\"server\":{\"uri\":[{\"name\":\"s1\",\"password\":\"s2\"},{\"hey\":\"s3\",\"ho\":\"s4\"}]}}".to_string()
        );
    }

    #[test]
    fn test_12_list_vars() {
        let map_config: HashMap<String, String> = HashMap::from([
            ("server.0.name".to_string(), "s0".to_string()),
            ("server.1.name".to_string(), "s1".to_string()),
            ("server.9.name".to_string(), "s9".to_string()),
            ("server.10.name".to_string(), "s10".to_string()),
            ("server.11.name".to_string(), "s11".to_string()),
            ("server.12.name".to_string(), "s12".to_string()),
            ("server.2.name".to_string(), "s2".to_string()),
            ("server.3.name".to_string(), "s3".to_string()),
            ("server.4.name".to_string(), "s4".to_string()),
            ("server.6.name".to_string(), "s6".to_string()),
            ("server.7.name".to_string(), "s7".to_string()),
            ("server.8.name".to_string(), "s8".to_string()),
        ]);

        let a = to_tree(&map_config);

        assert_eq!(
            serde_json::to_string(&a).unwrap(),
            "{\"server\":[{\"name\":\"s0\"},{\"name\":\"s1\"},{\"name\":\"s2\"},{\"name\":\"s3\"},\
                   {\"name\":\"s4\"},{\"name\":\"s6\"},{\"name\":\"s7\"},{\"name\":\"s8\"},\
                   {\"name\":\"s9\"},{\"name\":\"s10\"},{\"name\":\"s11\"},{\"name\":\"s12\"}]}"
                .to_string()
        );
    }

    #[test]
    fn test_full() {
        let map_config: HashMap<String, String> = HashMap::from([
            ("server.0.name".to_string(), "s0".to_string()),
            ("server.1.name".to_string(), "s1".to_string()),
            ("server.2.name".to_string(), "s2".to_string()),
            ("server.0.extra.0.url".to_string(), "serv00".to_string()),
            ("server.0.extra.2.url".to_string(), "serv02".to_string()),
            ("server.1.extra.0.url".to_string(), "serv1".to_string()),
            ("client.0.id".to_string(), "c0".to_string()),
            ("client.1.id".to_string(), "c1".to_string()),
            ("client".to_string(), "toto".to_string()),
        ]);

        let a = to_tree(&map_config);

        assert_eq!(serde_json::to_string(&a).unwrap(),
                   "{\"client\":\"toto\",\"server\":[{\"extra\":[{\"url\":\"serv00\"},{\"url\":\"serv02\"}],\"name\":\"s0\"},{\"extra\":[{\"url\":\"serv1\"}],\"name\":\"s1\"},{\"name\":\"s2\"}]}".to_string()
        );
    }

    #[test]
    fn test_full_ko() {
        let map_config: HashMap<String, String> = HashMap::from([
            ("server.0.name".to_string(), "s0".to_string()),
            ("server.0.name.1.url".to_string(), "s1".to_string()),
        ]);

        let a = to_tree(&map_config);

        assert_eq!(
            serde_json::to_string(&a).unwrap(),
            "{\"server\":[{\"name\":\"s0\"}]}".to_string()
        );
    }

    #[test]
    /// Whatever the `HashMap` iteration order, the simple value wins
    fn conflict_between_value_and_sub_key() {
        let map_config: HashMap<String, String> = HashMap::from([
            ("x".to_string(), "1".to_string()),
            ("x.y".to_string(), "2".to_string()),
        ]);

        assert_eq!(
            serde_json::to_string(&to_tree(&map_config)).unwrap(),
            "{\"x\":\"1\"}".to_string()
        );
    }

    #[test]
    fn large_index_without_allocation() {
        let map_config: HashMap<String, String> = HashMap::from([
            ("id.99999999999999".to_string(), "x".to_string()),
            ("port.65535".to_string(), "p".to_string()),
        ]);
        assert_eq!(
            serde_json::to_string(&to_tree(&map_config)).unwrap(),
            "{\"id\":[\"x\"],\"port\":[\"p\"]}"
        );
    }

    #[test]
    fn index_too_large_for_usize_becomes_an_object_key() {
        let map_config: HashMap<String, String> =
            HashMap::from([("id.99999999999999999999999".to_string(), "x".to_string())]);
        assert_eq!(
            serde_json::to_string(&to_tree(&map_config)).unwrap(),
            "{\"id\":{\"99999999999999999999999\":\"x\"}}"
        );
    }

    #[test]
    /// The holes are removed, the items keep the order of their indexes
    fn list_with_holes_compacted_in_index_order() {
        let map_config: HashMap<String, String> = HashMap::from([
            ("err.codes.500".to_string(), "Error".to_string()),
            ("err.codes.404".to_string(), "NotFound".to_string()),
            ("err.codes.4000000000".to_string(), "Far".to_string()),
        ]);
        assert_eq!(
            serde_json::to_string(&to_tree(&map_config)).unwrap(),
            "{\"err\":{\"codes\":[\"NotFound\",\"Error\",\"Far\"]}}"
        );
    }
}
