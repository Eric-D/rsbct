//! Pure Rust YAML parser for the `application*.yml` / `.yaml` files

use yaml_rust2::{ScanError, Yaml, YamlLoader};

use super::Document;

/// Documents of the file, separated by `---`
pub(crate) fn parse(content: &str, _file: &str) -> Result<Vec<Document>, ScanError> {
    let documents = YamlLoader::load_from_str(content)?;
    Ok(documents
        .iter()
        .map(|yaml| {
            let mut document = Document::default();
            flatten(yaml, "", &mut document);
            document
        })
        .collect())
}

/// Text of a scalar value (`None`: null or not a scalar). Decimal numbers
/// keep their original text (`1.10` stays `1.10`).
fn scalar_to_string(value: &Yaml) -> Option<String> {
    match value {
        Yaml::String(s) | Yaml::Real(s) => Some(s.clone()),
        Yaml::Integer(i) => Some(i.to_string()),
        Yaml::Boolean(b) => Some(b.to_string()),
        _ => None,
    }
}

/// Entries of a map, with those of its merge keys (`<<: *base`) first: the
/// keys of the map itself win, then those of the first merged map
fn entries(map: &yaml_rust2::yaml::Hash) -> Vec<(String, &Yaml)> {
    let mut own = Vec::new();
    let mut merged: Vec<(String, &Yaml)> = Vec::new();
    for (key, value) in map {
        let Some(key) = scalar_to_string(key) else {
            continue;
        };
        let bases: Vec<_> = match value {
            _ if key != "<<" => Vec::new(),
            Yaml::Hash(base) => vec![base],
            Yaml::Array(items) => items.iter().filter_map(Yaml::as_hash).collect(),
            _ => Vec::new(),
        };
        if bases.is_empty() {
            own.push((key, value));
        }
        for (key, value) in bases.into_iter().flat_map(entries) {
            if !merged.iter().any(|(k, _)| *k == key) {
                merged.push((key, value));
            }
        }
    }
    merged.retain(|(key, _)| !own.iter().any(|(k, _)| k == key));
    merged.extend(own);
    merged
}

/// Flattens a value into dotted keys: `a: {b: [x]}` gives `a.b[0] = x`.
/// `null` values and empty maps produce no key.
fn flatten(value: &Yaml, path: &str, document: &mut Document) {
    match value {
        Yaml::Hash(map) => {
            for (key, value) in entries(map) {
                let path = if path.is_empty() {
                    key
                } else {
                    format!("{path}.{key}")
                };
                flatten(value, &path, document);
            }
        }
        Yaml::Array(items) if items.is_empty() => document.empty_lists.push(path.to_string()),
        Yaml::Array(items) => {
            for (index, value) in items.iter().enumerate() {
                flatten(value, &format!("{path}[{index}]"), document);
            }
        }
        scalar => {
            if let Some(value) = scalar_to_string(scalar)
                && !path.is_empty()
            {
                document.values.push((path.to_string(), value));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(document: &Document) -> Vec<(&str, &str)> {
        document
            .values
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect()
    }

    fn single(content: &str) -> Document {
        let mut documents = parse(content, "test.yml").unwrap();
        assert_eq!(documents.len(), 1);
        documents.remove(0)
    }

    #[test]
    fn flattens_objects_lists_and_scalars() {
        let document = single(
            "a:\n  b: x\n  n: 3\n  r: 1.10\n  t: true\n  l:\n    - 1\n    - c: d\n  empty: ~\n  none: []\n  'x.y': z\n42: number\n",
        );
        assert_eq!(
            pairs(&document),
            [
                ("a.b", "x"),
                ("a.n", "3"),
                ("a.r", "1.10"),
                ("a.t", "true"),
                ("a.l[0]", "1"),
                ("a.l[1].c", "d"),
                ("a.x.y", "z"),
                ("42", "number"),
            ]
        );
        assert_eq!(document.empty_lists, ["a.none"]);
    }

    #[test]
    fn anchors_and_aliases() {
        assert_eq!(
            pairs(&single("base: &b\n  port: 80\nother: *b\n")),
            [("base.port", "80"), ("other.port", "80")]
        );
    }

    #[test]
    fn merge_keys() {
        let yaml = "\
x: &x {port: 80, host: hx}
y: &y {<<: *x, host: hy, tls: on}
one: {host: own, <<: *x}
many: {<<: [*y, *x], port: 1}
text: {<<: none}
";
        let document = single(yaml);
        let of = |prefix: &str| -> Vec<(&str, &str)> {
            let mut found: Vec<_> = pairs(&document)
                .into_iter()
                .filter(|(k, _)| k.starts_with(prefix))
                .collect();
            found.sort_unstable();
            found
        };
        assert_eq!(of("one."), [("one.host", "own"), ("one.port", "80")]);
        assert_eq!(
            of("many."),
            [("many.host", "hy"), ("many.port", "1"), ("many.tls", "on")]
        );
        // Not a map: an ordinary key
        assert_eq!(of("text."), [("text.<<", "none")]);
    }

    #[test]
    fn documents_in_order() {
        let documents = parse("a: 1\n---\na: 2\n", "test.yml").unwrap();
        let documents: Vec<_> = documents.iter().map(pairs).collect();
        assert_eq!(documents, [[("a", "1")], [("a", "2")]]);
    }

    #[test]
    fn invalid_yaml() {
        assert!(parse("a: [\n", "test.yml").is_err());
    }
}
