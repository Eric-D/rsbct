//! `flatten` function: nested objects as `{ "a.b.c": value }`

use serde_json::{Map, Value};
use tera::{Function, Kwargs, State, TeraResult};

/// Function `flatten(key="a.b", suffix="", keep_null=false)`, on the whole
/// configuration or on `source` / `value`
pub(crate) struct FlattenFunction {
    pub(crate) source: Value,
}

impl Function<TeraResult<tera::Value>> for FlattenFunction {
    fn call(&self, kwargs: Kwargs, _: &State) -> TeraResult<tera::Value> {
        let source = match kwargs.get::<tera::Value>("source")? {
            Some(v) => Some(v),
            None => kwargs.get::<tera::Value>("value")?,
        };
        let source = match source {
            Some(v) => serde_json::to_value(&v).map_err(tera::Error::message)?,
            None => self.source.clone(),
        };
        let key = kwargs.get::<String>("key")?;
        let suffix = kwargs.get::<String>("suffix")?.unwrap_or_default();
        let keep_null = kwargs.get::<bool>("keep_null")?.unwrap_or(false);

        let result = flatten(&source, key.as_deref(), &suffix, keep_null);
        Ok(tera::Value::from_serializable(&result))
    }

    fn is_safe(&self) -> bool {
        true
    }
}

/// Flattens `source` (or its sub-object `key`, dotted path) into
/// `{ "flat.path": value }`. Key not found: empty object.
pub(crate) fn flatten(source: &Value, key: Option<&str>, suffix: &str, keep_null: bool) -> Value {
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
        Value::Null => {
            if keep_null {
                let final_key = if !suffix.is_empty() && path.ends_with(suffix) {
                    &path[..path.len() - suffix.len()]
                } else {
                    path.as_str()
                };
                result.insert(final_key.to_string(), current.clone());
            }
        }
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
                path.push('[');
                path.push_str(&i.to_string());
                path.push(']');
                flatten_recursive(val, path, suffix, result, keep_null);
                path.truncate(original_len);
            }
        }
        _ => {
            let final_key = if !suffix.is_empty() && path.ends_with(suffix) {
                &path[..path.len() - suffix.len()]
            } else {
                path.as_str()
            };
            result.insert(final_key.to_string(), current.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;

    /// Reads the arguments as `FlattenFunction::call` does
    fn call_flatten(f: &FlattenFunction, args: &HashMap<String, Value>) -> Value {
        let source = args
            .get("source")
            .or_else(|| args.get("value"))
            .unwrap_or(&f.source);
        flatten(
            source,
            args.get("key").and_then(|v| v.as_str()),
            args.get("suffix").and_then(|v| v.as_str()).unwrap_or(""),
            args.get("keep_null")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
        )
    }

    #[test]
    fn test_flatten_basic() {
        let input = json!({
            "a": {
                "b": "value1",
                "c": 2
            }
        });
        let f = FlattenFunction { source: input };
        let args = HashMap::new();

        let result = call_flatten(&f, &args);
        assert_eq!(
            result,
            json!({
                "a.b": "value1",
                "a.c": 2
            })
        );
    }

    #[test]
    fn test_flatten_direct_object() {
        let input = json!({
            "b": "value1",
            "c": 2
        });
        let f = FlattenFunction { source: input };
        let args = HashMap::new();

        let result = call_flatten(&f, &args);
        assert_eq!(
            result,
            json!({
                "b": "value1",
                "c": 2
            })
        );
    }

    #[test]
    fn test_flatten_with_key() {
        let input = json!({
            "a": {
                "b": "value1",
                "c": 2
            }
        });
        let f = FlattenFunction { source: input };
        let mut args = HashMap::new();
        args.insert("key".to_string(), json!("a"));

        let result = call_flatten(&f, &args);
        assert_eq!(
            result,
            json!({
                "b": "value1",
                "c": 2
            })
        );
    }

    #[test]
    fn test_flatten_with_key_dot() {
        let input = json!({
            "s": {
                "a": {
                    "b": "value1",
                    "c": 2
                }
            }
        });
        let f = FlattenFunction { source: input };
        let mut args = HashMap::new();
        args.insert("key".to_string(), json!("s.a"));

        let result = call_flatten(&f, &args);
        assert_eq!(
            result,
            json!({
                "b": "value1",
                "c": 2
            })
        );
    }

    #[test]
    fn test_flatten_with_key_double_dot() {
        let input = json!({
            "s": {
                "d" : {
                    "a": {
                        "b": "value1",
                        "c": 2
                    }
                }
            }
        });
        let f = FlattenFunction { source: input };
        let mut args = HashMap::new();
        args.insert("key".to_string(), json!("s.d"));

        let result = call_flatten(&f, &args);
        assert_eq!(
            result,
            json!({
                "a.b": "value1",
                "a.c": 2
            })
        );
    }

    #[test]
    fn test_flatten_with_array() {
        let input = json!({
            "servers": ["s1", "s2"]
        });
        let f = FlattenFunction { source: input };
        let args = HashMap::new();

        let result = call_flatten(&f, &args);
        assert_eq!(
            result,
            json!({
                "servers[0]": "s1",
                "servers[1]": "s2"
            })
        );
    }

    #[test]
    fn test_flatten_filter_null_by_default() {
        let input = json!({
            "a": null,
            "b": "value"
        });
        let f = FlattenFunction { source: input };
        let args = HashMap::new();

        let result = call_flatten(&f, &args);
        assert_eq!(
            result,
            json!({
                "b": "value"
            })
        );
    }

    #[test]
    fn test_flatten_keep_null() {
        let input = json!({
            "a": null,
            "b": "value"
        });
        let f = FlattenFunction { source: input };
        let mut args = HashMap::new();
        args.insert("keep_null".to_string(), json!(true));

        let result = call_flatten(&f, &args);
        assert_eq!(
            result,
            json!({
                "a": null,
                "b": "value"
            })
        );
    }
}
