# Contributing to rsbct

Thanks for your interest! Bug reports, ideas and pull requests are welcome.

## Before you start

- For a bug, open an issue with the command, a minimal configuration and template, and the output (`-v` for debug logs; **remove any secret**: values are masked by default, unless you used `--show-values`).
- For a new feature or a behaviour change, open an issue first to discuss it.
- Security issues: do not open a public issue, see [SECURITY.md](SECURITY.md).

## Development setup

You need Rust 1.99 or later (`rustup update`).

```bash
cargo build
cargo run -- --help
cargo test                                   # unit and end-to-end tests
cargo fmt --all
cargo clippy --all-targets --locked -- -D warnings
cargo deny check                             # cargo install --locked cargo-deny
```

The CI runs the same checks on each pull request, plus a build for Windows, macOS and Linux musl, and the tests with the minimum supported Rust version.

Dependencies are updated by Dependabot (`.github/dependabot.yml`): one grouped pull request per week for the minor and patch updates of the crates, one for the GitHub Actions (pinned by commit SHA), and an immediate one for a security fix. The *Security audit* workflow checks `Cargo.lock` against the RustSec database every day and opens an issue labelled `security` when a dependency is affected.

## Code organisation

| Module | Role |
| :--- | :--- |
| `src/main.rs` | Thin binary: parses the command line, sets up the logs, calls `run`, prints the error (single exit point) |
| `src/cli/` | Command line (clap): options, environment variables; `logging.rs`; `ai_help.rs` generates `--help-ai` from clap |
| `src/lib.rs` | `Options` and `run`: load -> merge -> resolve -> generate |
| `src/config/` | Configuration sources and merge: `local/` (`properties.rs`, `yaml.rs`), `env.rs`, `scc.rs` (Spring Cloud Config client), `resolver.rs` (`${...}` placeholders) |
| `src/template/` | Generation: `engine.rs` (the steps: read, render, write), `context.rs` (`get_config`, unresolved keys), `tree.rs` (flat keys to nested objects), `input.rs` and `glob.rs` (files to render or copy), `include.rs`, `render.rs`, `output.rs`, `ext/` (functions and filters: `calcul`, `flatten`, `sha256`...) |
| `src/redact.rs` | Masks values and passwords in logs |
| `src/error.rs` | Typed errors per domain, propagated with `?` up to `main` |

Conventions:

- No `unwrap` / `expect` / `panic` outside tests (enforced by clippy): errors are typed in `src/error.rs` and go up to `main`.
- Never log a configuration value without `redact::shown`.
- Code, comments, logs and messages in English.

## Tests

- **Unit tests** live next to the code (`#[cfg(test)]`).
- **End-to-end tests** (`tests/e2e.rs`) run the binary on each folder of `tests/fixtures/<case>/` and compare the output with its `expected/` folder (or, for a failing case, the exit code and the lines of its `error` file). The format of a case is described at the top of `tests/e2e.rs`. To add a case: create the folder, declare it in `cases!`, generate the expected output with `RSBCT_BLESS=1 cargo test --test e2e` and **review it** before committing.
- `examples/` is also an end-to-end case.

Every bug fix or feature should come with a test.

## Pull requests

- One topic per pull request, with a description of the why.
- Update `README.md` (user documentation), `--help-ai` (`src/cli/ai_help.rs`) when behaviour changes, and the `[Unreleased]` section of `CHANGELOG.md`.
- The CI must be green.

## Releasing (maintainers)

The version lives in `Cargo.toml` and is managed with [cargo-release](https://github.com/crate-ci/cargo-release) (`release.toml`):

```bash
cargo install --locked cargo-release
cargo release 1.2.0            # dry run
cargo release 1.2.0 --execute  # bumps Cargo.toml, dates the CHANGELOG, commits, tags, pushes
```

The tag triggers the release workflow: it checks that the tag matches `Cargo.toml`, builds the binaries for every target, and publishes a GitHub release with `SHA256SUMS` and the notes of the version taken from `CHANGELOG.md`. A tag with a pre-release suffix (`1.2.0-rc.1`) gives a pre-release.
