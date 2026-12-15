//! Java / Spring Boot `.properties` parser: `#` and `!` comments, `=`, `:`
//! or whitespace separators, line continuation with `\`, `\t`, `\n`, `\r`,
//! `\f`, `\uXXXX` and `\<char>` escapes.

use std::fs;
use std::path::Path;

use log::{trace, warn};

use super::FileParser;
use crate::error::ConfigError;
use crate::redact::shown;

pub(crate) struct PropertiesParser;

impl FileParser for PropertiesParser {
    fn parse_file(&self, file: &Path) -> Result<Vec<(String, String)>, ConfigError> {
        let content = fs::read_to_string(file).map_err(|source| ConfigError::Read {
            path: file.to_path_buf(),
            source,
        })?;
        let values = parse(&content, &file.display().to_string());
        for (key, value) in &values {
            trace!("  {key} = {}", shown(value));
        }
        Ok(values)
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["properties"]
    }
}

fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\x0c')
}

/// A line continues when it ends with an odd number of `\`
fn continues(line: &str) -> bool {
    line.chars().rev().take_while(|&c| c == '\\').count() % 2 == 1
}

/// Key / value pairs of the file, in order (the last one wins)
fn parse(content: &str, file: &str) -> Vec<(String, String)> {
    let mut values = Vec::new();
    let mut lines = content.lines().enumerate();

    while let Some((index, line)) = lines.next() {
        let line = line.trim_start_matches(is_blank);
        if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
            continue;
        }
        // Logical line: physical lines joined, without the final `\` nor the
        // indentation of the next line
        let mut logical = line.to_string();
        while continues(&logical) {
            logical.pop();
            match lines.next() {
                Some((_, next)) => logical.push_str(next.trim_start_matches(is_blank)),
                None => break,
            }
        }
        let (key, value, separator) = split_key_value(&logical);
        let key = unescape(key, file, index + 1);
        if !separator {
            warn!(
                "{file}:{}: no '=' or ':' separator, key '{key}' has an empty value",
                index + 1
            );
        }
        values.push((key, unescape(value, file, index + 1)));
    }
    values
}

/// Splits a logical line into (key, value, separator found). The key ends at
/// the first unescaped `=`, `:` or whitespace.
fn split_key_value(line: &str) -> (&str, &str, bool) {
    let mut escaped = false;
    let mut key_end = line.len();
    for (index, c) in line.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '=' || c == ':' || is_blank(c) {
            key_end = index;
            break;
        }
    }
    let key = &line[..key_end];
    let rest = line[key_end..].trim_start_matches(is_blank);
    let (value, separator) = match rest.strip_prefix(['=', ':']) {
        Some(value) => (value.trim_start_matches(is_blank), true),
        // `key value`: whitespace is a valid separator
        None => (rest, key_end < line.len()),
    };
    (key, value, separator)
}

/// Replaces the escape sequences
fn unescape(text: &str, file: &str, line: usize) -> String {
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            result.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => result.push('\t'),
            Some('n') => result.push('\n'),
            Some('r') => result.push('\r'),
            Some('f') => result.push('\x0c'),
            Some('u') => {
                let hex: String = chars.clone().take(4).collect();
                match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    Some(decoded) if hex.len() == 4 => {
                        result.push(decoded);
                        chars.nth(3);
                    }
                    _ => {
                        warn!("{file}:{line}: invalid '\\u{hex}' sequence, kept as is");
                        result.push_str("\\u");
                    }
                }
            }
            Some(other) => result.push(other),
            None => {}
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(content: &str) -> Vec<(String, String)> {
        parse(content, "test.properties")
    }

    fn pair(key: &str, value: &str) -> (String, String) {
        (key.to_string(), value.to_string())
    }

    #[test]
    fn comments_are_ignored() {
        assert_eq!(
            parsed("# comment=yes\n! other=x\n   # indented=1\nk=v"),
            vec![pair("k", "v")]
        );
    }

    #[test]
    fn separators_and_whitespace() {
        assert_eq!(
            parsed(
                "space = value \ntwo: colons\nblank value with spaces\n\tindented=1\nempty=\nk=a=b:c"
            ),
            vec![
                pair("space", "value "),
                pair("two", "colons"),
                pair("blank", "value with spaces"),
                pair("indented", "1"),
                pair("empty", ""),
                pair("k", "a=b:c"),
            ]
        );
    }

    #[test]
    fn key_alone() {
        assert_eq!(
            parsed("alone\nother   "),
            vec![pair("alone", ""), pair("other", "")]
        );
    }

    #[test]
    fn line_continuation() {
        assert_eq!(
            parsed("multi=line1,\\\n    line2,\\\n\tline3\nnext=ok"),
            vec![pair("multi", "line1,line2,line3"), pair("next", "ok")]
        );
        // `\\` at the end of a line: escaped backslash, no continuation
        assert_eq!(
            parsed("path=C:\\\\\nnext=ok"),
            vec![pair("path", "C:\\"), pair("next", "ok")]
        );
        // Continuation on the last line of the file
        assert_eq!(parsed("end=a\\"), vec![pair("end", "a")]);
    }

    #[test]
    fn escapes() {
        assert_eq!(
            parsed("a=t\\tn\\nu\\u00e9\\u20AC\nb\\=c\\:d\\ e=v\nc=\\#not\\!a\\ comment\nd=\\uZZ"),
            vec![
                pair("a", "t\tn\nué€"),
                pair("b=c:d e", "v"),
                pair("c", "#not!a comment"),
                pair("d", "\\uZZ"),
            ]
        );
    }

    #[test]
    fn hash_in_value_is_kept() {
        assert_eq!(parsed("d=${a}#suffix"), vec![pair("d", "${a}#suffix")]);
    }

    #[test]
    fn windows_line_endings() {
        assert_eq!(
            parsed("a=1\r\nb=2\\\r\n  3\r\n"),
            vec![pair("a", "1"), pair("b", "23")]
        );
    }
}
