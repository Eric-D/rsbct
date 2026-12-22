//! `flatten` function: nested objects as `{ "a.b.c": value }`

use std::fmt::Write;

use serde_json::{Map, Value};
use tera::{Function, Kwargs, State, TeraResult};

use crate::template::context::TemplateConfig;

/// Function `flatten(key="a.b", suffix="", keep_null=false)`, on the whole
/// configuration or on `source` / `value`
pub(crate) struct FlattenFunction {
    pub(crate) config: TemplateConfig,
}

impl Function<TeraResult<tera::Value>> for FlattenFunction {
    fn call(&self, kwargs: Kwargs, _: &State) -> TeraResult<tera::Value> {
        let source = match kwargs.get::<tera::Value>("source")? {
            Some(v) => Some(v),
            None => kwargs.get::<tera::Value>("value")?,
        };
        let given = source
            .map(|v| serde_json::to_value(&v))
            .transpose()
            .map_err(tera::Error::message)?;
        let source = given.as_ref().unwrap_or(self.config.tree());
        let key = kwargs.get::<String>("key")?;
        let suffix = kwargs.get::<String>("suffix")?.unwrap_or_default();
        let keep_null = kwargs.get::<bool>("keep_null")?.unwrap_or(false);

        let result = flatten(source, key.as_deref(), &suffix, keep_null);
        Ok(tera::Value::from_serializable(&result))
    }

    fn is_safe(&self) -> bool {
        true
    }
}

/// Flattens `source` (or its sub-object `key`, dotted path) into
/// `{ "flat.path": value }`. Key not found: empty object.
fn flatten(source: &Value, key: Option<&str>, suffix: &str, keep_null: bool) -> Value {
    let mut value = source;
    if let Some(k) = key {
        for part in k.split('.') {
            match value {
                Value::Object(map) => match map.get(part) {
                    Some(v) => value = v,
                    None => return Value::Object(Map::new()),
                },
                _ => return Value::Object(Map::new()),
            }
        }
    }

    let mut result = Map::new();
    let mut path_buffer = String::with_capacity(64);
    flatten_recursive(value, &mut path_buffer, suffix, &mut result, keep_null);
    Value::Object(result)
}

fn flatten_recursive(
    current: &Value,
    path: &mut String,
    suffix: &str,
    result: &mut Map<String, Value>,
    keep_null: bool,
) {
    let original_len = path.len();
    match current {
        Value::Null if !keep_null => {}
        Value::Object(map) => {
            for (key, val) in map {
                if !path.is_empty() {
                    path.push('.');
                }
                path.push_str(key);
                flatten_recursive(val, path, suffix, result, keep_null);
                path.truncate(original_len);
            }
        }
        Value::Array(arr) => {
            for (i, val) in arr.iter().enumerate() {
                // Writing into a String cannot fail
                let _ = write!(path, "[{i}]");
                flatten_recursive(val, path, suffix, result, keep_null);
                path.truncate(original_len);
            }
        }
        _ => {
            let key = path.strip_suffix(suffix).unwrap_or(path);
            result.insert(key.to_string(), current.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::flatten;
    use serde_json::json;

    #[test]
    fn whole_object_or_sub_object() {
        let source = json!({"s": {"a": {"b": "x", "c": 2}}, "l": ["y", {"d": "z"}]});
        let flat = |key| flatten(&source, key, "", false);
        assert_eq!(
            flat(None),
            json!({"s.a.b": "x", "s.a.c": 2, "l[0]": "y", "l[1].d": "z"})
        );
        assert_eq!(flat(Some("s")), json!({"a.b": "x", "a.c": 2}));
        assert_eq!(flat(Some("s.a")), json!({"b": "x", "c": 2}));
        assert_eq!(flat(Some("s.missing")), json!({}));
        assert_eq!(flat(Some("s.a.b.c")), json!({}));
    }

    #[test]
    fn suffix_removed_from_the_keys() {
        let source = json!({"api_url": "a", "db": {"main_url": "b", "name": "c"}});
        assert_eq!(
            flatten(&source, None, "_url", false),
            json!({"api": "a", "db.main": "b", "db.name": "c"})
        );
    }

    #[test]
    fn null_ignored_unless_keep_null() {
        let source = json!({"a": null, "b": "value"});
        assert_eq!(flatten(&source, None, "", false), json!({"b": "value"}));
        assert_eq!(
            flatten(&source, None, "", true),
            json!({"a": null, "b": "value"})
        );
    }
}
