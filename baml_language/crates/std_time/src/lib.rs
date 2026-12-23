//! Native BEP-092 implementation for `baml.time` (`Instant`, `ZonedDateTime`,
//! system timezone, and IANA timezone resolution).

#![allow(
    non_snake_case,
    non_camel_case_types,
    clippy::unused_async_trait_impl,
    clippy::used_underscore_items
)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

use num_bigint::{BigInt as NumBigInt, Sign};
use time::{
    OffsetDateTime,
    format_description::well_known::{Iso8601, Rfc2822, Rfc3339},
};

pub mod bindings;
#[cfg(not(test))]
mod glue;

pub struct Natives;

const NANOS_PER_SECOND: i64 = 1_000_000_000;

fn from_rt_bigint(v: &crate::bindings::__rt::BigInt) -> NumBigInt {
    if v.0.is_empty() {
        NumBigInt::ZERO
    } else {
        NumBigInt::from_signed_bytes_le(&v.0)
    }
}

fn to_rt_bigint(v: &NumBigInt) -> crate::bindings::__rt::BigInt {
    crate::bindings::__rt::BigInt(v.to_signed_bytes_le())
}

fn io_err(
    message: impl Into<String>,
) -> crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned> {
    crate::bindings::errors::Io::Owned {
        message: message.into(),
    }
    .into()
}

/// Converts nanoseconds since the Unix epoch into a `jiff::Timestamp`,
/// saturating at `jiff::Timestamp::MIN..=jiff::Timestamp::MAX`.
fn saturating_timestamp(ns: &NumBigInt) -> jiff::Timestamp {
    match i128::try_from(ns) {
        Ok(n) => jiff::Timestamp::from_nanosecond(n).unwrap_or(if n < 0 {
            jiff::Timestamp::MIN
        } else {
            jiff::Timestamp::MAX
        }),
        Err(_) if ns.sign() == Sign::Minus => jiff::Timestamp::MIN,
        Err(_) => jiff::Timestamp::MAX,
    }
}

fn parse_instant_nanos(s: &str) -> Result<i128, String> {
    OffsetDateTime::parse(s, &Rfc3339)
        .or_else(|_| OffsetDateTime::parse(s, &Iso8601::DEFAULT))
        .or_else(|_| OffsetDateTime::parse(s, &Rfc2822))
        .map(OffsetDateTime::unix_timestamp_nanos)
        .map_err(|e| {
            format!(
                "Instant.parse: cannot parse {s:?} as an RFC 3339, ISO 8601, or RFC 2822 timestamp: {e}"
            )
        })
}

fn parse_zoned_datetime_parts(full: &str) -> Result<(i128, Option<i64>, Option<String>), String> {
    // Split an optional RFC 9557 bracketed timezone annotation:
    // `2026-03-18T13:04:27-07:00[America/Los_Angeles]`.
    let (timestamp, iana) = match (full.strip_suffix(']'), full.find('[')) {
        (Some(stripped), Some(open)) if open < stripped.len() => {
            let annotation = &stripped[open + 1..];
            // RFC 9557 marks essential annotations with a leading `!`.
            let annotation = annotation.strip_prefix('!').unwrap_or(annotation);
            if annotation.is_empty() {
                return Err(format!(
                    "ZonedDateTime.parse: empty timezone annotation in {full:?}"
                ));
            }
            (&full[..open], Some(annotation.to_owned()))
        }
        _ => (full, None),
    };

    let datetime = OffsetDateTime::parse(timestamp, &Rfc3339).map_err(|e| {
        format!(
            "ZonedDateTime.parse: cannot parse {timestamp:?} as an RFC 3339 timestamp \
             (zoneless strings belong to PlainDateTime.parse): {e}"
        )
    })?;

    let offset_ns = i64::from(datetime.offset().whole_seconds()) * NANOS_PER_SECOND;
    let (offset_opt, iana_opt) = match iana {
        Some(iana_str) => (None, Some(iana_str)),
        None => (Some(offset_ns), None),
    };
    Ok((datetime.unix_timestamp_nanos(), offset_opt, iana_opt))
}

