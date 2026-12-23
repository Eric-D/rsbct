//! `--help-ai`: reference documentation for AI agents

use std::fmt::Write;

use clap::CommandFactory;

use super::Cli;

/// Compact and complete Markdown documentation, without colours nor forced
/// line breaks. The option list is generated from clap to stay in sync with
/// the CLI.
pub(crate) fn render() -> String {
    let mut doc = String::from(INTRO);
    doc.push_str("\n## Options\n\n");
    doc.push_str("| Option | Env variable | Default | Value | Description |\n");
    doc.push_str("| :--- | :--- | :--- | :--- | :--- |\n");

    let command = Cli::command();
    for arg in command.get_arguments() {
        let Some(long) = arg.get_long() else {
            continue;
        };
        if long == "help-ai" {
            continue;
        }
        let option = match arg.get_short() {
            Some(short) => format!("`-{short}`, `--{long}`"),
            None => format!("`--{long}`"),
        };
        let env = arg
            .get_env()
            .map_or_else(|| "-".to_string(), |e| format!("`{}`", e.to_string_lossy()));
        let default = arg
            .get_default_values()
            .iter()
            .map(|v| format!("`{}`", v.to_string_lossy()))
            .collect::<Vec<_>>()
            .join(", ");
        let default = if default.is_empty() {
            "-".to_string()
        } else {
            default
        };
        let kind = if arg.get_action().takes_values() {
            "value"
        } else {
            "flag"
        };
        let help = arg.get_help().map_or_else(String::new, ToString::to_string);
        // Writing into a String cannot fail
        let _ = writeln!(
            doc,
            "| {option} | {env} | {default} | {kind} | {} |",
            help.replace('\n', " ")
        );
    }

    doc.push_str(REFERENCE);
    doc
}

const INTRO: &str = r"# rsbct (rust-spring-boot-client-templater) - reference for AI agents

Generates files from Tera templates (Jinja2 syntax), injecting the Spring Boot configuration
(`application*.properties|yml|yaml` files, environment variables, Spring Cloud Config).

Flow: read the configuration -> merge -> resolve the `${...}` -> render each file of `--input-dir`
into `--output-dir` (same relative tree, same file name).
";

const REFERENCE: &str = r#"
Boolean options (`flag`) are enabled without value (`--clean-output`) or with the env variable set to `true` (or `1`).
An empty env variable is the same as no variable.
Command line options win over environment variables. Variables: the Spring name when there is one
(`SPRING_PROFILES_ACTIVE`, `SPRING_CLOUD_CONFIG_*`, `SPRING_APPLICATION_NAME`), otherwise `RSBCT_<OPTION>`.
Profile: `--active-profile`, otherwise `SPRING_PROFILES_ACTIVE`, otherwise `ACTIVE_PROFILE`, otherwise `default`.
Application `application` (default): no `application-application*` files.

## Configuration sources (the last one overrides the previous ones)

