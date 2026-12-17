//! Personal API keys (`docs/contract/README.md`, rate limits): what a key
//! looks like, and how one is told from a game token in `Authorization`.
//!
//! A key is `pulsars_` followed by 32 random bytes in base64url. It is not
//! a login: the rate limiter counts its requests against the account that
//! made it, with that account's limit, and nothing else changes. Only its
//! SHA-256 is stored (`crate::db::api_keys`), and it is never logged.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest as _, Sha256};

use super::token;
use crate::error::ApiError;

/// What every key starts with. A game token is a JWT and never does.
pub const PREFIX: &str = "pulsars_";

/// Length of the random part: 32 bytes in base64url, without padding.
const SECRET_CHARS: usize = 43;

/// How many characters of the random part are kept to tell keys apart.
const SHOWN_CHARS: usize = 6;

/// A new key, shown once to the member who asked for it.
pub fn generate() -> Result<String, ApiError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|e| ApiError::Internal(format!("no randomness for an API key: {e}")))?;
    Ok(format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes)))
}

/// The beginning of `key`, kept in clear next to its hash.
pub fn shown(key: &str) -> String {
    key.chars().take(PREFIX.len() + SHOWN_CHARS).collect()
}

pub fn digest(key: &str) -> Vec<u8> {
    Sha256::digest(key.as_bytes()).to_vec()
}

/// The API key of an `Authorization: Bearer` header value, when the header
/// carries something that claims to be one (it starts with [`PREFIX`]).
/// `Some(Err(()))` is such a claim without the shape of a key.
pub fn from_header(header: &[u8]) -> Option<Result<&str, ()>> {
    let token = token::bearer(Some(header)).ok()?;
    let secret = token.strip_prefix(PREFIX)?;
    Some(if secret.len() == SECRET_CHARS {
        Ok(token)
    } else {
        Err(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_has_its_prefix_and_is_found_in_the_header() {
        let key = generate().expect("randomness");
        assert_eq!(key.len(), PREFIX.len() + SECRET_CHARS);
        assert_eq!(shown(&key), key[..14]);
        let header = format!("Bearer {key}");
        assert_eq!(from_header(header.as_bytes()), Some(Ok(key.as_str())));
        assert_ne!(generate().expect("randomness"), key);
    }

    #[test]
    fn a_game_token_is_not_taken_for_a_key() {
        assert_eq!(from_header(b"Bearer aaa.bbb.ccc"), None);
        assert_eq!(from_header(b"Basic pulsars_abc"), None);
        assert_eq!(from_header(b"Bearer pulsars_short"), Some(Err(())));
        assert_eq!(from_header(b"Bearer pulsars_"), Some(Err(())));
    }
}