trait TimePlatform {
    fn system_timezone_name()
    -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>>;

    fn wall_clock_nanos() -> NumBigInt;
}

#[cfg(not(target_family = "wasm"))]
type Platform = os::Os;
#[cfg(target_family = "wasm")]
type Platform = web::Web;

#[cfg(not(target_family = "wasm"))]
mod os {
    use std::time::{SystemTime, UNIX_EPOCH};

    use num_bigint::BigInt as NumBigInt;

    use super::{TimePlatform, io_err};

    pub(crate) struct Os;

    impl TimePlatform for Os {
        fn system_timezone_name()
        -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
            jiff::tz::TimeZone::system()
                .iana_name()
                .map(str::to_owned)
                .ok_or_else(|| io_err("could not determine the system's IANA timezone"))
        }

        fn wall_clock_nanos() -> NumBigInt {
            match SystemTime::now().duration_since(UNIX_EPOCH) {
                Ok(duration) => NumBigInt::from(duration.as_nanos()),
                Err(err) => -NumBigInt::from(err.duration().as_nanos()),
            }
        }
    }
}

/// On wasm, the wall clock comes from `Date.now()` (`wall_time_ns`) and the
/// system timezone comes from the host's `TZ` variable (set by the loader from
/// `Intl.DateTimeFormat().resolvedOptions().timeZone`), validated against
/// `jiff`'s IANA database with a `"UTC"` fallback when unset or unrecognized.
#[cfg(any(target_family = "wasm", test))]
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
mod web {
    use num_bigint::BigInt as NumBigInt;

    use super::{TimePlatform, io_err};

    pub(crate) struct Web;

    impl TimePlatform for Web {
        fn system_timezone_name()
        -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
            let value = baml_native_rt::host::env_get("TZ").map_err(|e| io_err(e.to_string()))?;
            Ok(timezone_from_host_value(value))
        }

        fn wall_clock_nanos() -> NumBigInt {
            NumBigInt::from(baml_native_rt::host::wall_time_ns())
        }
    }

    pub(crate) fn timezone_from_host_value(value: Option<Vec<u8>>) -> String {
        value
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .filter(|name| !name.is_empty() && jiff::tz::TimeZone::get(name).is_ok())
            .unwrap_or_else(|| "UTC".to_owned())
    }
}

impl crate::bindings::time::Rust for Natives {
    async fn system_timezone()
    -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
        Platform::system_timezone_name()
    }

    async fn _tz_offset_at(timezone: String, at_ns: crate::bindings::__rt::BigInt) -> Option<i64> {
        let tz = jiff::tz::TimeZone::get(&timezone).ok()?;
        let at_ns = from_rt_bigint(&at_ns);
        let offset = tz.to_offset(saturating_timestamp(&at_ns));
        Some(i64::from(offset.seconds()) * NANOS_PER_SECOND)
    }

    async fn _tz_to_instant(
        timezone: String,
        civil_ns: crate::bindings::__rt::BigInt,
        disambiguation: String,
    ) -> Result<
        Option<crate::bindings::__rt::BigInt>,
        crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
    > {
        let Ok(tz) = jiff::tz::TimeZone::get(&timezone) else {
            return Ok(None);
        };
        let civil_ns = from_rt_bigint(&civil_ns);
        let Some(civil) = i128::try_from(&civil_ns)
            .ok()
            .and_then(|ns| jiff::Timestamp::from_nanosecond(ns).ok())
            .map(|ts| ts.to_zoned(jiff::tz::TimeZone::UTC).datetime())
        else {
            return Err(io_err("civil time is outside the supported year range"));
        };
        let ambiguous = tz.to_ambiguous_timestamp(civil);
        let resolved = match disambiguation.as_str() {
            "earlier" => ambiguous.earlier(),
            "later" => ambiguous.later(),
            _ => ambiguous.compatible(),
        };
        match resolved {
            Ok(ts) => Ok(Some(to_rt_bigint(&NumBigInt::from(ts.as_nanosecond())))),
            Err(e) => Err(io_err(format!(
                "cannot resolve civil time in timezone '{timezone}': {e}"
            ))),
        }
    }
}

