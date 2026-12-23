# Changelog

All notable changes to this project are documented in this file.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.1.0] - 2026-12-23

### Configuration sources

- A list defined by several sources is replaced as a whole by the last one, as in Spring Boot: `[a, b, c]` then `[x]` gives `[x]`, `[]` gives an empty list. The dotted form `l.1=x` overrides a single item.
- `hosts[0].name` and `hosts.0.name` are the same key in every source, in the placeholders and in `get_config`: a `.properties` file reliably overrides the list of a YAML file.
- Placeholders inside the key of a placeholder: `${db.${env:dev}.url}`.
- `.properties` files with several documents (`#---`), restricted to some profiles with `spring.config.activate.on-profile`.
- YAML merge keys (`<<: *base`).
- The byte order mark at the start of a configuration file is ignored.
- Keys mixing indexes and names (`x.0` and `x.foo`) always give an object.
- Spring Cloud Config: the token wins over the user and password when both would use the `Authorization` header (warning), and the spaces around the profiles are not sent (`-a "dev, prod"`).
- An empty environment variable is the same as no variable (`SPRING_CLOUD_CONFIG_URI=`), and the boolean variables accept `1` / `0`.

### Templates

- An unresolved `${...}` value is a blocking error even when a filter transforms it (`b64_encode`, `sha256`, `urlencode`, `slugify`, `calcul`, `length`, `truncate`…), for instance in a Kubernetes `Secret`.
- `../` accepted in the `include` paths, inside the templates folder; the `include` tags of `raw` blocks and comments are left as is.
- `calcul` takes the units into account: the ratio of two quantities is a number (`1g / 512m` gives `2`), an operation without meaning (`1g * 1g`) is an error, and `.5g` is accepted.
- Circular includes are reported with their chain, and a valid template is no longer listed as invalid because of an error in another one.

### Generation

- `--clean-output` empties the output folder instead of deleting it: it works on a mounted volume, or when the parent folder is read-only.
- An output folder inside `--input-dir` is not read as templates (`--input-dir .`); the same folder for both is refused.

### Security

- The requests and responses exchanged with the Spring Cloud Config server are never logged, even with `-vv` or `RUST_LOG=trace`: their dump contained the credentials and the values.
- Configuration values are masked in the errors of `calcul`, `int`, `float` and `date`.
- `--help` does not show the value of `SPRING_CLOUD_CONFIG_URI`, which may contain a password.

### Distribution

- Linux binaries are now static musl builds only (x86_64 and ARM64): they run on every distribution, whatever its glibc version.

## [1.0.0] - 2026-12-15

First release.

### Configuration sources

- Local `application*.properties`, `.yml` and `.yaml` files of `--config-dir`, read and merged in the Spring Cloud Config order: `application`, `application-<app>`, then `application-<profile>` and `application-<app>-<profile>` for each active profile; `.properties` wins over YAML for a given name.
- Multi-document YAML, with `spring.config.activate.on-profile` values, lists and expressions (`!`, `&`, `|`, parentheses). Numbers keep their original writing (`1.10` stays `1.10`).
- `.properties` files in the Java / Spring Boot format: `#` / `!` comments, `=`, `:` or space separator, `\` line continuation, `\t` `\n` `\uXXXX` escapes.
- Environment variables, all of them or only those starting with `--env-prefix`.
- Spring Cloud Config client: application, profiles and label (`feature/x` supported), Basic authentication (options or credentials in the URL), token authentication (`Authorization: Bearer` or a custom header), timeout and retry of transient errors (connection, timeout, HTTP 5xx / 408 / 429), arrays and objects of the response flattened, `-k` / `--insecure`.
- Profiles from `--active-profile`, `SPRING_PROFILES_ACTIVE` or `ACTIVE_PROFILE` (default `default`).

### Placeholders

- `${key}` and `${key:default}` resolved recursively, as in Spring, with nested defaults (`${a:${b}-x}`), several placeholders per value and `\${` for a literal `${`.
- Environment variables can be referenced; their own values are taken as is.
- A missing key without default or a circular reference is reported as a warning, and becomes a blocking error only when a template uses it (with the key and the reason, e.g. the cycle `a -> b -> a`).

### Templates

- [Tera 2](https://github.com/Keats/tera) templates (Jinja2-like syntax); configuration keys exposed as nested objects and lists (`{{ server.port }}`, `{{ hosts[0].name }}`).
- `get_config` filter and function for the raw value of a flat key.
- `flatten` function: an object as `{ "flat.path": value }`.
- `calcul` filter: arithmetic with byte units (`"1g - 512m" | calcul` gives `512m`), `floor`, `round`, `min`, `max`, `sqrt`… and a `default` on error.
- `sha256` filter and function.
- Includes relative to the current template, lists of candidates (`{% include ["a", "b"] %}`) and `ignore missing`.
- `get_env` function, `matching` regex test, and the `date`, `now`, `slugify`, `urlencode`, `json_encode`, `filesizeformat`, `b64_encode`… filters of tera-contrib.

### Generation

- Every file of `--input-dir` rendered to the same relative path in `--output-dir`, with the permissions of its template.
- `--exclude` (files never generated, e.g. partials) and `--copy` (files copied as is, e.g. binaries) glob patterns.
- Every template rendered in memory before anything is written: on error, every failing template is listed and nothing is written.
- `--clean-output`, refused on dangerous folders (`/`, home, current folder or a parent, folder containing the templates).
- `--dry-run` to check the configuration and the templates without writing anything.

### Command line and logs

- Every option available as an environment variable: the Spring name when there is one, otherwise `RSBCT_<OPTION>`.
- `-v` / `-q` log levels, `--show-overrides` to log the keys overridden while merging.
- Configuration values masked (`****`) in every log, unless `--show-values`; the password of a Spring Cloud Config URL always masked.
- Explicit error messages with their causes, exit code `1` on any blocking error.
- `--help-ai`: a complete Markdown reference for AI agents.

### Distribution

- Binaries for Linux x86_64 / ARM64 (glibc and static musl), macOS x86_64 / ARM64 and Windows x86_64, with a `SHA256SUMS` file and a CycloneDX SBOM.

[Unreleased]: https://github.com/Eric-D/rsbct/compare/1.1.0...HEAD
[1.1.0]: https://github.com/Eric-D/rsbct/releases/tag/1.1.0
[1.0.0]: https://github.com/Eric-D/rsbct/releases/tag/1.0.0
