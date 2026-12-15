//! Pure Rust YAML parser for the `application*.yml` / `.yaml` files

use std::fs;
use std::path::Path;

use log::debug;
use yaml_rust2::{Yaml, YamlLoader};

use super::FileParser;
use crate::error::ConfigError;

/// Key restricting a YAML document to some profiles
const ON_PROFILE_KEY: &str = "spring.config.activate.on-profile";

/// A file may contain several documents separated by `---`: they are applied
/// in order (the last one wins) and a document with
/// `spring.config.activate.on-profile` is only applied when one of its
/// profiles is active.
pub(crate) struct YamlParser {
    active_profiles: Vec<String>,
}

impl YamlParser {
    pub(crate) fn new(active_profiles: Vec<String>) -> Self {
        YamlParser { active_profiles }
    }
}

impl FileParser for YamlParser {
    fn parse_file(&self, file: &Path) -> Result<Vec<(String, String)>, ConfigError> {
        let content = fs::read_to_string(file).map_err(|source| ConfigError::Read {
            path: file.to_path_buf(),
            source,
        })?;
        parse_documents(&content, &self.active_profiles).map_err(|e| e.at(file))
    }

    /// The two extensions accepted by Spring Boot, read in this order
    fn extensions(&self) -> &'static [&'static str] {
        &["yml", "yaml"]
    }
}

/// Parsing error, before the file path is attached
enum ParseError {
    Syntax(yaml_rust2::ScanError),
    Profile { expression: String, reason: String },
}

impl ParseError {
    fn at(self, file: &Path) -> ConfigError {
        let path = file.to_path_buf();
        match self {
            ParseError::Syntax(source) => ConfigError::Yaml { path, source },
            ParseError::Profile { expression, reason } => ConfigError::ProfileExpression {
                path,
                expression,
                reason,
            },
        }
    }
}

fn parse_documents(
    content: &str,
    active_profiles: &[String],
) -> Result<Vec<(String, String)>, ParseError> {
    let documents = YamlLoader::load_from_str(content).map_err(ParseError::Syntax)?;
    let mut values = Vec::new();

    for (index, document) in documents.iter().enumerate() {
        let mut paths = Vec::new();
        extract_paths(document, "", &mut paths);

        let on_profile: Vec<&str> = paths
            .iter()
            .filter(|(key, _)| {
                key == ON_PROFILE_KEY
                    || key
                        .strip_prefix(ON_PROFILE_KEY)
                        .is_some_and(|rest| rest.starts_with('.'))
            })
            .map(|(_, value)| value.as_str())
            .collect();

        if !on_profile.is_empty() && !profiles_match(&on_profile, active_profiles)? {
            debug!(
                "YAML document {} skipped: on-profile {} inactive",
                index + 1,
                on_profile.join(", ")
            );
            continue;
        }
        values.extend(paths);
    }
    Ok(values)
}

