//! Spring Cloud Config client: one synchronous HTTP request
//! `GET <uri>/<application>/<profiles>[/<label>]`, with retry.

use std::collections::HashMap;
use std::fmt::Write;
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine;
use log::{debug, info, trace, warn};
use serde::Deserialize;
use serde_json::Value;
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

use crate::Options;
use crate::error::SccError;
use crate::redact::url_without_password;

/// Wait between two attempts: 1 s, then doubled, at most 4 s
const RETRY_FIRST_WAIT: Duration = Duration::from_secs(1);
const RETRY_MAX_WAIT: Duration = Duration::from_secs(4);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PropertySource {
    name: String,
    source: HashMap<String, Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Environment {
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    version: Option<String>,
    property_sources: Vec<PropertySource>,
}

/// Connection settings of the server
#[derive(Debug, Clone, Default)]
pub struct SccOptions {
    pub uri: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    /// Sent as `Authorization: Bearer <token>`, or in `token_header`
    pub token: Option<String>,
    pub token_header: Option<String>,
    pub label: Option<String>,
    pub insecure: bool,
    /// Timeout of each request
    pub timeout: Duration,
    /// Total duration during which transient errors are retried
    pub retry_duration: Duration,
}

/// Encodes a URL path segment. `,` is kept (list of profiles).
fn encode_segment(segment: &str) -> String {
    let mut encoded = String::new();
    for byte in segment.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'.'
            | b'_'
            | b'~'
            | b','
            | b'('
            | b')' => encoded.push(byte as char),
            _ => {
                let _ = write!(encoded, "%{byte:02X}");
            }
        }
    }
    encoded
}

/// URL without credentials, and the `user:password@` credentials if any
fn split_credentials(uri: &str) -> (String, Option<(String, String)>) {
    let Some(scheme_end) = uri.find("://").map(|i| i + 3) else {
        return (uri.to_string(), None);
    };
    let authority_end = uri[scheme_end..]
        .find(['/', '?', '#'])
        .map_or(uri.len(), |i| scheme_end + i);
    match uri[scheme_end..authority_end].rfind('@') {
        Some(at) => {
            let userinfo = &uri[scheme_end..scheme_end + at];
            let (user, password) = userinfo.split_once(':').unwrap_or((userinfo, ""));
            (
                format!("{}{}", &uri[..scheme_end], &uri[scheme_end + at + 1..]),
                Some((user.to_string(), password.to_string())),
            )
        }
        None => (uri.to_string(), None),
    }
}

/// `<uri>/<application>/<profiles>[/<label>]`: trailing `/` of the URI
/// accepted, encoded segments, `/` of the label replaced by `(_)` (Spring
/// convention)
fn config_url(base: &str, application: &str, profiles: &str, label: Option<&str>) -> String {
    let mut url = format!(
        "{}/{}/{}",
        base.trim_end_matches('/'),
        encode_segment(application),
        encode_segment(profiles)
    );
    if let Some(label) = label.filter(|l| !l.is_empty()) {
        url.push('/');
        url.push_str(&encode_segment(&label.replace('/', "(_)")));
    }
    url
}

/// Flattened response values: objects as `a.b`, arrays as `a[0]`, `null`
/// ignored
fn flatten_value(key: String, value: Value, into: &mut Vec<(String, String)>) {
    match value {
        Value::Null => trace!("{key}: null, ignored"),
        Value::Bool(b) => into.push((key, b.to_string())),
        Value::Number(n) => into.push((key, n.to_string())),
        Value::String(s) => into.push((key, s)),
        Value::Array(items) => {
            for (index, item) in items.into_iter().enumerate() {
                flatten_value(format!("{key}[{index}]"), item, into);
            }
        }
        Value::Object(map) => {
            for (sub, item) in map {
                flatten_value(format!("{key}.{sub}"), item, into);
            }
        }
    }
}

/// Merges the property sources: the first one of the list has the highest
/// priority (Spring convention)
fn merge_property_sources(
    sources: Vec<PropertySource>,
    show_overrides: bool,
) -> HashMap<String, String> {
    let mut config = HashMap::new();
    for source in sources.into_iter().rev() {
        debug!("{}: {} keys", source.name, source.source.len());
        let mut values = Vec::new();
        for (key, value) in source.source {
            flatten_value(key, value, &mut values);
        }
        super::merge_into(
            &mut config,
            values.into_iter().collect(),
            &source.name,
            show_overrides,
        );
    }
    config
}

