//! Glob patterns of `--exclude` and `--copy`, matched against the relative
//! path of a file of `--input-dir` (`/` separator):
//! - `*`: any sequence of characters without `/`
//! - `?`: one character except `/`
//! - `**`: any sequence of folders (`**/x`, `dir/**`)
//! - a pattern without `/` applies to the file name, in every folder
//!   (`*.png`), as in a `.gitignore`

#[derive(Debug, Clone, Default)]
pub(crate) struct Patterns(Vec<String>);

impl Patterns {
    pub(crate) fn new(patterns: &[String]) -> Self {
        Patterns(
            patterns
                .iter()
                .map(|p| p.trim())
                .filter(|p| !p.is_empty())
                .map(|p| {
                    let p = p.trim_start_matches("./");
                    // `folder/`: the whole content of the folder
                    match p.strip_suffix('/') {
                        Some(dir) => format!("{dir}/**"),
                        None => p.to_string(),
                    }
                })
                .collect(),
        )
    }

    /// The relative path (with `/`) matches one of the patterns
    pub(crate) fn matches(&self, path: &str) -> bool {
        let file_name = path.rsplit('/').next().unwrap_or(path);
        self.0.iter().any(|pattern| {
            let text = if pattern.contains('/') {
                path
            } else {
                file_name
            };
            glob_match(pattern.as_bytes(), text.as_bytes())
        })
    }
}

fn glob_match(pattern: &[u8], text: &[u8]) -> bool {
    match pattern {
        [] => text.is_empty(),
        [b'*', b'*', rest @ ..] => {
            // `**/x`: `x` directly (no folder)...
            if let Some(after_slash) = rest.strip_prefix(b"/")
                && glob_match(after_slash, text)
            {
                return true;
            }
            // ...or any prefix, `/` included
            (0..=text.len()).any(|i| glob_match(rest, &text[i..]))
        }
        [b'*', rest @ ..] => {
            for i in 0..=text.len() {
                if glob_match(rest, &text[i..]) {
                    return true;
                }
                if text.get(i) == Some(&b'/') {
                    break;
                }
            }
            false
        }
        [b'?', rest @ ..] => match text.split_first() {
            Some((c, text)) if *c != b'/' => glob_match(rest, text),
            _ => false,
        },
        [p, rest @ ..] => match text.split_first() {
            Some((c, text)) if c == p => glob_match(rest, text),
            _ => false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(patterns: &[&str], path: &str) -> bool {
        let patterns: Vec<String> = patterns
            .iter()
            .map(std::string::ToString::to_string)
            .collect();
        Patterns::new(&patterns).matches(path)
    }

    #[test]
    fn pattern_without_slash_on_the_file_name() {
        assert!(matches(&["*.png"], "logo.png"));
        assert!(matches(&["*.png"], "img/sub/logo.png"));
        assert!(!matches(&["*.png"], "logo.png.txt"));
        assert!(matches(&["_*"], "partials/_header.txt"));
        assert!(matches(&["file?.txt"], "a/file1.txt"));
        assert!(!matches(&["file?.txt"], "a/file12.txt"));
    }

    #[test]
    fn pattern_with_slash_on_the_path() {
        assert!(matches(&["helm/*.yaml"], "helm/chart.yaml"));
        assert!(!matches(&["helm/*.yaml"], "helm/templates/x.yaml"));
        assert!(!matches(&["helm/*.yaml"], "other/helm/chart.yaml"));
        assert!(matches(&["./helm/*.yaml"], "helm/chart.yaml"));
    }

    #[test]
    fn double_star() {
        assert!(matches(&["helm/**"], "helm/chart.yaml"));
        assert!(matches(&["helm/**"], "helm/templates/x.yaml"));
        assert!(!matches(&["helm/**"], "helmfile.yaml"));
        assert!(matches(&["helm/"], "helm/templates/x.yaml"));
        assert!(matches(&["**/partials/*"], "partials/a.txt"));
        assert!(matches(&["**/partials/*"], "k8s/partials/a.txt"));
        assert!(matches(&["k8s/**/*.yaml"], "k8s/a.yaml"));
        assert!(matches(&["k8s/**/*.yaml"], "k8s/x/y/a.yaml"));
    }

    #[test]
    fn no_pattern() {
        assert!(!matches(&[], "a.txt"));
        assert!(!matches(&["", "  "], "a.txt"));
    }
}
