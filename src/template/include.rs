//! `include` paths (Tera only accepts one path, relative to `--input-dir`):
//! paths relative to the current template, lists and `ignore missing`

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use crate::static_regex;

static RE_INCLUDE: LazyLock<Regex> =
    LazyLock::new(|| static_regex(r"(?s)\{%(-?)\s*include\s+(.+?)\s*(-?)%\}"));
static RE_STRINGS: LazyLock<Regex> = LazyLock::new(|| static_regex(r#""([^"]+)"|'([^']+)'"#));
static RE_IGNORE_MISSING: LazyLock<Regex> =
    LazyLock::new(|| static_regex(r"\s+ignore\s+missing\s*$"));

/// Path of an include: relative to the current template if it exists,
/// otherwise relative to `--input-dir` (a leading `/` forces the latter).
fn resolve_include_path(path: &str, current_template: &str, all_templates: &[String]) -> String {
    if let Some(absolute) = path.strip_prefix('/') {
        return absolute.to_string();
    }
    if let Some(parent) = Path::new(current_template).parent() {
        let resolved = parent.join(path).to_string_lossy().replace('\\', "/");
        if all_templates.contains(&resolved) {
            return resolved;
        }
    }
    path.to_string()
}

/// Rewrites the `include` tags for Tera: relative paths, list `["a", "b"]` (first existing template) and `ignore missing`.
pub(crate) fn preprocess_includes(
    content: &str,
    current_template: &str,
    all_templates: &[String],
) -> String {
    RE_INCLUDE
        .replace_all(content, |caps: &regex::Captures| {
            let (dash_open, expr, dash_close) = (&caps[1], caps[2].trim(), &caps[3]);
            let ignore_missing = RE_IGNORE_MISSING.is_match(expr);
            let expr = RE_IGNORE_MISSING.replace(expr, "");

            let candidates: Vec<String> = RE_STRINGS
                .captures_iter(&expr)
                .filter_map(|c| c.get(1).or_else(|| c.get(2)))
                .map(|m| resolve_include_path(m.as_str(), current_template, all_templates))
                .collect();

            match candidates.iter().find(|c| all_templates.contains(c)) {
                Some(found) => format!("{{%{dash_open} include \"{found}\" {dash_close}%}}"),
                None if ignore_missing => String::new(),
                // No template found: Tera reports the error with the first path
                None => match candidates.first() {
                    Some(first) => format!("{{%{dash_open} include \"{first}\" {dash_close}%}}"),
                    None => caps[0].to_string(),
                },
            }
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::preprocess_includes;

    #[test]
    fn preprocess_includes_relative() {
        let content = r#"{% include ["custom/header.html", "header.html"] %}"#;
        let all_templates = vec![
            "dir/custom/header.html".to_string(),
            "dir/header.html".to_string(),
            "other.html".to_string(),
        ];
        let result = preprocess_includes(content, "dir/main.html", &all_templates);
        // Tera only accepts one path: the first existing template is kept
        assert_eq!(result, r#"{% include "dir/custom/header.html" %}"#);
    }

    #[test]
    fn preprocess_includes_absolute() {
        let content = r#"{% include "/root.html" %}"#;
        let all_templates = vec!["root.html".to_string()];
        let result = preprocess_includes(content, "dir/main.html", &all_templates);
        assert_eq!(result, r#"{% include "root.html" %}"#);
    }

    #[test]
    fn preprocess_includes_list_first_existing_and_ignore_missing() {
        let all = vec!["b.txt".to_string()];
        assert_eq!(
            preprocess_includes(r#"{%- include ["a.txt", "b.txt"] -%}"#, "t.txt", &all),
            r#"{%- include "b.txt" -%}"#
        );
        assert_eq!(
            preprocess_includes(
                r#"x{% include "missing.txt" ignore missing %}y"#,
                "t.txt",
                &all
            ),
            "xy"
        );
        assert_eq!(
            preprocess_includes(r#"{% include "b.txt" ignore missing %}"#, "t.txt", &all),
            r#"{% include "b.txt" %}"#
        );
    }
}