/// Transient error: to retry
fn is_transient(result: &Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> bool {
    match result {
        Ok(response) => {
            let status = response.status().as_u16();
            status == 408 || status == 429 || status >= 500
        }
        Err(
            ureq::Error::Io(_)
            | ureq::Error::Timeout(_)
            | ureq::Error::HostNotFound
            | ureq::Error::ConnectionFailed,
        ) => true,
        Err(_) => false,
    }
}

fn fetch(scc: &SccOptions, url: &str) -> Result<Environment, SccError> {
    let (url, url_credentials) = split_credentials(url);
    let shown_url = url_without_password(&url).into_owned();

    let mut tls = TlsConfig::builder().root_certs(RootCerts::PlatformVerifier);
    if scc.insecure {
        warn!("TLS certificate verification of the Spring Cloud Config server is disabled");
        tls = tls.disable_verification(true);
    }
    let agent: Agent = Agent::config_builder()
        .timeout_global(Some(scc.timeout))
        .http_status_as_error(false)
        .tls_config(tls.build())
        .build()
        .into();

    let credentials = match (&scc.username, url_credentials) {
        (Some(user), _) => Some((user.clone(), scc.password.clone().unwrap_or_default())),
        (None, from_url) => from_url,
    };

    let started = Instant::now();
    let mut wait = RETRY_FIRST_WAIT;
    let mut attempt = 1;
    let response = loop {
        let mut request = agent.get(&url).header("Accept", "application/json");
        if let Some((user, password)) = &credentials {
            let encoded =
                base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
            request = request.header("Authorization", &format!("Basic {encoded}"));
        }
        if let Some(token) = &scc.token {
            request = match &scc.token_header {
                Some(header) => request.header(header.as_str(), token.as_str()),
                None => request.header("Authorization", &format!("Bearer {token}")),
            };
        }
        let result = request.call();
        if !is_transient(&result) || started.elapsed() + wait > scc.retry_duration {
            break result;
        }
        match &result {
            Ok(r) => warn!(
                "Attempt {attempt}: HTTP {} from {shown_url}, retrying in {wait:?}",
                r.status()
            ),
            Err(e) => warn!("Attempt {attempt}: {shown_url} ({e}), retrying in {wait:?}"),
        }
        thread::sleep(wait);
        wait = (wait * 2).min(RETRY_MAX_WAIT);
        attempt += 1;
    };

    let mut response = response.map_err(|source| SccError::Connection {
        url: shown_url.clone(),
        source: Box::new(source),
    })?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(SccError::Status {
            url: shown_url,
            status,
        });
    }
    response
        .body_mut()
        .read_json::<Environment>()
        .map_err(|source| SccError::InvalidResponse {
            url: shown_url,
            source: Box::new(source),
        })
}

