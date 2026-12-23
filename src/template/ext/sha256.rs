//! `sha256` filter and function: hexadecimal SHA-256 digest

use std::fmt::Write;

use sha2::{Digest, Sha256};
use tera::{Kwargs, State, TeraResult};

/// Argument of the function `{{ sha256(value="secret") }}`
pub(crate) fn value_argument(kwargs: &Kwargs) -> TeraResult<&str> {
    kwargs.get::<&str>("value")?.ok_or_else(|| {
        tera::Error::message(
            "sha256: the 'value' argument is required, e.g. sha256(value=\"secret\")",
        )
    })
}

/// Filter `{{ "secret" | sha256 }}`
#[allow(clippy::unnecessary_wraps)] // signature shared by the text filters
pub(crate) fn sha256_filter(value: &str, _: Kwargs, _: &State) -> TeraResult<String> {
    Ok(sha256_string(value))
}

pub(crate) fn sha256_string(value: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(value);
    hasher
        .finalize()
        .iter()
        .fold(String::with_capacity(64), |mut hex, b| {
            // Writing into a String cannot fail
            let _ = write!(hex, "{b:02x}");
            hex
        })
}

#[cfg(test)]
mod tests {
    #[test]
    fn easy_test() {
        assert_eq!(
            super::sha256_string("hello world"),
            "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
        );
    }
}
