# rsbct — Spring Boot configuration templater

[![CI](https://github.com/Eric-D/rsbct/actions/workflows/ci.yml/badge.svg)](https://github.com/Eric-D/rsbct/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Eric-D/rsbct?include_prereleases&sort=semver)](https://github.com/Eric-D/rsbct/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

`rsbct` (Rust Spring Boot Client Templater) renders a folder of [Tera](https://github.com/Keats/tera) templates with the configuration a Spring Boot application would see: `application*.properties` / `.yml` / `.yaml` files with profiles, environment variables and a **Spring Cloud Config** server, merged and `${placeholder}`-resolved the Spring way.

Typical use: generate Kubernetes manifests, nginx or Helm values, scripts or any configuration file from the same configuration as your Spring services, in a CI job or a container entrypoint. A single static binary, no JVM.

## Installation

**Prebuilt binaries** for Linux (x86_64 and ARM64, static binaries that run on every distribution), macOS (Intel and Apple Silicon) and Windows are attached to each [release](https://github.com/Eric-D/rsbct/releases), with a `SHA256SUMS` file:

```bash
VERSION=1.0.0
curl -LO https://github.com/Eric-D/rsbct/releases/download/$VERSION/rsbct-$VERSION-x86_64-unknown-linux-musl
curl -LO https://github.com/Eric-D/rsbct/releases/download/$VERSION/SHA256SUMS
sha256sum --ignore-missing -c SHA256SUMS
install -m 755 rsbct-$VERSION-x86_64-unknown-linux-musl /usr/local/bin/rsbct
```

**From source** (Rust 1.99 or later):

```bash
cargo install --locked --git https://github.com/Eric-D/rsbct
```

## Quick start

```yaml
# application.yml
app:
  name: catalog
  port: 8080
datasource:
  host: ${DB_HOST:localhost}
backends:
  - name: api
    port: 8081
  - name: admin
    port: 8082
```

```properties
# application-prod.properties
datasource.host=db.prod.internal
```

```jinja
{# templates/nginx/upstreams.conf #}
{% for backend in backends -%}
upstream {{ app.name }}-{{ backend.name }} {
    server 127.0.0.1:{{ backend.port }};
}
{% endfor -%}
# database: {{ datasource.host }}
```

```console
$ rsbct --active-profile prod
[INFO  rsbct::config::local] Local files: application.yml, application-prod.properties
[INFO  rsbct] Configuration loaded: 8 keys
[INFO  rsbct::template::engine] 1 file(s) generated, 0 copied in ./output
$ cat output/nginx/upstreams.conf
upstream catalog-api {
    server 127.0.0.1:8081;
}
upstream catalog-admin {
    server 127.0.0.1:8082;
}
# database: db.prod.internal
```

Every file of `templates/` is rendered to the same relative path in `output/`. A complete example (Kubernetes `Deployment` with a heap computed from the pod memory limit, includes, expected output) is in [`examples/`](examples/).

`rsbct --help` lists the options; `rsbct --help-ai` prints a complete Markdown reference, handy for AI agents writing templates.

## Configuration sources

Sources are merged in this order, the last one wins:

1. **Local files** of `--config-dir` (default: current folder), from the lowest to the highest priority, as Spring Cloud Config does: `application`, `application-<app>`, then for each active profile (the last one wins) `application-<profile>` and `application-<app>-<profile>`, where `<app>` is `--spring-application-name` (with the default name `application`, only `application` and `application-<profile>`). For a given name, `.yml`, `.yaml` then `.properties` are read in this order (`.properties` wins, as in Spring Boot). Missing files are ignored.
   - YAML files may contain several documents separated by `---`, applied in order. A document with `spring.config.activate.on-profile` (a value, a list or an expression with `!`, `&`, `|` and parentheses) only applies when one of its profiles is active. Decimal numbers keep their original writing (`1.10` stays `1.10`). Merge keys (`<<: *base`) are supported.
   - `.properties` files follow the Java format: `#` / `!` comments, `=`, `:` or space separator, `\` line continuation, `\t` `\n` `\uXXXX` escapes. `#---` (or `!---`) separates documents, with the same `on-profile` rules as in YAML.
2. **Environment variables**, all of them or only those starting with `--env-prefix` (the name is kept: `APP_URL` stays `{{ APP_URL }}`).
3. **Spring Cloud Config**, when `--spring-cloud-config-uri` is set: `GET <uri>/<app>/<profiles>[/<label>]`, with Basic auth or a token. Arrays and objects of the response are flattened (`a[0]`, `a.b`), `null` values are ignored. Transient errors (connection, timeout, HTTP 5xx / 408 / 429) are retried.

### Lists

`hosts[0].name` and `hosts.0.name` are the same key. When several sources define the same list, the last one **replaces the whole list**, as in Spring Boot:

| `application.yml` | `application-prod` | Result |
| :--- | :--- | :--- |
| `l: [a, b, c]` | `l: [x]` or `l[0]=x` | `[x]` |
| `l: [a, b, c]` | `l: []` | `[]` |
| `l: [a, b, c]` | `l.1=x` | `[a, x, c]`: the dotted form only overrides one item |

### Placeholders `${...}`

Values from files and Spring Cloud Config can reference other keys, as in Spring:

```properties
url=http://${host:localhost}:${port:8080}/${app.name}
heap=${missing:${default.heap}-suffix}
doc=\\${not.a.placeholder}
data.dir=${HOME}/data
db.url=${db.${env:dev}.url}
```

- The default value comes after `:` and may itself contain placeholders (`heap`).
- The key may contain placeholders too (`db.url` reads `db.dev.url` when `env` is not set).
- `\${` gives a literal `${` (`doc` is `${not.a.placeholder}`). In a `.properties` file `\` is itself an escape character: write `\\${` (in YAML, unquoted or single-quoted: `\${`).
- Environment variables can be referenced (`data.dir`), but their own values are taken as is (a variable containing `${...}`, such as `PS1`, is left untouched).
- A missing key without default, or a circular reference, makes the key **unresolved**: a warning if no template uses it, a **blocking error** if its value ends up in a generated file (even encoded: `b64_encode`, `sha256`…) or is read by `get_config`. Limit: an unresolved value only tested in a condition (`{% if x == "a" %}`) without being written is not detected.

## Command line

Every option can also be set with an environment variable: the **Spring name** when Spring has one (`SPRING_PROFILES_ACTIVE`, `SPRING_CLOUD_CONFIG_URI`…), otherwise `RSBCT_<OPTION>`. The command line wins over the variable. Boolean options are enabled without value (`--dry-run`) or with their variable set to `true` (or `1`). An empty variable is the same as no variable.

**Spring configuration**

| Option | Env variable | Default | Description |
| :--- | :--- | :--- | :--- |
| `-a`, `--active-profile` | `SPRING_PROFILES_ACTIVE` (or `ACTIVE_PROFILE`) | `default` | Active profile(s), comma separated |
| `--spring-application-name` | `SPRING_APPLICATION_NAME` | `application` | Application name: `application-<app>*` files and Spring Cloud Config path |
| `--config-dir` | `RSBCT_CONFIG_DIR` | `.` | Folder of the `application*.properties` / `.yml` / `.yaml` files |
| `--env-prefix` | `RSBCT_ENV_PREFIX` | *(none)* | Only reads the environment variables starting with this prefix |

**Spring Cloud Config**

| Option | Env variable | Default | Description |
| :--- | :--- | :--- | :--- |
| `--spring-cloud-config-uri` | `SPRING_CLOUD_CONFIG_URI` | *(none)* | Server URL; without it, local configuration only |
| `--spring-cloud-config-username` | `SPRING_CLOUD_CONFIG_USERNAME` | *(none)* | User (Basic auth) |
| `--spring-cloud-config-password` | `SPRING_CLOUD_CONFIG_PASSWORD` | *(none)* | Password. Credentials may also be in the URL (`https://user:password@host`) |
| `--spring-cloud-config-token` | `SPRING_CLOUD_CONFIG_TOKEN` | *(none)* | Token, sent as `Authorization: Bearer <token>` |
| `--spring-cloud-config-token-header` | `RSBCT_SPRING_CLOUD_CONFIG_TOKEN_HEADER` | *(none)* | Header carrying the token instead (e.g. `X-Config-Token`). Without it, the token replaces the user and password (both use `Authorization`) |
| `--label` | `SPRING_CLOUD_CONFIG_LABEL` | *(none)* | Label (branch / tag, `feature/x` accepted); without it, the server default |
| `--spring-cloud-config-timeout` | `RSBCT_SPRING_CLOUD_CONFIG_TIMEOUT` | `5` | Timeout of each request, in seconds |
| `--spring-cloud-config-retry-duration` | `RSBCT_SPRING_CLOUD_CONFIG_RETRY_DURATION` | `15` | How long transient errors are retried, in seconds (`0`: no retry) |
| `-k`, `--insecure` | `RSBCT_INSECURE` | `false` | Does not check the TLS certificate of the server |

**Templates and output**

| Option | Env variable | Default | Description |
| :--- | :--- | :--- | :--- |
| `--input-dir` | `RSBCT_INPUT_DIR` | `templates` | Templates folder |
| `--output-dir` | `RSBCT_OUTPUT_DIR` | `./output` | Output folder |
| `--exclude` | `RSBCT_EXCLUDE` | *(none)* | Glob of the files never generated (e.g. included partials `_partials/**`). Repeatable or comma separated |
| `--copy` | `RSBCT_COPY` | *(none)* | Glob of the files copied as is, without rendering (e.g. `*.png`, `helm/`). Repeatable or comma separated |
| `--clean-output` | `RSBCT_CLEAN_OUTPUT` | `false` | Empties the output folder before writing (the folder itself is kept: it may be a mounted volume). Refused for `/`, the home folder, the current folder (or a parent) and a folder containing the templates |
| `--dry-run` | `RSBCT_DRY_RUN` | `false` | Loads the configuration and renders every template without writing anything: lists the files that would be generated |

**Logs and help**

| Option | Env variable | Default | Description |
| :--- | :--- | :--- | :--- |
| `-v`, `--verbose` | - | - | More logs: `-v` (debug), `-vv` (trace). Without `-v` / `-q`, `RUST_LOG` applies (default `info`) |
| `-q`, `--quiet` | - | - | Fewer logs: `-q` (warnings and errors), `-qq` (errors only) |
| `--show-overrides` | `RSBCT_SHOW_OVERRIDES` | `false` | Logs the keys overridden while merging the sources |
| `--show-values` | `RSBCT_SHOW_VALUES` | `false` | Shows the configuration values in the logs (masked as `****` otherwise) |
| `--help-ai` | - | - | Prints a complete Markdown reference for AI agents, then exits |

### Examples

```bash
# Local configuration only
rsbct --active-profile dev

# Spring Cloud Config server
rsbct --spring-cloud-config-uri http://config-server:8888 \
  --spring-application-name my-app --active-profile prod

# Environment variables, e.g. in a CI job
export SPRING_CLOUD_CONFIG_URI=http://localhost:8888 SPRING_APPLICATION_NAME=my-app SPRING_PROFILES_ACTIVE=prod
rsbct

# Custom folders, partials and binary files
rsbct --input-dir ./my-templates --output-dir /etc/my-app --clean-output \
  --exclude "_partials/**" --copy "*.png,*.jks" --copy helm/

# Check the templates without writing anything
rsbct --dry-run -q
```

**Template files**: all files of the templates folder are templates (UTF-8 text), generated at the same relative path in the output folder, **with the permissions of the template** (an executable script stays executable). `--exclude` files are never generated but can still be used by `{% include %}`; `--copy` files are copied byte for byte (images, keystores, a Helm chart or a workflow already containing `{{ }}`). Globs: `*` and `?` do not cross `/`, `**` matches sub-folders, a pattern without `/` applies to the file name in every folder (`*.png`), `folder/` means its whole content. Symbolic links are ignored (warning). An output folder located inside the templates folder is ignored too; the same folder for both is an error.

By default the output folder is not emptied: generated files are overwritten, the other files are kept.

## Templates

Templates use [Tera 2](https://github.com/Keats/tera) (a Jinja2-like syntax). The configuration keys become nested objects: `server.port=8080` gives `{{ server.port }}`, `hosts[0].name=a` or `hosts.0.name=a` gives `{{ hosts[0].name }}`. Every value is a string.

- List index: `{{ hosts[0].name }}` (`hosts.0.name` is a syntax error).
- Missing key: error. For an optional key: `{{ a?.b?.c }}`, `{{ a?.b | default(value="x") }}`, `{% if a.b is defined %}`.
- Keys that are not identifiers (e.g. with `-`): `{{ a['b-c'].d }}` or `get_config`.
- Lists are **compacted**: items keep the order of their indexes but holes are removed. `err.codes.404=NotFound` and `err.codes.500=Error` give `err.codes == ["NotFound", "Error"]`; the original key stays available with `get_config(value="err.codes.404")`.
- Conflict `x=1` and `x.y=2`: `x` is `"1"` and `x.y` is only available through `get_config` (warning).
- Autoescape is disabled: the output is raw.

### Extensions

**`get_config`**: raw value of a flat key, an error if it does not exist.

```jinja
{{ get_config(value="database.password") }}
{{ "server.port" | get_config }}
```

**`flatten`**: an object as `{ "flat.path": value }`.

```jinja
{% for k, v in flatten(key="app.settings", suffix="_url") %}
{{ k }} = {{ v }}
{% endfor %}
```

`key`: root of the object (dotted path, whole configuration by default); `suffix`: suffix removed from the keys; `keep_null` (default `false`); `source` / `value`: object to flatten instead of the configuration.

**`calcul`**: arithmetic, with byte units.

```jinja
{{ "1 + 1" | calcul }}                         -> 2
{{ "7 / 2" | calcul }}                         -> 3.5   (always floats)
{{ "1g - 512m" | calcul }}                     -> 512m  (byte units, base 1024)
{{ "1g / 512m" | calcul }}                     -> 2     (ratio of two quantities)
{{ "floor(1168113664b * 0.75)" | calcul }}     -> 876085248b
{{ "sqrt(16) + max(1, 3)" | calcul }}          -> 7
{{ "invalid" | calcul(default=true) }}         -> invalid
{{ "invalid" | calcul(default=0) }}            -> 0
```

- [exmex](https://docs.rs/exmex) engine: `+ - * / ^` and parentheses, `floor round ceil trunc abs sqrt cbrt exp ln log10 log2 signum sin cos tan…`, `min(a, b)` and `max(a, b)` (two arguments), constants `pi` (or `PI`) and `e`. The unary minus comes before the power: `-2^2` is `4`.
- Units: `b`, `k|kb|kib`, `m|mb|mib`, `g|gb|gib`, `t|tb|tib`; the result is expressed in the smallest unit present. A number without unit added to a quantity counts as bytes. The ratio of two quantities is a number; multiplying two quantities, dividing a number by a quantity or applying `^`, `sqrt`, `ln`… to a quantity is an error.
- Not supported (error, or the `default` value): `%`, comparisons, `&& || !`, `if(...)`, scientific notation (`1.5e3`), `min` / `max` with more than two arguments. An infinite result (`1 / 0`) is an error.

**`sha256`**: hexadecimal SHA-256 digest, `{{ "secret" | sha256 }}` or `{{ sha256(value="secret") }}`.

**Includes**: paths relative to the current template first, then to the templates folder (a leading `/` forces the latter), `../` accepted inside the templates folder; lists and `ignore missing` are supported.

```jinja
{% include "partials/header.html" %}
{% include ["custom/header.html", "header.html"] %}   {# first existing one #}
{% include "optional.html" ignore missing %}
```

**Also available**: `get_env(name="X", default="d")`, test `is matching(pat="regex")`, and from [tera-contrib](https://github.com/Keats/tera): `date`, `now()`, `slugify`, `urlencode`, `urlencode_strict`, `json_encode`, `filesizeformat`, `striptags`, `spaceless`, `b64_encode`, `b64_decode`, `format`, `get_random`, `shuffle`, tests `before` / `after`.

## Errors

Any blocking error is printed with its causes and the program exits with code `1`. Every template is rendered in memory **before** anything is written: if one fails, every error is listed and nothing is written (the output folder is neither created nor emptied).

| Situation | Behaviour |
| :--- | :--- |
| Missing or unreadable templates folder | Error |
| Template syntax or rendering error (unknown variable, missing include, invalid `calcul`…) | Error with the template name and the cause; **every** failing template is listed |
| Binary file in the templates folder | Error suggesting `--copy` |
| `get_config` on a missing key | Error |
| Missing `application*` file | Ignored (files read are summarised at `info` level, details with `-v`) |
| Unreadable `application*` file, invalid YAML or invalid `on-profile` expression | Error |
| Spring Cloud Config unreachable, `401` / `403`, `404`, invalid JSON | Error with the cause (after the retries for transient errors) |
| Output folder or file not writable | Error with the path |
| Same folder for `--input-dir` and `--output-dir` | Error, nothing is written |
| `--clean-output` on a dangerous folder | Error, nothing is deleted |
| Missing `${key}` without default or circular reference, **used** by a template | Error with the key and the reason (`a -> b -> a` for a cycle) |
| Missing `${key}` or circular reference **not used** | Warning |

## Security

The configuration often holds secrets (passwords, CI tokens):

- Configuration **values** are never written to the logs, whatever the level (`-vv`, `--show-overrides`): only keys appear, values are replaced by `****`, including in the error messages; the traffic with the Spring Cloud Config server is never dumped. `--show-values` shows them; keep it for a local machine, never in a CI with public logs.
- The password of a Spring Cloud Config URL (`https://user:password@host`) is always masked in logs, error messages and `--help`.
- Prefer the `SPRING_CLOUD_CONFIG_PASSWORD` variable to the `--spring-cloud-config-password` option, visible to every user of the machine (`ps`).
- By default **every** environment variable is part of the configuration (in CI: job tokens, etc.). `--env-prefix APP_` restricts them to `APP_*`. This is not a protection against an untrusted template: `get_env(name="X")` reads any variable.

The dependencies are checked every day against the [RustSec](https://rustsec.org/) advisory database, and kept up to date by Dependabot (security fixes are proposed immediately). Each release comes with a CycloneDX SBOM (`rsbct-<version>.cdx.json`) listing the crates built into the binary, for your own vulnerability scanners (Trivy, Grype…).

To report a vulnerability, see [SECURITY.md](SECURITY.md).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for the development setup, the tests and the release process, and [CHANGELOG.md](CHANGELOG.md) for the changes of each version.

## License

[MIT](LICENSE)
