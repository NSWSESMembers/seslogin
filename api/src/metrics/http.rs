//! Serving `/metrics`: who may read it, and the response.

use std::io::Write as _;

use flate2::{Compression, write::GzEncoder};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq as _;

/// Hex SHA-256 of the scrape token, so that neither Lambda nor Terraform holds the
/// token itself. Only Prometheus does.
pub const TOKEN_HASH_VAR: &str = "METRICS_TOKEN_SHA256";

/// Whether an `Authorization` header carries the scrape token. Never, when the
/// configured hash isn't one: an unconfigured endpoint is closed, not open.
pub fn authorized(authorization: Option<&str>, token_sha256: &str) -> bool {
    let Ok(expected) = hex::decode(token_sha256.trim()) else {
        return false;
    };
    let Some(token) = authorization.and_then(|value| value.strip_prefix("Bearer ")) else {
        return false;
    };
    let actual = Sha256::digest(token.as_bytes());
    // Unequal lengths, such as a blank hash, compare as different.
    actual[..].ct_eq(&expected).into()
}

/// Whether the scraper takes gzip, as Prometheus does. The text shrinks by about ten.
pub fn accepts_gzip(accept_encoding: Option<&str>) -> bool {
    accept_encoding.is_some_and(|value| {
        value
            .split(',')
            .any(|coding| coding.split(';').next().unwrap_or_default().trim() == "gzip")
    })
}

pub fn gzip(text: &str) -> std::io::Result<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(text.as_bytes())?;
    encoder.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;

    #[test]
    fn only_the_token_is_authorized() {
        // Fixed, as the deployed hash is.
        let hash = "1ec1c26b50d5d3c58d9583181af8076655fe00756bf7285940ba3670f99fcba0";
        assert!(authorized(Some("Bearer s3cret"), hash));
        assert!(authorized(Some("Bearer s3cret"), &format!("{hash}\n")));
        assert!(!authorized(Some("Bearer other"), hash));
        assert!(!authorized(Some("s3cret"), hash));
        assert!(!authorized(Some("Bearer "), hash));
        assert!(!authorized(None, hash));
    }

    #[test]
    fn an_endpoint_with_no_usable_hash_is_closed() {
        for hash in ["", " ", "not hex", "abcd"] {
            assert!(!authorized(Some("Bearer "), hash), "{hash:?}");
            assert!(!authorized(Some("Bearer s3cret"), hash), "{hash:?}");
            assert!(!authorized(None, hash), "{hash:?}");
        }
    }

    #[test]
    fn gzip_is_used_only_when_asked_for() {
        assert!(accepts_gzip(Some("gzip")));
        assert!(accepts_gzip(Some("deflate, gzip;q=0.5")));
        assert!(!accepts_gzip(Some("identity")));
        assert!(!accepts_gzip(None));
        let mut text = String::new();
        flate2::read::GzDecoder::new(gzip("hello").unwrap().as_slice())
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "hello");
    }
}
