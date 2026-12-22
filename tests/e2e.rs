//! End-to-end tests: the binary runs on a fixtures folder and its output is
//! compared with the expected output.
//!
//! A case is a `tests/fixtures/<case>/` folder:
//! - `input/`: copied into a temporary folder used as the current folder
//!   (`application*` files, `templates/`...);
//! - `args` (optional): extra arguments, one per line. Without
//!   `--input-dir` / `--output-dir`, `templates` and `output` are used;
//! - `env` (optional): environment variables `KEY=value`, one per line (the
//!   environment is empty by default, as it is part of the configuration);
//! - `error`: the case must fail (exit code 1) with these lines on stderr; an
//!   `output/` folder present in `input/` must stay untouched;
//! - otherwise the case must succeed (exit code 0) and generate exactly
//!   `expected/`;
//! - `stderr` (optional): lines that must all appear on stderr (warnings of a
//!   successful case).
//!
//! `RSBCT_BLESS=1 cargo test --test e2e` writes the actual output into the
//! `expected/` folder of the successful cases: review it before committing.

// Test file: any I/O error must fail the test
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use assert_cmd::Command;

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// Non empty lines of an optional file of the case
fn read_lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path).map_or_else(
        |_| Vec::new(),
        |content| {
            content
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(str::to_string)
                .collect()
        },
    )
}

/// Copies `from` into `to`, except the top level folders `skip`
fn copy_dir(from: &Path, to: &Path, skip: &[&str]) {
    let walker = walkdir::WalkDir::new(from).into_iter().filter_entry(|e| {
        e.depth() != 1 || !skip.contains(&e.file_name().to_string_lossy().as_ref())
    });
    for entry in walker {
        let entry = entry.unwrap();
        let target = to.join(entry.path().strip_prefix(from).unwrap());
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target).unwrap();
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// Files of a folder: relative path -> content (bytes: binary copied files)
fn read_tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    if !dir.is_dir() {
        return BTreeMap::new();
    }
    walkdir::WalkDir::new(dir)
        .into_iter()
        .map(Result::unwrap)
        .filter(|e| e.file_type().is_file())
        .map(|e| {
            let name = e
                .path()
                .strip_prefix(dir)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            (name, fs::read(e.path()).unwrap())
        })
        .collect()
}

fn run_case(name: &str) {
    let case = fixtures_dir().join(name);
    run_dir(name, &case, &case.join("input"), &[]);
}

/// Runs the case described in `case`, with `input` as current folder (copied
/// without the `skip` folders)
fn run_dir(name: &str, case: &Path, input: &Path, skip: &[&str]) {
    let workdir = tempfile::tempdir().unwrap();
    copy_dir(input, workdir.path(), skip);

    let mut args = read_lines(&case.join("args"));
    if !args.iter().any(|a| a == "--input-dir") {
        args.extend(["--input-dir".to_string(), "templates".to_string()]);
    }
    if !args.iter().any(|a| a == "--output-dir") {
        args.extend(["--output-dir".to_string(), "output".to_string()]);
    }

    let mut cmd = Command::cargo_bin("rsbct").unwrap();
    cmd.current_dir(workdir.path()).env_clear().args(&args);
    // Coverage (cargo llvm-cov) of the binary runs
    if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", profile);
    }
    for line in read_lines(&case.join("env")) {
        let (key, value) = line.split_once('=').unwrap();
        cmd.env(key, value);
    }
    let output = cmd.output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);

    let expected_dir = case.join("expected");
    let error_lines = read_lines(&case.join("error"));
    let should_succeed = error_lines.is_empty();
    assert_eq!(
        output.status.code(),
        Some(i32::from(!should_succeed)),
        "[{name}] unexpected exit code, stderr:\n{stderr}"
    );

    for line in read_lines(&case.join("stderr")).iter().chain(&error_lines) {
        assert!(
            stderr.contains(line.as_str()),
            "[{name}] stderr does not contain: {line}\nstderr:\n{stderr}"
        );
    }

    if should_succeed {
        let actual = read_tree(&workdir.path().join("output"));
        if std::env::var_os("RSBCT_BLESS").is_some() {
            let _ = fs::remove_dir_all(&expected_dir);
            for (file, content) in &actual {
                let path = expected_dir.join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, content).unwrap();
            }
        }
        let expected = read_tree(&expected_dir);
        assert_eq!(
            actual.keys().collect::<Vec<_>>(),
            expected.keys().collect::<Vec<_>>(),
            "[{name}] different generated files"
        );
        for (file, content) in &expected {
            // Compared as text for a readable diff, then byte for byte
            assert_eq!(
                String::from_utf8_lossy(&actual[file]),
                String::from_utf8_lossy(content),
                "[{name}] content of {file}"
            );
            assert_eq!(&actual[file], content, "[{name}] bytes of {file}");
        }
    } else if input.join("output").is_dir() {
        // On error, the existing output folder is not touched
        assert_eq!(
            read_tree(&workdir.path().join("output")),
            read_tree(&input.join("output")),
            "[{name}] the output folder was modified"
        );
    }
}

