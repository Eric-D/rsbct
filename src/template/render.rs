//! In-memory rendering of the templates

use std::collections::BTreeMap;
use std::sync::LazyLock;

use log::debug;
use regex::Regex;
use tera::{Context, ErrorKind, Tera};

use super::context::TemplateConfig;
use super::ext::build_tera;
use super::include::preprocess_includes;
use super::input::Template;
use crate::error::{TemplateError, format_error_chain};
use crate::redact::{MASK, show_values};
use crate::static_regex;

/// Tera lists every context variable (all the environment variables too)
static RE_AVAILABLE_VARS: LazyLock<Regex> =
    LazyLock::new(|| static_regex(r" Available variables: [^\n]*"));

/// Template of an error report
static RE_LOCATION: LazyLock<Regex> =
    LazyLock::new(|| static_regex(r"--> (.+):\d+:\d+|is defined in both `([^`]+)`"));
static RE_UNKNOWN_DEFINITION: LazyLock<Regex> =
    LazyLock::new(|| static_regex(r"^error: (?:Unknown component|Block) `([^`]+)`"));

/// Conversion errors (`int`, `float`, `date`) quote the value
static RE_QUOTED_VALUE: LazyLock<Regex> = LazyLock::new(|| {
    static_regex(
        r"(?s)The (string|float) .*? cannot be (converted to an? \w+|parsed as a valid date)(: [^\n]*)?",
    )
});

/// Tera error message without the (very long) list of available variables nor
/// the configuration values
fn tera_error_message(err: &tera::Error) -> String {
    let message = format_error_chain(err);
    let message = RE_AVAILABLE_VARS.replace_all(&message, "");
    if show_values() {
        return message.into_owned();
    }
    RE_QUOTED_VALUE
        .replace_all(&message, format!("The $1 `{MASK}` cannot be $2"))
        .into_owned()
}

/// Invalid templates with their errors, when Tera refuses the whole set. The
/// syntax errors come from each template parsed alone; the other errors
/// (unknown filter, missing include...) need all the templates.
fn invalid_templates(
    config: &TemplateConfig,
    templates: &[(String, String)],
) -> Vec<(String, String)> {
    let mut invalid: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut broken_sources = String::new();
    for (name, content) in templates {
        if let Err(err) = Tera::default().add_raw_template(name, content)
            && matches!(err.kind(), ErrorKind::SyntaxError(_))
        {
            invalid.insert(name.clone(), vec![tera_error_message(&err)]);
            broken_sources.push_str(content);
        }
    }

    // The templates with a syntax error are replaced by empty ones
    let parsed = templates.iter().map(|(name, content)| {
        let content = if invalid.contains_key(name) {
            ""
        } else {
            content
        };
        (name.as_str(), content)
    });
    if let Err(err) = build_tera(config).add_raw_templates(parsed) {
        let message = tera_error_message(&err);
        let located: Vec<(String, String)> = match err.kind() {
            ErrorKind::CircularInclude { tpl, .. }
            | ErrorKind::CircularExtend { tpl, .. }
            | ErrorKind::MissingParent { current: tpl, .. } => vec![(tpl.clone(), message)],
            // One report per error, separated by an empty line
            _ => message
                .split("\n\n")
                .map(|report| {
                    let name = RE_LOCATION
                        .captures(report)
                        .and_then(|c| c.get(1).or_else(|| c.get(2)))
                        .map_or("", |m| m.as_str());
                    (name.to_string(), report.to_string())
                })
                .collect(),
        };
        for (name, report) in located {
            // Defined by a template with a syntax error: not an error of this one
            let defined_elsewhere = RE_UNKNOWN_DEFINITION
                .captures(&report)
                .is_some_and(|c| broken_sources.contains(&c[1]));
            if !defined_elsewhere {
                invalid.entry(name).or_default().push(report);
            }
        }
    }
    invalid
        .into_iter()
        .map(|(name, reports)| (name, reports.join("\n")))
        .collect()
}

