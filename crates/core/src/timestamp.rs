//! UTC timestamps with the exact text formats Krotrek has always persisted.
//!
//! SQLite columns compare and sort timestamps as text, so [`Timestamp::to_rfc3339`]
//! must keep producing the established form (`+00:00` offset, fractional
//! seconds in groups of 3, 6, or 9 digits, omitted when zero). JSON uses the same
//! digits with a `Z` suffix.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::fmt::{self, Write as _};
use std::ops::{Add, Sub};
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(OffsetDateTime);

impl Timestamp {
    pub fn now() -> Self {
        Self(OffsetDateTime::now_utc())
    }

    /// Parses an RFC 3339 timestamp with any offset and normalizes it to UTC.
    pub fn parse_rfc3339(value: &str) -> Result<Self, time::error::Parse> {
        OffsetDateTime::parse(value, &Rfc3339).map(Self::from)
    }

    /// Converts whole Unix seconds; `None` outside the years 0 through 9999.
    pub fn from_unix(seconds: i64) -> Option<Self> {
        OffsetDateTime::from_unix_timestamp(seconds)
            .ok()
            .filter(|value| value.year() >= 0)
            .map(Self)
    }

    pub fn unix_timestamp(self) -> i64 {
        self.0.unix_timestamp()
    }

    /// The storage form, for example `2026-09-09T00:00:00.250+00:00`.
    pub fn to_rfc3339(self) -> String {
        self.format("+00:00")
    }

    fn format(self, offset: &str) -> String {
        let value = self.0;
        let mut text = format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            value.year(),
            u8::from(value.month()),
            value.day(),
            value.hour(),
            value.minute(),
            value.second()
        );
        let nanos = value.nanosecond();
        let _ = if nanos == 0 {
            Ok(())
        } else if nanos.is_multiple_of(1_000_000) {
            write!(text, ".{:03}", nanos / 1_000_000)
        } else if nanos.is_multiple_of(1_000) {
            write!(text, ".{:06}", nanos / 1_000)
        } else {
            write!(text, ".{nanos:09}")
        };
        text.push_str(offset);
        text
    }
}

impl From<OffsetDateTime> for Timestamp {
    fn from(value: OffsetDateTime) -> Self {
        Self(value.to_offset(UtcOffset::UTC))
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.format("Z"))
    }
}

impl Add<time::Duration> for Timestamp {
    type Output = Self;

    fn add(self, duration: time::Duration) -> Self {
        Self(self.0 + duration)
    }
}

impl Sub<time::Duration> for Timestamp {
    type Output = Self;

    fn sub(self, duration: time::Duration) -> Self {
        Self(self.0 - duration)
    }
}

impl Sub for Timestamp {
    type Output = time::Duration;

    fn sub(self, earlier: Self) -> time::Duration {
        self.0 - earlier.0
    }
}

impl Serialize for Timestamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = <std::borrow::Cow<'de, str>>::deserialize(deserializer)?;
        Self::parse_rfc3339(&value).map_err(de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_and_json_forms_match_the_established_format() {
        for (input, stored, json) in [
            (
                "2026-09-09T00:00:00Z",
                "2026-09-09T00:00:00+00:00",
                "\"2026-09-09T00:00:00Z\"",
            ),
            (
                "2026-09-09T02:00:00.25+02:00",
                "2026-09-09T00:00:00.250+00:00",
                "\"2026-09-09T00:00:00.250Z\"",
            ),
            (
                "2026-09-09T00:00:00.000123Z",
                "2026-09-09T00:00:00.000123+00:00",
                "\"2026-09-09T00:00:00.000123Z\"",
            ),
            (
                "2026-09-09T00:00:00.123456789+00:00",
                "2026-09-09T00:00:00.123456789+00:00",
                "\"2026-09-09T00:00:00.123456789Z\"",
            ),
        ] {
            let value = Timestamp::parse_rfc3339(input).unwrap();
            assert_eq!(value.to_rfc3339(), stored);
            assert_eq!(serde_json::to_string(&value).unwrap(), json);
            assert_eq!(serde_json::from_str::<Timestamp>(json).unwrap(), value);
            assert_eq!(Timestamp::parse_rfc3339(stored).unwrap(), value);
        }
    }

    #[test]
    fn unix_conversion_round_trips_and_rejects_unrepresentable_years() {
        let value = Timestamp::from_unix(1_700_000_000).unwrap();
        assert_eq!(value.unix_timestamp(), 1_700_000_000);
        assert_eq!(value.to_rfc3339(), "2023-11-14T22:13:20+00:00");
        assert!(Timestamp::from_unix(i64::MAX).is_none());
        assert!(Timestamp::from_unix(-100_000_000_000).is_none());
    }
}