/// `examples/` is a case of its own: its expected output is
/// `examples/expected/` (the local output `examples/output/` is ignored)
#[test]
fn repository_example() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    run_dir("examples", &examples, &examples, &["output", "expected"]);
}

/// Answers one request with a configuration. Returns the port and the request
/// line.
fn config_server(body: &'static str) -> (u16, Receiver<String>) {
    let (sender, receiver) = channel();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
        let _ = sender.send(lines.next().unwrap().unwrap());
        while !lines.next().unwrap().unwrap().is_empty() {}
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    (port, receiver)
}

/// Neither the credentials nor the values are logged, even at the highest
/// level and in the hexadecimal dumps of the HTTP client
#[test]
fn no_secret_in_the_logs() {
    let (port, _) = config_server(
        r#"{"propertySources":[{"name":"p","source":{"db.password":"VALUESECRET"}}]}"#,
    );
    let workdir = tempfile::tempdir().unwrap();
    fs::create_dir(workdir.path().join("templates")).unwrap();
    fs::write(workdir.path().join("templates/t"), "{{ db.password }}").unwrap();
    let uri = format!("http://user:URLSECRET@127.0.0.1:{port}");

    let run = |args: &[&str]| {
        let mut cmd = Command::cargo_bin("rsbct").unwrap();
        cmd.current_dir(workdir.path())
            .env_clear()
            .env("SPRING_CLOUD_CONFIG_URI", &uri)
            .env("RUST_LOG", "trace,ureq_proto::util=trace")
            .args(args);
        cmd.output().unwrap()
    };
    let output = run(&["-vv"]);
    let logs = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{logs}");
    assert_eq!(
        fs::read_to_string(workdir.path().join("output/t")).unwrap(),
        "VALUESECRET"
    );
    assert!(logs.contains("DEBUG ureq::run"), "{logs}");
    for secret in ["VALUESECRET", "URLSECRET", "ureq_proto::util"] {
        assert!(!logs.contains(secret), "{secret} in {logs}");
    }

    let help = run(&["--help"]);
    assert!(help.status.success());
    assert!(!String::from_utf8_lossy(&help.stdout).contains("URLSECRET"));
}

/// The profiles are sent without the spaces around them
#[test]
fn profiles_sent_to_the_config_server() {
    let (port, request) = config_server(r#"{"propertySources":[]}"#);
    let workdir = tempfile::tempdir().unwrap();
    fs::create_dir(workdir.path().join("templates")).unwrap();
    let output = Command::cargo_bin("rsbct")
        .unwrap()
        .current_dir(workdir.path())
        .env_clear()
        .env(
            "SPRING_CLOUD_CONFIG_URI",
            format!("http://127.0.0.1:{port}"),
        )
        .args(["-a", "dev, prod ,"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        request.recv().unwrap(),
        "GET /application/dev,prod HTTP/1.1"
    );
}

macro_rules! cases {
    ($($name:ident,)*) => {
        $(
            #[test]
            fn $name() {
                run_case(stringify!($name));
            }
        )*

        /// Every fixtures folder must have its test
        #[test]
        fn every_case_is_declared() {
            let declared = [$(stringify!($name)),*];
            for entry in fs::read_dir(fixtures_dir()).unwrap() {
                let name = entry.unwrap().file_name().to_string_lossy().to_string();
                assert!(declared.contains(&name.as_str()), "case {name} not declared");
            }
        }
    };
}

cases! {
    nominal,
    profiles_and_priorities,
    placeholder_resolution,
    large_indexes,
    clean_output,
    without_clean_output,
    error_missing_templates_folder,
    error_template_syntax,
    error_template_rendering,
    error_get_config_missing_key,
    error_invalid_yaml,
    error_unsafe_clean_output,
    multi_document_yaml,
    error_profile_expression,
    error_missing_placeholder_used,
    error_circular_reference_used,
    error_circular_include,
    error_same_input_and_output,
    output_inside_input,
    error_unresolved_secret_encoded,
    env_prefix,
    exclude_and_copy,
    error_several_templates_rendering,
    error_binary_file,
    dry_run,
    default_profile,
    empty_variables,
    lists_between_sources,
    nested_placeholder_key,
    multi_document_properties,
    yaml_merge_keys,
    byte_order_mark,
    profile_environment_variables,
    profile_active_profile_only,
}
