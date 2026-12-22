//! Java / Spring Boot `.properties` parser: `#` and `!` comments, `=`, `:`
//! or whitespace separators, line continuation with `\`, `\t`, `\n`, `\r`,
//! `\f`, `\uXXXX` and `\<char>` escapes. A file may contain several documents
//! separated by `#---` or `!---`.

use log::warn;
use yaml_rust2::ScanError;

use super::Document;

fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\x0c')
}

/// A line continues when it ends with an odd number of `\`
fn continues(line: &str) -> bool {
    line.chars().rev().take_while(|&c| c == '\\').count() % 2 == 1
}

/// `#---` or `!---` line, as in Spring Boot: exactly three hyphens, no
/// indentation, and no comment with the same prefix just before or after
fn is_separator(lines: &[&str], index: usize) -> bool {
    let line = lines[index].trim_end();
    let Some(prefix) = line.strip_suffix("---").filter(|p| matches!(*p, "#" | "!")) else {
        return false;
    };
    let is_comment = |i: Option<usize>| {
        i.and_then(|i| lines.get(i))
            .is_some_and(|l| l.starts_with(prefix))
    };
    !is_comment(index.checked_sub(1)) && !is_comment(Some(index + 1))
}

/// Documents of the file, with their key / value pairs in order
#[allow(clippy::unnecessary_wraps)] // same signature as the YAML parser
pub(crate) fn parse(content: &str, file: &str) -> Result<Vec<Document>, ScanError> {
    let mut documents = vec![Document::default()];
    let lines: Vec<&str> = content.lines().collect();
    let mut next = 0;

    while next < lines.len() {
        let index = next;
        next += 1;
        if is_separator(&lines, index) {
            documents.push(Document::default());
            continue;
        }
        let line = lines[index].trim_start_matches(is_blank);
        if line.is_empty() || line.starts_with(['#', '!']) {
            continue;
        }
        // Logical line: physical lines joined, without the final `\` nor the
        // indentation of the next line
        let mut logical = line.to_string();
        while continues(&logical) {
            logical.pop();
            let Some(following) = lines.get(next) else {
                break;
            };
            logical.push_str(following.trim_start_matches(is_blank));
            next += 1;
        }
        let number = index + 1;
        let (key, value, separator) = split_key_value(&logical);
        let key = unescape(key, file, number);
        if !separator {
            warn!("{file}:{number}: no '=' or ':' separator, key '{key}' has an empty value");
        }
        let value = unescape(value, file, number);
        if let Some(document) = documents.last_mut() {
            document.values.push((key, value));
        }
    }
    Ok(documents)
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

    fn documents(content: &str) -> Vec<Vec<(String, String)>> {
        let documents = parse(content, "test.properties").unwrap();
        documents.into_iter().map(|d| d.values).collect()
    }

    fn parsed(content: &str) -> Vec<(String, String)> {
        documents(content).concat()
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

    #[test]
    fn several_documents() {
        assert_eq!(
            documents("a=1\n#---\na=2\n!---  \na=3"),
            [[pair("a", "1")], [pair("a", "2")], [pair("a", "3")]]
        );
        // Comments, not separators
        for content in [
            "a=1\n #---\na=2",
            "a=1\n#----\na=2",
            "a=1\n#--\na=2",
            "a=1\n# title\n#---\na=2",
            "a=1\n#---\n# title\na=2",
        ] {
            assert_eq!(documents(content).len(), 1, "{content}");
        }
    }
}
