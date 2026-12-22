//! Flat configuration keys (`a.b.0.c`) turned into the nested objects and
//! lists of the template context

use std::collections::{BTreeMap, BTreeSet};

use log::warn;
use serde_json::Value;

use crate::config::Values;

/// Tree built from the flat keys, before the conversion to JSON
enum Node {
    Leaf(String),
    Branch(BTreeMap<String, Node>),
}

impl Node {
    /// A branch whose keys are all indexes is a list, sorted by index and
    /// without its holes (`a.3=x` gives `a[0] = x`): no allocation depends on
    /// the value of an index. Any other branch is an object.
    fn into_value(self) -> Value {
        let children = match self {
            Node::Leaf(value) => return Value::String(value),
            Node::Branch(children) => children,
        };
        let indexes: Option<Vec<usize>> = children.keys().map(|k| k.parse().ok()).collect();
        match indexes {
            Some(indexes) => {
                let mut items: Vec<(usize, Node)> =
                    indexes.into_iter().zip(children.into_values()).collect();
                items.sort_by_key(|(index, _)| *index);
                items.into_iter().map(|(_, n)| n.into_value()).collect()
            }
            None => object(children),
        }
    }
}

fn object(children: BTreeMap<String, Node>) -> Value {
    let entries = children.into_iter().map(|(k, n)| (k, n.into_value()));
    Value::Object(entries.collect())
}

/// Branch at `path`, created if needed. `None` when one of the keys of the
/// path already is a simple value.
fn branch<'a>(
    root: &'a mut BTreeMap<String, Node>,
    path: &[&str],
) -> Option<&'a mut BTreeMap<String, Node>> {
    path.iter().try_fold(root, |children, key| {
        let child = children
            .entry((*key).to_string())
            .or_insert_with(|| Node::Branch(BTreeMap::new()));
        match child {
            Node::Branch(children) => Some(children),
            Node::Leaf(_) => None,
        }
    })
}

/// Template context built from the flat configuration keys
pub(crate) fn to_tree(config: &Values, empty_lists: &BTreeSet<String>) -> Value {
    let mut root = BTreeMap::new();

    // Sorted keys: `x` comes before `x.y`, the simple value always wins
    for (property_key, value) in config {
        let keys: Vec<&str> = property_key.split('.').collect();
        let (last, parents) = keys.split_last().unwrap_or((&"", &[]));
        if let Some(parent) = branch(&mut root, parents) {
            parent.insert((*last).to_string(), Node::Leaf(value.clone()));
        } else {
            warn!(
                "Key '{property_key}' is left out of the template objects: one of its parents is a simple value (conflict between 'x=...' and 'x.y=...'). It is still available through get_config"
            );
        }
    }
    for list in empty_lists {
        // Without effect if the list has items or is a simple value
        let keys: Vec<&str> = list.split('.').collect();
        branch(&mut root, &keys);
    }

    object(root)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::{Value, json};

    use crate::test_util::values;

    fn tree(pairs: &[(&str, &str)]) -> Value {
        super::to_tree(&values(pairs), &BTreeSet::new())
    }

    #[test]
    fn nested_objects_and_lists() {
        assert_eq!(
            tree(&[
                ("server.0.name", "s0"),
                ("server.1.name", "s1"),
                ("server.0.extra.0.url", "u0"),
                ("server.0.extra.2.url", "u2"),
                ("client.id", "c"),
                ("42", "number"),
            ]),
            json!({
                "42": "number",
                "client": {"id": "c"},
                "server": [
                    {"extra": [{"url": "u0"}, {"url": "u2"}], "name": "s0"},
                    {"name": "s1"},
                ],
            })
        );
    }

    #[test]
    fn list_with_holes_compacted_in_index_order() {
        assert_eq!(
            tree(&[
                ("codes.500", "Error"),
                ("codes.404", "NotFound"),
                ("codes.4000000000", "Far"),
                ("l.10", "k"),
                ("l.9", "j"),
            ]),
            json!({"codes": ["NotFound", "Error", "Far"], "l": ["j", "k"]})
        );
    }

    #[test]
    fn indexes_mixed_with_names_give_an_object() {
        assert_eq!(
            tree(&[("x.0", "a"), ("x.foo", "b")]),
            json!({"x": {"0": "a", "foo": "b"}})
        );
    }

    #[test]
    fn simple_value_wins_over_its_sub_keys() {
        assert_eq!(
            tree(&[("x", "1"), ("x-z", "3"), ("x.y", "2"), ("x.y.z", "2")]),
            json!({"x": "1", "x-z": "3"})
        );
    }

    #[test]
    fn large_index_without_allocation() {
        assert_eq!(
            tree(&[("id.99999999999999", "x"), ("port.65535", "p")]),
            json!({"id": ["x"], "port": ["p"]})
        );
        // Too large for an index: a key
        assert_eq!(
            tree(&[("id.99999999999999999999999", "x")]),
            json!({"id": {"99999999999999999999999": "x"}})
        );
    }

    #[test]
    fn empty_lists() {
        let empty_lists = ["a.none", "a.items", "text"].map(String::from).into();
        assert_eq!(
            super::to_tree(&values(&[("a.items.0", "x"), ("text", "t")]), &empty_lists),
            json!({"a": {"items": ["x"], "none": []}, "text": "t"})
        );
    }
}