impl crate::bindings::time::Instant::Rust for Natives {
    async fn now() -> crate::bindings::time::Instant::Owned {
        let nanos = Platform::wall_clock_nanos();
        crate::bindings::time::Instant::Owned {
            _nanoseconds: to_rt_bigint(&nanos),
        }
    }

    fn parse<'s>(
        gc: &mut crate::bindings::__rt::Gc<'s>,
        s: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
    ) -> Result<
        crate::bindings::__rt::Root<'s, crate::bindings::time::Instant::Instance>,
        crate::bindings::GcThrow<
            's,
            crate::bindings::__rt::Root<'s, crate::bindings::errors::ParseError::Instance>,
        >,
    > {
        let raw = gc.str(&s).to_owned();
        match parse_instant_nanos(&raw) {
            Ok(nanos) => Ok(gc.alloc_owned(crate::bindings::time::Instant::Owned {
                _nanoseconds: to_rt_bigint(&NumBigInt::from(nanos)),
            })),
            Err(message) => Err(gc
                .alloc_owned(crate::bindings::errors::ParseError::Owned { message })
                .into()),
        }
    }
}

impl crate::bindings::time::ZonedDateTime::Rust for Natives {
    fn parse<'s>(
        gc: &mut crate::bindings::__rt::Gc<'s>,
        s: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Str>,
    ) -> Result<
        crate::bindings::__rt::Root<'s, crate::bindings::time::ZonedDateTime::Instance>,
        crate::bindings::GcThrow<
            's,
            crate::bindings::__rt::Root<'s, crate::bindings::errors::ParseError::Instance>,
        >,
    > {
        let full = gc.str(&s).to_owned();
        match parse_zoned_datetime_parts(&full) {
            Ok((nanos, offset_ns, iana)) => {
                Ok(gc.alloc_owned(crate::bindings::time::ZonedDateTime::Owned {
                    _nanoseconds: to_rt_bigint(&NumBigInt::from(nanos)),
                    _offset_ns: offset_ns,
                    _iana: iana,
                }))
            }
            Err(message) => Err(gc
                .alloc_owned(crate::bindings::errors::ParseError::Owned { message })
                .into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };

    use num_bigint::BigInt as NumBigInt;

    use crate::{
        NANOS_PER_SECOND, Natives,
        bindings::time::{Instant::Rust as _, Rust as _},
        from_rt_bigint, parse_instant_nanos, parse_zoned_datetime_parts, to_rt_bigint,
    };

    fn block_on_ready<F: Future>(fut: F) -> F::Output {
        let mut fut = pin!(fut);
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(out) => out,
            Poll::Pending => panic!("expected immediately ready future"),
        }
    }

    #[test]
    fn instant_and_zoned_parsing() {
        let now = block_on_ready(Natives::now());
        assert!(from_rt_bigint(&now._nanoseconds) > NumBigInt::ZERO);

        let ns = parse_instant_nanos("1970-01-01T00:00:01Z").unwrap();
        assert_eq!(ns, i128::from(NANOS_PER_SECOND));

        let (z_ns, off, iana) =
            parse_zoned_datetime_parts("2026-03-18T13:04:27-07:00[America/Los_Angeles]").unwrap();
        assert!(z_ns > 0);
        assert_eq!(off, None);
        assert_eq!(iana.as_deref(), Some("America/Los_Angeles"));

        let (_z_ns2, off2, iana2) =
            parse_zoned_datetime_parts("2026-03-18T13:04:27+02:00").unwrap();
        assert_eq!(off2, Some(2 * 3600 * NANOS_PER_SECOND));
        assert_eq!(iana2, None);

        let utc_off = block_on_ready(Natives::_tz_offset_at(
            "UTC".to_string(),
            to_rt_bigint(&NumBigInt::ZERO),
        ));
        assert_eq!(utc_off, Some(0));
    }
}
