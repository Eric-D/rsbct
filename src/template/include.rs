//! `include` paths (Tera only accepts one path, relative to `--input-dir`):
//! paths relative to the current template, lists and `ignore missing`

use std::sync::LazyLock;

use regex::Regex;

use crate::static_regex;

/// `include` tag, or a block whose content must stay as is (`raw`, comment)
static RE_INCLUDE: LazyLock<Regex> = LazyLock::new(|| {
    static_regex(
        r"(?s)\{%-?\s*raw\s*-?%\}.*?\{%-?\s*endraw\s*-?%\}|\{#.*?#\}|\{%(-?)\s*include\s+(.+?)\s*(-?)%\}",
    )
});
static RE_STRINGS: LazyLock<Regex> = LazyLock::new(|| static_regex(r#""([^"]+)"|'([^']+)'"#));
static RE_IGNORE_MISSING: LazyLock<Regex> =
    LazyLock::new(|| static_regex(r"\s+ignore\s+missing\s*$"));

/// Path without `.` nor `..`. `None` if it goes out of `--input-dir`.
fn normalize(path: &str) -> Option<String> {
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// Path of an include: relative to the current template if it exists,
/// otherwise relative to `--input-dir` (a leading `/` forces the latter).
fn resolve_include_path(path: &str, current_template: &str, all_templates: &[String]) -> String {
    let parent = current_template.rsplit_once('/').map_or("", |(dir, _)| dir);
    let from_root = normalize(path);
    let from_current = normalize(&format!("{parent}/{path}"))
        .filter(|resolved| !path.starts_with('/') && all_templates.contains(resolved));
    from_current
        .or(from_root)
        .unwrap_or_else(|| path.to_string())
}

/// Rewrites the `include` tags for Tera: relative paths, list `["a", "b"]`
/// (first existing template) and `ignore missing`.
pub(crate) fn preprocess_includes(
    content: &str,
    current_template: &str,
    all_templates: &[String],
) -> String {
    RE_INCLUDE
        .replace_all(content, |caps: &regex::Captures| {
            let Some(expr) = caps.get(2) else {
                return caps[0].to_string();
            };
            let (dash_open, expr, dash_close) = (&caps[1], expr.as_str().trim(), &caps[3]);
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

    #[test]
    fn parent_folder() {
        let all = ["common/h.txt".to_string(), "a/b/x.txt".to_string()];
        let include = |path: &str| {
            preprocess_includes(&format!("{{% include \"{path}\" %}}"), "a/t.txt", &all)
        };
        assert_eq!(
            include("../common/h.txt"),
            r#"{% include "common/h.txt" %}"#
        );
        assert_eq!(include("./b/../b/x.txt"), r#"{% include "a/b/x.txt" %}"#);
        assert_eq!(include("common/h.txt"), r#"{% include "common/h.txt" %}"#);
        // Out of the templates folder: left to Tera, which reports the error
        assert_eq!(include("../../h.txt"), r#"{% include "../../h.txt" %}"#);
    }

    #[test]
    fn raw_blocks_and_comments_are_kept() {
        for content in [
            r#"{% raw %}{% include "x" ignore missing %}{% endraw %}"#,
            r#"{%- raw -%} {% include "x" ignore missing %} {%- endraw -%}"#,
            r#"{# {% include "x" ignore missing %} #}"#,
        ] {
            assert_eq!(preprocess_includes(content, "t.txt", &[]), content);
        }
    }
}
