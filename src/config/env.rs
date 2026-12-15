//! Environment variables source

use std::collections::HashMap;
use std::env;
use std::ffi::OsString;

use log::debug;

use crate::redact::shown;

/// Environment variables, all of them or only those starting with `prefix`
/// (`--env-prefix`, the name is kept as is)
pub(crate) fn load(prefix: Option<&str>) -> HashMap<String, String> {
    let vars = filter_vars(env::vars_os(), prefix);
    match prefix {
        Some(prefix) => debug!("Environment: {} variables (prefix {prefix})", vars.len()),
        None => debug!("Environment: {} variables", vars.len()),
    }
    vars
}

fn filter_vars(
    vars: impl Iterator<Item = (OsString, OsString)>,
    prefix: Option<&str>,
) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for (key, value) in vars {
        // Non UTF-8 variables cannot be used in a template
        let (Ok(key), Ok(value)) = (key.into_string(), value.into_string()) else {
            continue;
        };
        if prefix.is_some_and(|p| !key.starts_with(p)) {
            continue;
        }
        debug!("  {key} = {}", shown(&value));
        map.insert(key, value);
    }
    map
}

#[cfg(test)]
mod tests {
    use super::filter_vars;
    use std::ffi::OsString;

    fn vars() -> impl Iterator<Item = (OsString, OsString)> {
        [("APP_URL", "u"), ("APP_PORT", "80"), ("HOME", "/h")]
            .into_iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
    }

    #[test]
    fn whole_environment_by_default() {
        assert_eq!(filter_vars(vars(), None).len(), 3);
    }

    #[test]
    fn prefix_keeps_the_name() {
        let map = filter_vars(vars(), Some("APP_"));
        assert_eq!(map.len(), 2);
        assert_eq!(map["APP_URL"], "u");
    }
}
