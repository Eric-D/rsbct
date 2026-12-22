//! Resolution of the `${key}` / `${key:default}` placeholders in the
//! configuration values, as in Spring: nested defaults (`${a:${b}-x}`),
//! nested keys (`${db.${env}.url}`), several placeholders per value, `\${` for a literal `${`.
//!
//! A missing key without default or a circular reference does not fail the
//! resolution: the key is marked unresolved, and the error is only raised
//! when a template uses its value.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

use super::{Merged, Values, canonical_key};

/// Part of a value: text or placeholder
#[derive(Debug, Clone, PartialEq)]
enum Segment {
    Text(String),
    Placeholder {
        /// May contain placeholders (`${db.${env}.url}`)
        key: Vec<Segment>,
        default: Option<Vec<Segment>>,
    },
}

/// Why a key could not be resolved
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Unresolved {
    /// `${key}` without default value, and the key does not exist
    Missing(String),
    /// Circular reference, e.g. `[a, b, a]`
    Cycle(Vec<String>),
}

impl fmt::Display for Unresolved {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unresolved::Missing(key) => write!(
                f,
                "${{{key}}} does not exist and has no default value (write ${{{key}:default}})"
            ),
            Unresolved::Cycle(keys) => {
                write!(f, "circular reference {}", keys.join(" -> "))
            }
        }
    }
}

/// Result of the resolution: the resolved values and the keys in error
#[derive(Debug, Default)]
pub(crate) struct Resolved {
    pub(crate) values: Values,
    pub(crate) unresolved: BTreeMap<String, Unresolved>,
    pub(crate) empty_lists: BTreeSet<String>,
}

/// Splits a value into text and placeholders. A `${` without closing `}`
/// stays text, `\${` gives a literal `${`.
fn parse(value: &str) -> Vec<Segment> {
    let mut segments = Vec::new();
    let mut text = String::new();
    let mut rest = value;

    while let Some(position) = rest.find("${") {
        // `\${`: escaped placeholder
        if rest[..position].ends_with('\\') {
            text.push_str(&rest[..position - 1]);
            text.push_str("${");
            rest = &rest[position + 2..];
            continue;
        }
        text.push_str(&rest[..position]);
        let body_start = position + 2;
        if let Some(length) = find_at_top_level(&rest[body_start..], '}') {
            if !text.is_empty() {
                segments.push(Segment::Text(std::mem::take(&mut text)));
            }
            let body = &rest[body_start..body_start + length];
            let (key, default) = match find_at_top_level(body, ':') {
                Some(colon) => (&body[..colon], Some(&body[colon + 1..])),
                None => (body, None),
            };
            segments.push(Segment::Placeholder {
                key: parse(key),
                default: default.map(parse),
            });
            rest = &rest[body_start + length + 1..];
        } else {
            // No closing `}`: the rest is text
            text.push_str(&rest[position..]);
            rest = "";
        }
    }
    text.push_str(rest);
    if !text.is_empty() {
        segments.push(Segment::Text(text));
    }
    segments
}

/// Position of the first `wanted` character outside nested braces: end of a
/// placeholder (`${a:${b}}`, `${a:{x}}`) or start of its default value
/// (`${a.${b:c}.d:default}`)
fn find_at_top_level(text: &str, wanted: char) -> Option<usize> {
    let mut depth = 0usize;
    for (index, c) in text.char_indices() {
        match c {
            _ if c == wanted && depth == 0 => return Some(index),
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    None
}

struct Resolver<'a> {
    raw: &'a Values,
    literal: &'a BTreeSet<String>,
    done: HashMap<String, Result<String, Unresolved>>,
    stack: Vec<String>,
}

impl Resolver<'_> {
    /// `None` when the key does not exist
    fn resolve_key(&mut self, key: &str) -> Option<Result<String, Unresolved>> {
        if let Some(result) = self.done.get(key) {
            return Some(result.clone());
        }
        let raw = self.raw.get(key)?;
        if self.literal.contains(key) {
            return Some(Ok(raw.clone()));
        }
        if let Some(start) = self.stack.iter().position(|k| k == key) {
            let mut cycle = self.stack[start..].to_vec();
            cycle.push(key.to_string());
            return Some(Err(Unresolved::Cycle(cycle)));
        }

        self.stack.push(key.to_string());
        let result = self.render(&parse(raw));
        self.stack.pop();
        self.done.insert(key.to_string(), result.clone());
        Some(result)
    }

    fn render(&mut self, segments: &[Segment]) -> Result<String, Unresolved> {
        let mut output = String::new();
        for segment in segments {
            match segment {
                Segment::Text(text) => output.push_str(text),
                Segment::Placeholder { key, default } => {
                    let key = self.render(key)?;
                    match (self.resolve_key(&canonical_key(&key)), default) {
                        (Some(value), _) => output.push_str(&value?),
                        (None, Some(default)) => output.push_str(&self.render(default)?),
                        (None, None) => return Err(Unresolved::Missing(key)),
                    }
                }
            }
        }
        Ok(output)
    }
}