1. Local files of `--config-dir` (default: current folder), from the lowest to the highest priority (same order as Spring Cloud Config):
   `application`, `application-<app>`, then for each profile of `--active-profile` (comma separated, the last one
   wins): `application-<profile>`, `application-<app>-<profile>` (`<app>` = `--spring-application-name`).
   A profile file therefore wins over `application-<app>`. For a given name, `.yml`, `.yaml` then `.properties`
   are read in this order, `.properties` wins. E.g. `application-prod.properties` overrides `application.yml`. A missing file is ignored.
   Multi-document YAML (`---`): documents applied in order; a document with `spring.config.activate.on-profile`
   (value, list or expression with `!`, `&`, `|`, parentheses) is only applied when one of its profiles is active.
   YAML decimal numbers keep their writing (`1.10` stays `1.10`); `null` creates no key; merge keys (`<<: *base`) supported.
   `.properties`: Java format (`=`, `:` or space separator, `\` continuation lines, `\uXXXX`, `#` / `!` comments), documents separated by `#---`
   (same `on-profile` rules).
2. Environment variables (all of them, or those starting with `--env-prefix`, name as is, e.g. `HOME`).
   `get_env` reads any variable, whatever the prefix.
3. Spring Cloud Config when `--spring-cloud-config-uri` is set:
   `GET <uri>/<app>/<profiles>[/<label>]` (label `feature/x` sent as `feature(_)x`, without label: the server one).
   Auth: Basic (username/password or `user:password@` in the URI) or token (`Bearer`, wins over Basic; both are sent with
   `--spring-cloud-config-token-header`). Transient errors (connection, timeout, 5xx, 408, 429) retried
   during `--spring-cloud-config-retry-duration` (15 s), timeout per request `--spring-cloud-config-timeout` (5 s).
   Arrays / objects of the response flattened (`a[0]`, `a.b`), `null` ignored.

Lists: `a[0].b` and `a.0.b` are the same key. A list defined by a source (YAML list or `a[0]`) replaces the whole list of
the previous sources (`[a, b, c]` then `[x]` -> `[x]`, `[]` -> empty). `a.1=x` only overrides the item 1.

Resolution: `${key}` and `${key:default}` are replaced recursively in the values (files and SCC;
environment variable values are taken as is, but can be referenced: `${HOME}`).
Nested defaults (`${a:${b}-suffix}`), placeholders in the key (`${db.${env}.url}`), several placeholders per value, `\${` for a literal `${` (`\\${` in a .properties),
`${` without `}` kept as is. Missing key without default or circular reference: the key is unresolved
(warning); blocking error (exit code 1, with the cause or the cycle `a -> b -> a`) only if a template
uses it: value present in a generated file (even through `b64_encode`, `sha256`, `calcul`...), or read by `get_config`.
Limit: an unresolved value only tested (`{% if x == "a" %}`) without being written is not detected.

Values are masked (`****`) in the logs and the error messages, unless `--show-values`.

## Configuration in the templates

- Context variables: the keys become nested objects.
  `server.port=8080` -> `{{ server.port }}`; `hosts[0].name=a` or `hosts.0.name=a` -> `{{ hosts[0].name }}`.
  Keys that are not identifiers (e.g. with `-`): `{{ a['b-c'].d }}` or `get_config`.
  Optional value: `{{ a?.b?.c or "default" }}` (an undefined variable in `if a.b.c` is an error).
  Conflict `x=1` + `x.y=2`: `x` is `"1"`, `x.y` is only available through `get_config`.
  Compacted lists: the indexes keep their order but the holes are removed
  (`codes.404=a` + `codes.500=b` -> `codes == ["a", "b"]`, `codes[0] == "a"`); `get_config(value="codes.404")` keeps the original key.
- `get_config(value="a.b-c")` / `"a.b-c" | get_config`: raw value (string) of a flat key. Error if missing.
- Every value is a string.

## Tera extensions

- `flatten(key="app.settings", suffix="_url", keep_null=false, source=<object>)` -> object `{ "flat.path": value }`.
  `key`: root (dotted path); `suffix`: suffix removed from the keys; `source`/`value`: object to flatten (default: the whole configuration).
  `key` not found -> empty object.
- `<expr> | calcul(default=...)`: evaluates an arithmetic expression (exmex engine, always floats: `7/2` -> `3.5`).
  Operators: `+ - * / ^ ( )`; the unary minus comes before the power (`-2^2` -> `4`).
  Functions: `floor round ceil trunc abs sqrt cbrt exp ln log10 log2 signum sin cos tan asin acos atan sinh cosh tanh`,
  `min(a, b)`, `max(a, b)` (two arguments); constants `pi`/`PI`, `e`.
  Not supported: `%`, comparisons, `&& || !`, `if(...)`, `1.5e3`, strings. Infinite result (`1/0`) -> error.
  Byte units accepted (`b`, `k|kb|kib`, `m|mb|mib`, `g|gb|gib`, `t|tb|tib`, base 1024):
  the result is expressed in the smallest unit present (`"1g - 512m" | calcul` -> `512m`), a number without unit
  added to a quantity counts as bytes. Quantity / quantity -> number (`"1g / 512m" | calcul` -> `2`). Error: quantity *
  quantity, number / quantity, `^` and functions other than `floor round ceil trunc abs min max` on a quantity.
  `default=true` returns the input on error, `default=<value>` returns this value; otherwise error.
  A result without unit is a number, shown without `.0` when whole (`"1+1" | calcul` -> `2`).
- `"text" | sha256` / `sha256(value="text")`: hexadecimal SHA-256 digest.
- `{% include "path" %}`: path relative to the current template first, then relative to `--input-dir`
  (`/` prefix = from `--input-dir`), `../` accepted inside `--input-dir`. List accepted: `{% include ["a.txt", "b.txt"] %}` (first existing).
  `ignore missing` accepted: `{% include "x.txt" ignore missing %}`.
  Included files are generated too, unless excluded: `--exclude "_partials/**"`.
- Files of `--input-dir`: all of them are templates (UTF-8 text), generated at the same relative path in
  `--output-dir`, with the permissions of the template (executable script...). `--exclude <glob>`: never generated
  (still usable by `include`). `--copy <glob>`: copied byte for byte without rendering (binaries, Helm chart
  containing `{{`). Globs: `*` and `?` without `/`, `**` = sub-folders, pattern without `/` = file name
  in every folder (`*.png`), `folder/` = its whole content. Options repeatable or comma separated.
  Symbolic links ignored (warning). `--output-dir` inside `--input-dir`: ignored when reading; the same folder: error. Non UTF-8 file outside `--copy`: error.
- Tera 2 engine (Jinja2 syntax): `x[0]` (not `x.0`), missing key = error (use `x?.y`,
  `default(value=...)` or `is defined`), no macros (components),
  Tera 2 filters (`str`, `escape_html`...). Also available: `date`, `now()`, `slugify`, `urlencode`,
  `urlencode_strict`, `json_encode`, `filesizeformat`, `striptags`, `spaceless`, `b64_encode`, `b64_decode`,
  `format`, `get_random`, `shuffle`, `get_env(name=..., default=...)`, test `matching(pat=...)`, tests `before` / `after` (dates).
- Autoescape disabled: the output is raw.

## Output and exit codes

- `0`: every template was generated.
- `1`: blocking error (explicit `ERROR` message on stderr): invalid template or failed rendering
  (unknown variable, missing include, invalid `calcul`, `get_config` on a missing key), missing `--input-dir`,
  unreadable configuration file / invalid YAML, Spring Cloud Config error, cannot write,
  `--clean-output` refused.
- Every template is rendered in memory before writing: on error, every error is listed
  and nothing is written (the output folder is neither created nor emptied).
- Without `--clean-output`, the files already in `--output-dir` are kept (overwritten when generated again).
- `--clean-output` empties the output folder, without deleting the folder itself (it may be a mounted volume). It is refused when the output folder is `/`, the home folder, the current folder (or a parent)
  or when it contains `--input-dir`.
- `--dry-run`: configuration loaded and templates rendered (same errors, same exit code) without writing anything.
- Logs on stderr: `-v` (debug), `-vv` (trace), `-q` (warn), `-qq` (error); otherwise `RUST_LOG` (default info).

## Example

```bash
SPRING_CLOUD_CONFIG_URI=http://config:8888 \
rsbct --spring-application-name my-app -a prod \
  --input-dir ./templates --output-dir ./out --clean-output
```
"#;

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use crate::cli::Cli;

    #[test]
    fn every_option_is_documented() {
        let doc = super::render();
        for arg in Cli::command().get_arguments() {
            if let Some(long) = arg.get_long()
                && long != "help-ai"
            {
                assert!(doc.contains(&format!("`--{long}`")), "--{long} missing");
            }
        }
    }

    #[test]
    fn the_extensions_are_documented() {
        let doc = super::render();
        for ext in ["get_config", "flatten", "calcul", "sha256", "include"] {
            assert!(doc.contains(ext), "{ext} missing");
        }
    }
}