/// True when one of the expressions is true (YAML list or `a, b` value)
fn profiles_match(expressions: &[&str], active: &[String]) -> Result<bool, ParseError> {
    for expression in expressions.iter().flat_map(|e| e.split(',')) {
        let matches = ProfileExpression::new(expression, active)
            .evaluate()
            .map_err(|reason| ParseError::Profile {
                expression: expression.trim().to_string(),
                reason,
            })?;
        if matches {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Spring profile expression: `prod`, `!dev`, `prod & cloud`,
/// `prod | staging`, parentheses.
struct ProfileExpression<'a> {
    tokens: Vec<&'a str>,
    position: usize,
    active: &'a [String],
}

impl<'a> ProfileExpression<'a> {
    fn new(expression: &'a str, active: &'a [String]) -> Self {
        let mut tokens = Vec::new();
        let mut start = None;
        for (i, c) in expression.char_indices() {
            let is_operator = matches!(c, '(' | ')' | '!' | '&' | '|');
            if is_operator || c.is_whitespace() {
                if let Some(s) = start.take() {
                    tokens.push(&expression[s..i]);
                }
                if is_operator {
                    tokens.push(&expression[i..=i]);
                }
            } else if start.is_none() {
                start = Some(i);
            }
        }
        if let Some(s) = start {
            tokens.push(&expression[s..]);
        }
        ProfileExpression {
            tokens,
            position: 0,
            active,
        }
    }

    fn evaluate(mut self) -> Result<bool, String> {
        if self.tokens.is_empty() {
            return Err("empty expression".to_string());
        }
        let result = self.or()?;
        match self.tokens.get(self.position) {
            None => Ok(result),
            Some(token) => Err(format!("unexpected '{token}'")),
        }
    }

    fn next_is(&self, token: &str) -> bool {
        self.tokens.get(self.position) == Some(&token)
    }

    fn or(&mut self) -> Result<bool, String> {
        let mut result = self.and()?;
        while self.next_is("|") {
            self.position += 1;
            result |= self.and()?;
        }
        Ok(result)
    }

    fn and(&mut self) -> Result<bool, String> {
        let mut result = self.not()?;
        while self.next_is("&") {
            self.position += 1;
            result &= self.not()?;
        }
        Ok(result)
    }

    fn not(&mut self) -> Result<bool, String> {
        if self.next_is("!") {
            self.position += 1;
            return Ok(!self.not()?);
        }
        self.atom()
    }

    fn atom(&mut self) -> Result<bool, String> {
        let token = *self
            .tokens
            .get(self.position)
            .ok_or("profile expected at the end of the expression")?;
        self.position += 1;
        match token {
            "(" => {
                let result = self.or()?;
                if !self.next_is(")") {
                    return Err("missing ')'".to_string());
                }
                self.position += 1;
                Ok(result)
            }
            ")" | "&" | "|" => Err(format!("unexpected '{token}'")),
            profile => Ok(self.active.iter().any(|p| p == profile)),
        }
    }
}

/// Text of a scalar value (`None`: null or not a scalar). Floating point
/// numbers keep their original text (`1.10` stays `1.10`).
fn scalar_to_string(value: &Yaml) -> Option<String> {
    match value {
        Yaml::String(s) | Yaml::Real(s) => Some(s.clone()),
        Yaml::Integer(i) => Some(i.to_string()),
        Yaml::Boolean(b) => Some(b.to_string()),
        _ => None,
    }
}

fn join_path(parent: &str, key: &str) -> String {
    if parent.is_empty() {
        key.to_string()
    } else {
        format!("{parent}.{key}")
    }
}

/// Flattens the document into dotted keys: `a: {b: [x]}` gives `a.b.0 = x`.
/// `null` values and empty containers produce no key.
fn extract_paths(data: &Yaml, parent_path: &str, paths: &mut Vec<(String, String)>) {
    match data {
        Yaml::Hash(map) => {
            for (key, value) in map {
                if let Some(key) = scalar_to_string(key) {
                    extract_paths(value, &join_path(parent_path, &key), paths);
                }
            }
        }
        Yaml::Array(array) => {
            for (index, value) in array.iter().enumerate() {
                extract_paths(value, &join_path(parent_path, &index.to_string()), paths);
            }
        }
        scalar => {
            if let Some(value) = scalar_to_string(scalar)
                && !parent_path.is_empty()
            {
                paths.push((parent_path.to_string(), value));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(content: &str, profiles: &[&str]) -> Vec<(String, String)> {
        let profiles: Vec<String> = profiles.iter().map(|p| (*p).to_string()).collect();
        parse_documents(content, &profiles).ok().unwrap()
    }

    fn pairs(values: &[(&str, &str)]) -> Vec<(String, String)> {
        values
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    #[test]
    fn flattens_objects_lists_and_scalars() {
        let yaml = "a:\n  b: x\n  n: 3\n  r: 1.10\n  t: true\n  l:\n    - 1\n    - c: d\n  empty: ~\n  'x.y': z\n42: number\n";
        assert_eq!(
            parse(yaml, &[]),
            pairs(&[
                ("a.b", "x"),
                ("a.n", "3"),
                ("a.r", "1.10"),
                ("a.t", "true"),
                ("a.l.0", "1"),
                ("a.l.1.c", "d"),
                ("a.x.y", "z"),
                ("42", "number"),
            ])
        );
    }

    #[test]
    fn anchors_and_aliases() {
        let yaml = "base: &b\n  port: 80\nother: *b\n";
        assert_eq!(
            parse(yaml, &[]),
            pairs(&[("base.port", "80"), ("other.port", "80")])
        );
    }

    #[test]
    fn documents_applied_in_order_by_profile() {
        let yaml = "\
a: common
b: common
---
spring:
  config:
    activate:
      on-profile: prod
a: prod
---
spring.config.activate.on-profile: dev
b: dev
";
        let values = parse(yaml, &["prod"]);
        assert!(values.contains(&("a".to_string(), "prod".to_string())));
        assert!(!values.iter().any(|(_, v)| v == "dev"));
        // Documents are applied in order (the last one wins)
        let a: Vec<&str> = values
            .iter()
            .filter(|(k, _)| k == "a")
            .map(|(_, v)| v.as_str())
            .collect();
        assert_eq!(a, vec!["common", "prod"]);
    }

    #[test]
    fn on_profile_list_and_commas() {
        let doc = |on: &str| format!("---\nspring.config.activate.on-profile: {on}\nx: 1\n");
        let has_x = |values: Vec<(String, String)>| values.iter().any(|(k, _)| k == "x");
        assert!(has_x(parse(&doc("[dev, prod]"), &["prod"])));
        assert!(has_x(parse(&doc("dev, prod"), &["prod"])));
        assert!(!has_x(parse(&doc("dev, test"), &["prod"])));
        assert!(!has_x(parse(&doc("[dev, test]"), &["prod"])));
    }

    #[test]
    fn profile_expressions() {
        let active = vec!["prod".to_string(), "cloud".to_string()];
        let eval = |e: &str| ProfileExpression::new(e, &active).evaluate();
        assert_eq!(eval("prod"), Ok(true));
        assert_eq!(eval("!prod"), Ok(false));
        assert_eq!(eval("!dev"), Ok(true));
        assert_eq!(eval("prod & cloud"), Ok(true));
        assert_eq!(eval("prod & !cloud"), Ok(false));
        assert_eq!(eval("dev | cloud"), Ok(true));
        assert_eq!(eval("(dev | prod) & !(test)"), Ok(true));
        assert!(eval("prod &").is_err());
        assert!(eval("(prod").is_err());
        assert!(eval("prod)").is_err());
        assert!(eval("").is_err());
    }

    #[test]
    fn invalid_expression_is_an_error() {
        let profiles = vec!["prod".to_string()];
        let yaml = "spring.config.activate.on-profile: prod &\nx: 1\n";
        assert!(matches!(
            parse_documents(yaml, &profiles),
            Err(ParseError::Profile { .. })
        ));
    }

    #[test]
    fn invalid_yaml() {
        assert!(matches!(
            parse_documents("a: [\n", &[]),
            Err(ParseError::Syntax(_))
        ));
    }
}
