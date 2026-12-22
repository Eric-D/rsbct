//! Masks configuration values in the logs: the configuration holds secrets
//! (passwords, CI tokens). Values are only shown with `--show-values`.

use std::borrow::Cow;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

/// Replaces a masked value
pub(crate) const MASK: &str = "****";

static SHOW_VALUES: AtomicBool = AtomicBool::new(false);

/// Shows the values in the logs (`--show-values`)
pub(crate) fn set_show_values(show: bool) {
    SHOW_VALUES.store(show, Ordering::Relaxed);
}

/// `--show-values` is set
pub(crate) fn show_values() -> bool {
    SHOW_VALUES.load(Ordering::Relaxed)
}

/// Value to write in a log: masked unless `--show-values`
pub(crate) fn shown(value: &str) -> &str {
    masked(value, show_values())
}

fn masked(value: &str, show: bool) -> &str {
    if show { value } else { MASK }
}

/// Position of the `user:password` part of a URL, before its `@`
pub(crate) fn userinfo(url: &str) -> Option<Range<usize>> {
    let start = url.find("://")? + 3;
    let end = url[start..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |i| start + i);
    let at = url[start..end].rfind('@')?;
    Some(start..start + at)
}

/// URL without its password (`https://user:****@host/...`), always masked
pub(crate) fn url_without_password(url: &str) -> Cow<'_, str> {
    let Some(range) = userinfo(url) else {
        return Cow::Borrowed(url);
    };
    match url[range.clone()].split_once(':') {
        Some((user, _)) => Cow::Owned(format!(
            "{}{user}:{MASK}{}",
            &url[..range.start],
            &url[range.end..]
        )),
        None => Cow::Borrowed(url),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_masked_by_default() {
        assert_eq!(masked("hunter2", false), "****");
        assert_eq!(masked("hunter2", true), "hunter2");
    }

    #[test]
    fn password_masked_in_url() {
        assert_eq!(
            url_without_password("https://user:s3cr3t@config:8888/app/prod"),
            "https://user:****@config:8888/app/prod"
        );
        assert_eq!(
            url_without_password("http://user:p@ss@host"),
            "http://user:****@host"
        );
        assert_eq!(
            url_without_password("http://user@host/x"),
            "http://user@host/x"
        );
        assert_eq!(
            url_without_password("http://host:8888/a@b"),
            "http://host:8888/a@b"
        );
        assert_eq!(url_without_password("config:8888"), "config:8888");
    }
}