/// Resolves every key. The literal keys (environment variables) keep their
/// value as is but can still be referenced by the other keys.
pub(crate) fn resolve(merged: Merged) -> Resolved {
    let mut resolver = Resolver {
        raw: &merged.values,
        literal: &merged.literal_keys,
        done: HashMap::new(),
        stack: Vec::new(),
    };
    let mut resolved = Resolved::default();
    // Sorted keys: a cycle is always shown from the same key
    for key in merged.values.keys() {
        match resolver.resolve_key(key) {
            Some(Ok(value)) => {
                resolved.values.insert(key.clone(), value);
            }
            Some(Err(reason)) => {
                resolved.unresolved.insert(key.clone(), reason);
            }
            None => {}
        }
    }
    resolved.empty_lists = merged.empty_lists;
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::values;

    fn run(pairs: &[(&str, &str)]) -> Resolved {
        resolve(Merged {
            values: values(pairs),
            ..Merged::default()
        })
    }

    fn value(resolved: &Resolved, key: &str) -> String {
        resolved.values.get(key).cloned().unwrap()
    }

    #[test]
    fn simple_and_chained_references() {
        let r = run(&[("a", "${b}"), ("b", "${c}-b"), ("c", "c")]);
        assert_eq!(value(&r, "a"), "c-b");
        assert!(r.unresolved.is_empty());
    }

    #[test]
    fn many_placeholders_per_value_without_limit() {
        let mut raw: Values = (0..150)
            .map(|i| (format!("k{i}"), format!("{i}")))
            .collect();
        let all: Vec<String> = (0..150).map(|i| format!("${{k{i}}}")).collect();
        raw.insert("all".to_string(), all.concat());
        let r = resolve(Merged {
            values: raw,
            ..Merged::default()
        });
        let expected: String = (0..150).map(|i| i.to_string()).collect();
        assert_eq!(r.values["all"], expected);
    }

    #[test]
    fn nested_default_values() {
        let r = run(&[
            ("b", "B"),
            ("simple", "${missing:default}"),
            ("empty", "${missing:}"),
            ("nested", "${missing:${b}-suffix}"),
            ("double", "${x:${y:${b}}}"),
            ("braces", "${missing:{json}}"),
            ("colons", "${missing:http://h:80}"),
        ]);
        assert_eq!(value(&r, "simple"), "default");
        assert_eq!(value(&r, "empty"), "");
        assert_eq!(value(&r, "nested"), "B-suffix");
        assert_eq!(value(&r, "double"), "B");
        assert_eq!(value(&r, "braces"), "{json}");
        assert_eq!(value(&r, "colons"), "http://h:80");
    }

    #[test]
    fn placeholders_in_the_key() {
        let r = run(&[
            ("env", "prod"),
            ("db.prod.url", "P"),
            ("db.dev.url", "D"),
            ("hosts.0.name", "h0"),
            ("key", "${db.${env}.url}"),
            ("default_in_key", "${db.${missing:dev}.url}"),
            ("both", "${db.${missing:other}.url:${env}!}"),
            ("index", "${hosts[0].name}"),
            ("error", "${db.${missing}.url:x}"),
        ]);
        assert_eq!(value(&r, "key"), "P");
        assert_eq!(value(&r, "default_in_key"), "D");
        assert_eq!(value(&r, "both"), "prod!");
        assert_eq!(value(&r, "index"), "h0");
        assert_eq!(
            r.unresolved["error"],
            Unresolved::Missing("missing".to_string())
        );
    }

    #[test]
    fn escape_and_unclosed_placeholder() {
        let r = run(&[("b", "B"), ("e", r"\${b} is ${b}"), ("n", "${unclosed")]);
        assert_eq!(value(&r, "e"), "${b} is B");
        assert_eq!(value(&r, "n"), "${unclosed");
    }

    #[test]
    fn missing_key_without_default() {
        let r = run(&[("empty", "x${missing}"), ("via", "${empty}")]);
        assert_eq!(
            r.unresolved["empty"],
            Unresolved::Missing("missing".to_string())
        );
        // A key referencing a key in error is in error
        assert_eq!(
            r.unresolved["via"],
            Unresolved::Missing("missing".to_string())
        );
        assert!(
            r.unresolved["empty"]
                .to_string()
                .contains("${missing} does not exist")
        );
    }

    #[test]
    fn circular_reference() {
        let r = run(&[
            ("a", "${b}"),
            ("b", "${a}"),
            ("auto", "x${auto}"),
            ("ok", "ok"),
        ]);
        assert_eq!(
            r.unresolved["b"].to_string(),
            "circular reference a -> b -> a"
        );
        assert_eq!(
            r.unresolved["auto"].to_string(),
            "circular reference auto -> auto"
        );
        assert_eq!(value(&r, "ok"), "ok");
    }

    #[test]
    fn literal_values_not_resolved_but_referenceable() {
        let raw = values(&[
            ("PS1", "${debian_chroot:+($debian_chroot)}"),
            ("HOME", "/home/x"),
            ("dir", "${HOME}/app"),
        ]);
        let r = resolve(Merged {
            values: raw,
            literal_keys: ["PS1".to_string(), "HOME".to_string()].into(),
            ..Merged::default()
        });
        assert_eq!(r.values["PS1"], "${debian_chroot:+($debian_chroot)}");
        assert_eq!(r.values["dir"], "/home/x/app");
        assert!(r.unresolved.is_empty());
    }
}