/// Renders in memory every template to generate, sorted by name. Every error
/// (syntax, then rendering) is listed, not only the first one.
pub(crate) fn render_all(
    config: &TemplateConfig,
    templates: &[Template],
) -> Result<Vec<(String, String)>, TemplateError> {
    let names: Vec<String> = templates.iter().map(|t| t.name.clone()).collect();
    let processed: Vec<(String, String)> = templates
        .iter()
        .map(|t| {
            (
                t.name.clone(),
                preprocess_includes(&t.content, &t.name, &names),
            )
        })
        .collect();

    let mut tera = build_tera(config);
    if tera
        .add_raw_templates(processed.iter().map(|(n, c)| (n.as_str(), c.as_str())))
        .is_err()
    {
        // Tera stops at the first error: list every invalid template
        return Err(TemplateError::Invalid {
            errors: invalid_templates(config, &processed),
            total: processed.len(),
        });
    }
    debug!("{} template(s) parsed", processed.len());

    let context = Context::from_serialize(config.tree()).map_err(TemplateError::Context)?;

    let to_render: Vec<&str> = templates
        .iter()
        .filter(|t| t.generated)
        .map(|t| t.name.as_str())
        .collect();
    let mut rendered = Vec::new();
    let mut errors = Vec::new();
    for &name in &to_render {
        match tera.render(name, &context) {
            Ok(content) => {
                let unresolved = config.unresolved_in(&content);
                if unresolved.is_empty() {
                    rendered.push((name.to_string(), content));
                } else {
                    errors.push(TemplateError::Unresolved {
                        name: name.to_string(),
                        keys: unresolved,
                    });
                }
            }
            Err(err) => {
                // A filter may fail because of an unresolved value: the reason
                // of the key is more useful than the error of the filter
                let unresolved = config.unresolved_in(&format_error_chain(&err));
                errors.push(if unresolved.is_empty() {
                    TemplateError::Render {
                        name: name.to_string(),
                        message: tera_error_message(&err),
                    }
                } else {
                    TemplateError::Unresolved {
                        name: name.to_string(),
                        keys: unresolved,
                    }
                });
            }
        }
    }
    match errors.len() {
        0 => Ok(rendered),
        1 => Err(errors.remove(0)),
        _ => Err(TemplateError::Rendering {
            errors,
            total: to_render.len(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::resolver::{Resolved, Unresolved};

    /// Renders a set of templates, returns the content of `name`
    fn render_set(
        templates: &[(&str, &str)],
        config: &[(&str, &str)],
        name: &str,
    ) -> Result<String, String> {
        let templates: Vec<Template> = templates
            .iter()
            .map(|(name, content)| Template {
                name: (*name).to_string(),
                content: (*content).to_string(),
                generated: true,
            })
            .collect();
        render_all(&TemplateConfig::from_pairs(config), &templates)
            .map(|rendered| rendered.into_iter().find(|(n, _)| n == name).unwrap().1)
            .map_err(|e| e.to_string())
    }

    fn render(template: &str, config: &[(&str, &str)]) -> Result<String, String> {
        render_set(&[("t.txt", template)], config, "t.txt")
    }

    #[test]
    fn extensions() {
        let config = [
            ("hdr.postgres.tools.port", "5432"),
            ("a.b", "1"),
            ("a.c", "2"),
        ];
        assert_eq!(
            render(
                r#"{{ get_config(value="hdr.postgres.tools.port") }}|{{ "a.b" | get_config }}"#,
                &config
            )
            .unwrap(),
            "5432|1"
        );
        assert!(
            render(r#"{{ get_config(value="nope") }}"#, &config)
                .unwrap_err()
                .contains("'nope' does not exist")
        );
        assert!(
            render("{{ get_config() }}", &config)
                .unwrap_err()
                .contains("'value' argument is required")
        );

        let sha = "ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb";
        assert_eq!(
            render(r#"{{ "a" | sha256 }}|{{ sha256(value="a") }}"#, &config).unwrap(),
            format!("{sha}|{sha}")
        );

        // calcul: a whole result is shown without ".0"
        assert_eq!(
            render(r#"{{ "1 + 1" | calcul }}|{{ "7 / 2" | calcul }}|{{ "floor(1168113664b * 0.75)" | calcul }}|{{ "x +" | calcul(default=0) }}"#, &config).unwrap(),
            "2|3.5|876085248b|0"
        );

        // flatten: deterministic key order (alphabetical)
        assert_eq!(
            render(
                r#"{% for k, v in flatten(key="a") %}{{ k }}={{ v }};{% endfor %}"#,
                &config
            )
            .unwrap(),
            "b=1;c=2;"
        );
        assert_eq!(
            render(
                r#"{{ flatten(source={"x_s": none, "y_s": 1}, suffix="_s", keep_null=true) | json_encode }}|{{ flatten(value={"x": none}) | json_encode }}"#,
                &config
            )
            .unwrap(),
            r#"{"x":null,"y":1}|{}"#
        );
    }

    #[test]
    fn calcul_default_value() {
        let config = [("bad", "floor(b)"), ("l.0", "a")];
        for (expression, expected) in [
            ("bad | calcul(default=true)", "floor(b)"),
            ("bad | calcul(default=0)", "0"),
            (r#"bad | calcul(default="none")"#, "none"),
            ("l | calcul(default=true) | json_encode", r#"["a"]"#),
            ("42 | calcul", "42"),
            ("1.5 | calcul(default=0)", "1.5"),
        ] {
            let result = render(&format!("{{{{ {expression} }}}}"), &config);
            assert_eq!(result.as_deref(), Ok(expected), "{expression}");
        }
        for (expression, expected) in [
            ("bad | calcul", "cannot compute the expression"),
            (
                "bad | calcul(default=false)",
                "cannot compute the expression",
            ),
            ("l | calcul", "expects a string or a number"),
            (
                r#""1g * 1g" | calcul"#,
                "cannot be multiplied by another quantity",
            ),
        ] {
            let err = render(&format!("{{{{ {expression} }}}}"), &config).unwrap_err();
            assert!(err.contains(expected), "{expression}: {err}");
        }
    }

    #[test]
    fn user_templates() {
        let config = [
            ("hdr.postgres.tools.port", "5432"),
            (
                "flux.kafka.interne.TOTO.tata-titi-enrichies.topic",
                "toto.enrichies.v1",
            ),
            ("hosts.0.name", "h0"),
        ];
        let templates = [
            (
                "conf/partial-config/common.yaml",
                "pg: {{ get_config(value=\"hdr.postgres.tools.port\") }}\n",
            ),
            (
                "deploy/values.yaml",
                "{% include \"conf/partial-config/common.yaml\" %}topic: {{ flux.kafka.interne.TOTO['tata-titi-enrichies'].topic }}\nhost: {{ hosts[0].name }}",
            ),
        ];
        assert_eq!(
            render_set(&templates, &config, "deploy/values.yaml").unwrap(),
            "pg: 5432\ntopic: toto.enrichies.v1\nhost: h0"
        );
    }

    #[test]
    fn contrib_functions_and_get_env() {
        assert_eq!(
            render(r#"{{ "Hello World" | slugify }}|{{ 1024 | filesizeformat }}|{{ "a b" | urlencode }}|{{ "<b>x</b>" | striptags }}"#, &[]).unwrap(),
            "hello-world|1 KiB|a%20b|x"
        );
        assert_eq!(
            render(r#"{{ "2026-10-07" | date(format="%d/%m/%Y") }}"#, &[]).unwrap(),
            "07/10/2026"
        );
        assert!(render("{{ now() }}", &[]).is_ok());
        assert_eq!(
            render(
                r#"{{ get_env(name="RSBCT_MISSING_VAR", default="default") }}"#,
                &[]
            )
            .unwrap(),
            "default"
        );
    }

    #[test]
    fn error_without_the_variable_list() {
        let err = render("{{ nope.x }}", &[("a", "1")]).unwrap_err();
        assert!(err.contains("Variable `nope` is not defined"));
        assert!(err.contains("t.txt:1:4"));
        assert!(!err.contains("Available variables"));
    }

    #[test]
    fn list_comprehension() {
        let config = [
            ("infra.cluster.nodes.0.name", "n1"),
            ("infra.cluster.nodes.0.enabled", "true"),
            ("infra.cluster.nodes.1.name", "n2"),
            ("infra.cluster.nodes.1.enabled", "false"),
        ];
        assert_eq!(
            render(
                r#"{{ [node.name for node in infra.cluster.nodes] | join(sep=",") }}"#,
                &config
            )
            .unwrap(),
            "n1,n2"
        );
        assert_eq!(
            render(r#"{% for n in [node for node in infra.cluster.nodes if node.enabled == "true"] %}{{ n.name }}{% endfor %}"#, &config).unwrap(),
            "n1"
        );
        assert_eq!(
            render(r"{{ [n.name for n in infra.cluster.nodes if n.absent is defined and n.absent is not none] | length }}", &config).unwrap(),
            "0"
        );
        assert_eq!(
            render(r"{{ [n.name for n in infra.cluster.nodes if n.enabled is defined and n.enabled is not none] | length }}", &config).unwrap(),
            "2"
        );
    }

    #[test]
    fn missing_keys_lists_and_tests() {
        let config = [("x.k", "1"), ("l.0", "a"), ("l.1", "b"), ("l.2", "c")];
        // A missing `a.b.c` is an error, `?.`,
        // `default` and `is defined` are still possible
        assert!(render("{{ a.b.c }}", &config).is_err());
        assert!(render("{{ l.0 }}", &config).is_err());
        assert_eq!(
            render(
                r#"{% if a?.b?.c %}yes{% else %}no{% endif %}|{{ x?.y?.z | default(value="d") }}|{% if x.y is defined %}def{% else %}undef{% endif %}|{{ l[0] }}"#,
                &config
            )
            .unwrap(),
            "no|d|undef|a"
        );
        assert_eq!(
            render(r#"{% if "abc" is matching(pat="^a") %}ok{% endif %}|{{ l[1:3] | join(sep=",") }}|{{ [...l, "d"] | join(sep=",") }}"#, &config).unwrap(),
            "ok|b,c|a,b,c,d"
        );
    }

    #[test]
    fn unresolved_value_never_goes_unnoticed() {
        let config = TemplateConfig::new(Resolved {
            unresolved: [("pw".to_string(), Unresolved::Missing("SECRET".to_string()))].into(),
            ..Resolved::default()
        });
        for expression in [
            "pw",
            "pw | upper",
            "pw | b64_encode",
            r#"("user:" ~ pw) | b64_encode"#,
            "pw | b64_decode",
            "pw | sha256",
            "sha256(value=pw)",
            "pw | urlencode",
            "pw | urlencode_strict",
            "pw | slugify",
            "pw | calcul(default=0)",
            "pw | length",
            "pw | truncate(length=1)",
            "pw | reverse",
            "pw | int",
            "pw | float",
            r#"pw | date(format="%Y")"#,
            r#"pw | replace(from="x", to="y")"#,
            r#"pw | default(value="x")"#,
            "pw | json_encode",
        ] {
            let template = Template {
                name: "t.txt".to_string(),
                content: format!("{{{{ {expression} }}}}"),
                generated: true,
            };
            let err = render_all(&config, &[template]).unwrap_err().to_string();
            assert!(
                err.contains("${SECRET} does not exist"),
                "{expression}: {err}"
            );
        }
    }

    #[test]
    fn values_masked_in_the_errors() {
        let config = [("pw", "hunter2 \n x")];
        for filter in ["int", "float", "calcul", r#"date(format="%Y")"#] {
            let err = render(&format!("{{{{ pw | {filter} }}}}"), &config).unwrap_err();
            assert!(!err.contains("hunter2"), "{filter}: {err}");
            assert!(err.contains("t.txt:1:"), "{filter}: {err}");
        }
    }

    #[test]
    fn invalid_templates_are_listed_with_their_own_errors() {
        let invalid = |templates: &[(&str, &str)]| render_set(templates, &[], "").unwrap_err();

        let err = invalid(&[("a", r#"{% include "b" %}"#), ("b", r#"{% include "a" %}"#)]);
        assert!(err.starts_with("1 invalid template(s) out of 2"), "{err}");
        assert!(err.contains("Circular include"), "{err}");

        // `ok` uses a component of `lib`, valid or not
        let ok = ("ok", "{{<hi />}}");
        let lib = ("lib", "{% component hi() %}HI{% endcomponent hi %}");
        let err = invalid(&[lib, ok, ("bad", "{{ oops")]);
        assert!(err.starts_with("1 invalid template(s) out of 3"), "{err}");
        let err = invalid(&[("lib", "{% component hi() %}{{ oops"), ok]);
        assert!(err.starts_with("1 invalid template(s) out of 2"), "{err}");
        assert!(err.contains("invalid template lib"), "{err}");

        // Several errors in a template, syntax errors and unknown names
        let err = invalid(&[("a", "{{ x | f1 }}{{ x | f2 }}"), ("b", "{% if %}"), lib]);
        assert!(err.starts_with("2 invalid template(s) out of 3"), "{err}");
        for expected in ["`f1`", "`f2`", "invalid template b"] {
            assert!(err.contains(expected), "{expected}: {err}");
        }

        let err = invalid(&[lib, ("lib2", lib.1)]);
        assert!(
            err.contains("invalid template lib: Component `hi`"),
            "{err}"
        );
        let err = invalid(&[("child", r#"{% extends "nope" %}"#)]);
        assert!(err.contains("invalid template child"), "{err}");
    }
}
