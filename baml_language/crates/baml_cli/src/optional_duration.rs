use std::time::Duration;

/// A duration flag value that may also be `none` (no limit). Shared by
/// `--shutdown-timeout` and `--test-timeout` so they parse identically.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OptionalDuration(pub(crate) Option<Duration>);

impl std::str::FromStr for OptionalDuration {
    type Err = String;

    /// Accepts `none`, or what [`parse_duration`] does.
    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        if raw.trim().eq_ignore_ascii_case("none") {
            return Ok(Self(None));
        }
        match parse_duration(raw) {
            Ok(duration) => Ok(Self(Some(duration))),
            Err(error) => Err(format!("{error}, or `none`")),
        }
    }
}

/// A whole number of seconds, or one followed by `ms`, `s` or `m` (`30`,
/// `500ms`, `15s`, `2m`). The one spelling of durations on the command line.
pub(crate) fn parse_duration(raw: &str) -> Result<Duration, String> {
    let text = raw.trim().to_ascii_lowercase();
    let (digits, unit) = text.split_at(
        text.find(|c: char| !c.is_ascii_digit())
            .unwrap_or(text.len()),
    );
    digits
        .parse::<u64>()
        .ok()
        .and_then(|amount| match unit.trim_start() {
            "ms" => Some(Duration::from_millis(amount)),
            "" | "s" => Some(Duration::from_secs(amount)),
            "m" => amount.checked_mul(60).map(Duration::from_secs),
            _ => None,
        })
        .ok_or_else(|| {
            format!(
                "invalid duration `{raw}`: expected a number of seconds, or a number with a unit of ms, s or m (for example `15s`)"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(raw: &str) -> Result<Option<Duration>, String> {
        raw.parse::<OptionalDuration>().map(|d| d.0)
    }

    #[test]
    fn parses_units_and_none() {
        assert_eq!(parse("500ms"), Ok(Some(Duration::from_millis(500))));
        assert_eq!(parse("15s"), Ok(Some(Duration::from_secs(15))));
        assert_eq!(parse("2m"), Ok(Some(Duration::from_secs(120))));
        assert_eq!(parse(" 3S "), Ok(Some(Duration::from_secs(3))));
        assert_eq!(parse("NONE"), Ok(None));
        assert_eq!(parse("0s"), Ok(Some(Duration::ZERO)));
        assert_eq!(parse("15"), Ok(Some(Duration::from_secs(15))));
        assert_eq!(parse("5 s"), Ok(Some(Duration::from_secs(5))));
    }

    #[test]
    fn rejects_invalid_values() {
        for raw in ["", "s", "1.5s", "-1s", "10h", "abc", "ms"] {
            assert!(parse(raw).is_err(), "{raw:?}");
        }
    }
}
