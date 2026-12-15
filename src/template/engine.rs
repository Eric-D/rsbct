//! Template generation: reads `--input-dir`, renders every template in
//! memory, then writes the output folder

use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::LazyLock;

use log::{debug, info};
use regex::Regex;
use tera::{Context, Kwargs, State, Tera, TeraResult};

use super::context::TemplateConfig;
use super::ext::{calcul, flatten, sha256};
use super::glob::Patterns;
use super::output::{
    check_clean_is_safe, copy_permissions, list_files, prepare_destination, prepare_output,
};
use crate::error::{AppError, FileError, TemplateError, format_error_chain};
use crate::static_regex;

static RE_INCLUDE: LazyLock<Regex> =
    LazyLock::new(|| static_regex(r"(?s)\{%(-?)\s*include\s+(.+?)\s*(-?)%\}"));
static RE_STRINGS: LazyLock<Regex> = LazyLock::new(|| static_regex(r#""([^"]+)"|'([^']+)'"#));
/// Tera 2 lists every context variable (all the environment variables too)
static RE_AVAILABLE_VARS: LazyLock<Regex> =
    LazyLock::new(|| static_regex(r" Available variables: [^\n]*"));
static RE_IGNORE_MISSING: LazyLock<Regex> =
    LazyLock::new(|| static_regex(r"\s+ignore\s+missing\s*$"));

/// `--exclude` and `--copy` patterns
#[derive(Debug, Clone, Default)]
pub(crate) struct Selection {
    pub(crate) exclude: Patterns,
    pub(crate) copy: Patterns,
}

/// What to generate, and where
pub(crate) struct Generation<'a> {
    pub(crate) input_dir: &'a Path,
    pub(crate) output_dir: &'a Path,
    pub(crate) clean_output: bool,
    pub(crate) dry_run: bool,
    pub(crate) selection: Selection,
}

/// Tera error message without the (very long) list of available variables
fn tera_error_message(err: &tera::Error) -> String {
    RE_AVAILABLE_VARS
        .replace_all(&format_error_chain(err), "")
        .into_owned()
}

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

/// `include` extensions (Tera 2 only accepts a single path): relative paths,
/// list `["a", "b"]` (first existing template) and `ignore missing`.
fn preprocess_includes(content: &str, current_template: &str, all_templates: &[String]) -> String {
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

/// Function `get_env(name="VAR", default="...")`, removed from Tera 2
fn get_env(kwargs: Kwargs, _: &State) -> TeraResult<tera::Value> {
    let name: &str = kwargs.must_get("name")?;
    match std::env::var(name) {
        Ok(value) => Ok(tera::Value::from(value)),
        Err(_) => kwargs.get::<tera::Value>("default")?.ok_or_else(|| {
            tera::Error::message(format!(
                "get_env: the environment variable '{name}' does not exist"
            ))
        }),
    }
}

/// Test `is matching(pat="regex")`, removed from Tera 2
fn is_matching(value: &str, kwargs: Kwargs, _: &State) -> TeraResult<bool> {
    let pattern: &str = kwargs.must_get("pat")?;
    Regex::new(pattern)
        .map(|re| re.is_match(value))
        .map_err(|e| tera::Error::message(format!("matching: invalid regex '{pattern}': {e}")))
}

/// Tera instance with our extensions and the tera-contrib ones. Everything
/// must be registered before the templates are added (checked while parsing).
fn build_tera(config: &TemplateConfig) -> Tera {
    let mut tera = Tera::default();
    tera.autoescape_on(Vec::<&str>::new());

    tera.register_function("sha256", sha256::sha256_function);
    tera.register_filter("sha256", sha256::sha256_filter);
    tera.register_filter("calcul", calcul::calcul_filter);
    tera.register_function(
        "flatten",
        flatten::FlattenFunction {
            source: config.tree().clone(),
        },
    );
    let c = config.clone();
    tera.register_function("get_config", move |kwargs: Kwargs, state: &State| {
        c.function(kwargs, state)
    });
    let c = config.clone();
    tera.register_filter(
        "get_config",
        move |name: &str, kwargs: Kwargs, state: &State| c.filter(name, kwargs, state),
    );
    tera.register_function("get_env", get_env);
    tera.register_test("matching", is_matching);

    // Functions moved out of the Tera 2 core (tera-contrib)
    tera.register_filter("date", tera_contrib::dates::date);
    tera.register_function("now", tera_contrib::dates::now);
    tera.register_test("before", tera_contrib::dates::is_before);
    tera.register_test("after", tera_contrib::dates::is_after);
    tera.register_filter(
        "filesizeformat",
        tera_contrib::filesize_format::filesize_format,
    );
    tera.register_filter("json_encode", tera_contrib::json::json_encode);
    tera.register_filter("slugify", tera_contrib::slug::slug);
    tera.register_filter("urlencode", tera_contrib::urlencode::urlencode);
    tera.register_filter(
        "urlencode_strict",
        tera_contrib::urlencode::urlencode_strict,
    );
    tera.register_filter("striptags", tera_contrib::regex::striptags);
    tera.register_filter("spaceless", tera_contrib::regex::spaceless);
    tera.register_filter("b64_encode", tera_contrib::base64::b64_encode);
    tera.register_filter("b64_decode", tera_contrib::base64::b64_decode);
    tera.register_filter("format", tera_contrib::format::format);
    tera.register_function("get_random", tera_contrib::rand::get_random);
    tera.register_filter("shuffle", tera_contrib::rand::shuffle);

    tera
}

/// A file of `--input-dir` to render
struct Template {
    /// Relative name, with `/`
    name: String,
    content: String,
    /// `false` for an excluded file: usable by `include`, not generated
    generated: bool,
}

/// Files of `--input-dir`, according to `--exclude` / `--copy`
#[derive(Default)]
struct InputFiles {
    templates: Vec<Template>,
    /// Copied as is (relative names)
    copies: Vec<String>,
}

/// Reads the files of `input_dir`. An excluded file is still a template
/// usable by `include`, but it is not generated.
fn read_input_files(input_dir: &Path, selection: &Selection) -> Result<InputFiles, FileError> {
    let files = list_files(input_dir).map_err(|source| FileError::ListTemplates {
        dir: input_dir.to_path_buf(),
        source,
    })?;

    let mut input = InputFiles::default();
    for file in files {
        let path = file.path();
        // walkdir returns paths under `input_dir`: the prefix is always there
        let name = path
            .strip_prefix(input_dir)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        let excluded = selection.exclude.matches(&name);
        if !excluded && selection.copy.matches(&name) {
            input.copies.push(name);
            continue;
        }
        match fs::read_to_string(path) {
            Ok(content) => input.templates.push(Template {
                name,
                content,
                generated: !excluded,
            }),
            // An excluded non text file (image...) is useless as a template
            Err(err) if excluded && err.kind() == ErrorKind::InvalidData => {
                debug!("{name}: excluded and not UTF-8, ignored");
            }
            Err(err) if err.kind() == ErrorKind::InvalidData => {
                return Err(FileError::NotText(path.to_path_buf()));
            }
            Err(source) => {
                return Err(FileError::ReadTemplate {
                    path: path.to_path_buf(),
                    source,
                });
            }
        }
    }
    input.templates.sort_by(|a, b| a.name.cmp(&b.name));
    input.copies.sort();
    Ok(input)
}

/// Parses every template on its own (the others replaced by empty templates
/// so that the includes resolve) and returns the errors
fn invalid_templates(
    config: &TemplateConfig,
    templates: &[(String, String)],
) -> Vec<(String, String)> {
    templates
        .iter()
        .filter_map(|(name, content)| {
            let mut tera = build_tera(config);
            let single = templates.iter().map(|(other, _)| {
                if other == name {
                    (other.as_str(), content.as_str())
                } else {
                    (other.as_str(), "")
                }
            });
            tera.add_raw_templates(single)
                .err()
                .map(|e| (name.clone(), tera_error_message(&e)))
        })
        .collect()
}

/// Generates the output folder from the templates. Nothing is written if a
/// template fails.
pub(crate) fn generate(config: &TemplateConfig, generation: &Generation) -> Result<(), AppError> {
    let Generation {
        input_dir,
        output_dir,
        clean_output,
        dry_run,
        selection,
    } = generation;
    if !input_dir.is_dir() {
        return Err(FileError::InputDirMissing(input_dir.to_path_buf()).into());
    }

    let input = read_input_files(input_dir, selection)?;
    let rendered = render_all(config, &input.templates)?;
    if *clean_output {
        check_clean_is_safe(output_dir, input_dir).map_err(FileError::UnsafeClean)?;
    }

    if *dry_run {
        for (name, _) in &rendered {
            info!(
                "[dry-run] would generate: {}",
                output_dir.join(name).display()
            );
        }
        for name in &input.copies {
            info!("[dry-run] would copy: {}", output_dir.join(name).display());
        }
        info!(
            "[dry-run] {} file(s) to generate, {} to copy: nothing written",
            rendered.len(),
            input.copies.len()
        );
        return Ok(());
    }

    // Everything is rendered: the output folder is only touched from here
    prepare_output(output_dir, *clean_output).map_err(|source| FileError::PrepareOutput {
        dir: output_dir.to_path_buf(),
        source,
    })?;

    for (name, content) in &rendered {
        let source = input_dir.join(name);
        let destination = output_dir.join(name);
        prepare_destination(&destination)?;
        fs::write(&destination, content).map_err(|source| FileError::Write {
            path: destination.clone(),
            source,
        })?;
        copy_permissions(&source, &destination)?;
        debug!("Generated: {}", destination.display());
    }

    for name in &input.copies {
        let source = input_dir.join(name);
        let destination = output_dir.join(name);
        prepare_destination(&destination)?;
        // fs::copy keeps the permissions
        fs::copy(&source, &destination).map_err(|source| FileError::Write {
            path: destination.clone(),
            source,
        })?;
        debug!("Copied: {}", destination.display());
    }
    info!(
        "{} file(s) generated, {} copied in {}",
        rendered.len(),
        input.copies.len(),
        output_dir.display()
    );
    Ok(())
}

/// Renders in memory every template to generate, sorted by name. Every error
/// (syntax, then rendering) is listed, not only the first one.
fn render_all(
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
            Err(err) => errors.push(TemplateError::Render {
                name: name.to_string(),
                message: tera_error_message(&err),
            }),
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
    #[test]
    fn preprocess_includes_relative() {
        let content = r#"{% include ["custom/header.html", "header.html"] %}"#;
        let all_templates = vec![
            "dir/custom/header.html".to_string(),
            "dir/header.html".to_string(),
            "other.html".to_string(),
        ];
        let result = super::preprocess_includes(content, "dir/main.html", &all_templates);
        // Tera 2 only accepts one path: the first existing template is kept
        assert_eq!(result, r#"{% include "dir/custom/header.html" %}"#);
    }

    #[test]
    fn preprocess_includes_absolute() {
        let content = r#"{% include "/root.html" %}"#;
        let all_templates = vec!["root.html".to_string()];
        let result = super::preprocess_includes(content, "dir/main.html", &all_templates);
        assert_eq!(result, r#"{% include "root.html" %}"#);
    }

    #[test]
    fn preprocess_includes_list_first_existing_and_ignore_missing() {
        let all = vec!["b.txt".to_string()];
        assert_eq!(
            super::preprocess_includes(r#"{%- include ["a.txt", "b.txt"] -%}"#, "t.txt", &all),
            r#"{%- include "b.txt" -%}"#
        );
        assert_eq!(
            super::preprocess_includes(
                r#"x{% include "missing.txt" ignore missing %}y"#,
                "t.txt",
                &all
            ),
            "xy"
        );
        assert_eq!(
            super::preprocess_includes(r#"{% include "b.txt" ignore missing %}"#, "t.txt", &all),
            r#"{% include "b.txt" %}"#
        );
    }

    /// Renders a set of templates with the same preparation as `generate`
    fn render_all(
        templates: &[(&str, &str)],
        config: &[(&str, &str)],
        name: &str,
    ) -> Result<String, String> {
        use crate::template::context::TemplateConfig;
        use std::collections::HashMap;

        let config = TemplateConfig::new(
            config
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<HashMap<_, _>>(),
        );
        let mut tera = super::build_tera(&config);
        let names: Vec<String> = templates.iter().map(|(n, _)| n.to_string()).collect();
        let processed: Vec<(String, String)> = templates
            .iter()
            .map(|(n, c)| (n.to_string(), super::preprocess_includes(c, n, &names)))
            .collect();
        tera.add_raw_templates(processed)
            .map_err(|e| super::tera_error_message(&e))?;
        let context = tera::Context::from_serialize(&config.tree()).unwrap();
        tera.render(name, &context)
            .map_err(|e| super::tera_error_message(&e))
    }

    fn render(template: &str, config: &[(&str, &str)]) -> Result<String, String> {
        render_all(&[("t.txt", template)], config, "t.txt")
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
            render_all(&templates, &config, "deploy/values.yaml").unwrap(),
            "pg: 5432\ntopic: toto.enrichies.v1\nhost: h0"
        );
    }

    #[test]
    fn tera_contrib_functions_and_get_env() {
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
    fn strict_tera2() {
        let config = [("x.k", "1"), ("l.0", "a"), ("l.1", "b"), ("l.2", "c")];
        // No conversion on the fly: a missing `a.b.c` is an error, `?.`,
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

    /// Generates `files` (name -> content) in a temporary folder
    fn generate(
        files: &[(&str, &str)],
        prepare: impl Fn(&std::path::Path),
    ) -> (tempfile::TempDir, Result<(), crate::AppError>) {
        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("in");
        for (name, content) in files {
            let path = input.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        prepare(tmp.path());
        let config = crate::template::context::TemplateConfig::new(
            [("name".to_string(), "app".to_string())].into(),
        );
        let output = tmp.path().join("out");
        let result = super::generate(
            &config,
            &super::Generation {
                input_dir: &input,
                output_dir: &output,
                clean_output: false,
                dry_run: false,
                selection: super::Selection::default(),
            },
        );
        (tmp, result)
    }

    #[cfg(unix)]
    #[test]
    fn permissions_kept_and_read_only_output_rewritten() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;

        let set_modes = |dir: &std::path::Path| {
            let script = dir.join("in/run.sh");
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            let readonly = dir.join("in/readonly.txt");
            std::fs::set_permissions(&readonly, std::fs::Permissions::from_mode(0o444)).unwrap();
            // Output already generated, read-only: must be rewritten
            std::fs::create_dir_all(dir.join("out")).unwrap();
            std::fs::write(dir.join("out/readonly.txt"), "old").unwrap();
            std::fs::set_permissions(
                dir.join("out/readonly.txt"),
                std::fs::Permissions::from_mode(0o444),
            )
            .unwrap();
        };
        let (tmp, result) = generate(
            &[
                ("run.sh", "echo {{ name }}"),
                ("readonly.txt", "{{ name }}"),
            ],
            set_modes,
        );
        result.unwrap();
        let out = tmp.path().join("out");
        assert_eq!(
            std::fs::read_to_string(out.join("run.sh")).unwrap(),
            "echo app"
        );
        assert_eq!(mode(&out.join("run.sh")), 0o755);
        assert_eq!(
            std::fs::read_to_string(out.join("readonly.txt")).unwrap(),
            "app"
        );
        assert_eq!(mode(&out.join("readonly.txt")), 0o444);
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_link_ignored() {
        let link = |dir: &std::path::Path| {
            std::os::unix::fs::symlink(dir.join("in/a.txt"), dir.join("in/link.txt")).unwrap();
        };
        let (tmp, result) = generate(&[("a.txt", "{{ name }}")], link);
        result.unwrap();
        assert!(tmp.path().join("out/a.txt").is_file());
        assert!(!tmp.path().join("out/link.txt").exists());
    }
}