pub(crate) fn load(options: &Options) -> Result<HashMap<String, String>, SccError> {
    let scc = &options.scc;
    let Some(base_url) = &scc.uri else {
        debug!("No Spring Cloud Config server (--spring-cloud-config-uri)");
        return Ok(HashMap::new());
    };
    let url = config_url(
        base_url,
        &options.spring_application_name,
        &options.active_profile,
        scc.label.as_deref(),
    );
    debug!(
        "Reading the configuration from {}",
        url_without_password(&url)
    );

    let environment = fetch(scc, &url)?;
    info!(
        "Spring Cloud Config {}: label {}, version {}, {} sources",
        url_without_password(&url),
        environment.label.as_deref().unwrap_or("-"),
        environment.version.as_deref().unwrap_or("-"),
        environment.property_sources.len()
    );
    Ok(merge_property_sources(
        environment.property_sources,
        options.show_overrides,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    #[test]
    fn url_building() {
        assert_eq!(
            config_url("http://h:8888/", "app", "dev,prod", Some("main")),
            "http://h:8888/app/dev,prod/main"
        );
        assert_eq!(
            config_url("http://h/config", "my app", "dev", Some("feature/x")),
            "http://h/config/my%20app/dev/feature(_)x"
        );
        assert_eq!(
            config_url("http://h", "app", "dev", None),
            "http://h/app/dev"
        );
        assert_eq!(
            config_url("http://h", "app", "dev", Some("")),
            "http://h/app/dev"
        );
    }

    #[test]
    fn credentials_in_url() {
        assert_eq!(
            split_credentials("https://u:p@w@h:1/x"),
            (
                "https://h:1/x".to_string(),
                Some(("u".to_string(), "p@w".to_string()))
            )
        );
        assert_eq!(
            split_credentials("http://h/a@b"),
            ("http://h/a@b".to_string(), None)
        );
    }

    #[test]
    fn flattened_values_and_null_ignored() {
        let source = serde_json::json!({
            "s": "v", "n": 1.5, "b": true, "nul": null,
            "liste": ["a", {"k": "x"}], "obj": {"a": {"b": 2}}
        });
        let Value::Object(map) = source else {
            unreachable!()
        };
        let merged = merge_property_sources(
            vec![PropertySource {
                name: "test".to_string(),
                source: map.into_iter().collect(),
            }],
            false,
        );
        let expected: HashMap<String, String> = [
            ("s", "v"),
            ("n", "1.5"),
            ("b", "true"),
            ("liste[0]", "a"),
            ("liste[1].k", "x"),
            ("obj.a.b", "2"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        assert_eq!(merged, expected);
    }

    #[test]
    fn first_source_wins() {
        let source = |name: &str, value: &str| PropertySource {
            name: name.to_string(),
            source: HashMap::from([("k".to_string(), Value::String(value.to_string()))]),
        };
        let merged =
            merge_property_sources(vec![source("prod", "p"), source("default", "d")], false);
        assert_eq!(merged["k"], "p");
    }

    /// Test HTTP server: answers the requests in order with (status, body)
    /// and returns the received requests (request line + headers)
    fn serve(responses: Vec<(u16, &'static str)>) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request = String::new();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    request.push_str(&line);
                }
                let _ = sender.send(request);
                write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        (url, receiver)
    }

    fn options(uri: &str) -> SccOptions {
        SccOptions {
            uri: Some(uri.to_string()),
            timeout: Duration::from_secs(2),
            retry_duration: Duration::from_secs(5),
            ..SccOptions::default()
        }
    }

    const BODY: &str = r#"{"name":"app","profiles":["dev"],"label":"main","version":"abc",
        "propertySources":[{"name":"app-dev.yml","source":{"url":"dev","port":8080}},
                           {"name":"app.yml","source":{"url":"default","name":"app"}}]}"#;

    #[test]
    fn response_200_and_basic_auth() {
        let (url, requests) = serve(vec![(200, BODY)]);
        let mut scc = options(&url);
        scc.username = Some("user".to_string());
        scc.password = Some("secret".to_string());
        let env = fetch(&scc, &format!("{url}/app/dev")).unwrap();
        let merged = merge_property_sources(env.property_sources, false);
        assert_eq!(merged["url"], "dev");
        assert_eq!(merged["port"], "8080");
        assert_eq!(merged["name"], "app");
        let request = requests.recv().unwrap();
        assert!(request.starts_with("GET /app/dev HTTP/1.1"), "{request}");
        // base64("user:secret")
        assert!(request.contains("Basic dXNlcjpzZWNyZXQ="), "{request}");
    }

    #[test]
    fn bearer_token_or_custom_header() {
        let (url, requests) = serve(vec![(200, BODY), (200, BODY)]);
        let mut scc = options(&url);
        scc.token = Some("token".to_string());
        fetch(&scc, &format!("{url}/a/b")).unwrap();
        assert!(requests.recv().unwrap().contains("Bearer token"));
        scc.token_header = Some("X-Config-Token".to_string());
        fetch(&scc, &format!("{url}/a/b")).unwrap();
        let request = requests.recv().unwrap().to_lowercase();
        assert!(request.contains("x-config-token: token"), "{request}");
    }

    #[test]
    fn url_credentials_as_basic_auth() {
        let (url, requests) = serve(vec![(200, BODY)]);
        let with_credentials = url.replace("http://", "http://user:secret@");
        fetch(&options(&url), &format!("{with_credentials}/a/b")).unwrap();
        assert!(requests.recv().unwrap().contains("Basic dXNlcjpzZWNyZXQ="));
    }

    #[test]
    fn errors_401_404_and_invalid_json() {
        let (url, _requests) = serve(vec![(401, ""), (404, ""), (200, "not json")]);
        let scc = options(&url);
        let err = fetch(&scc, &format!("{url}/a/b")).unwrap_err().to_string();
        assert!(err.contains("access denied (HTTP 401"), "{err}");
        let err = fetch(&scc, &format!("{url}/a/b")).unwrap_err().to_string();
        assert!(err.contains("configuration not found (HTTP 404"), "{err}");
        let err = fetch(&scc, &format!("{url}/a/b")).unwrap_err().to_string();
        assert!(
            err.contains("is not a valid Spring Cloud Config JSON"),
            "{err}"
        );
    }

    #[test]
    fn retry_on_server_error() {
        let (url, requests) = serve(vec![(503, ""), (200, BODY)]);
        let env = fetch(&options(&url), &format!("{url}/a/b")).unwrap();
        assert_eq!(env.property_sources.len(), 2);
        assert_eq!(requests.iter().take(2).count(), 2);
    }

    #[test]
    fn no_retry_after_the_duration() {
        let (url, _requests) = serve(vec![(503, "")]);
        let mut scc = options(&url);
        scc.retry_duration = Duration::ZERO;
        let err = fetch(&scc, &format!("{url}/a/b")).unwrap_err().to_string();
        assert!(err.contains("503"), "{err}");
    }

    #[test]
    fn unreachable_server() {
        // Closed port: connection error, password absent from the message
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let mut scc = options("x");
        scc.retry_duration = Duration::ZERO;
        let err = fetch(&scc, &format!("http://u:secret@127.0.0.1:{port}/a/b")).unwrap_err();
        let message = crate::format_error_chain(&err);
        assert!(
            message.contains("cannot connect to http://127.0.0.1"),
            "{message}"
        );
        assert!(!message.contains("secret"), "{message}");
    }
}
