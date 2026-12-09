//! How the API writes a moment in JSON. Its own module so that the layers
//! below the routes (`db`, `podman`) do not reach into them for it.

use chrono::{DateTime, SecondsFormat, Utc};

/// ISO 8601 in UTC with a `Z`, to the second.
pub fn timestamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_utc_seconds_with_z() {
        let at = DateTime::from_timestamp(1_786_613_524, 999_000_000).unwrap_or_default();
        assert_eq!(timestamp(at), "2026-08-13T09:32:04Z");
    }
}
