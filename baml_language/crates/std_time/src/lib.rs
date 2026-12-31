//! Native BEP-092 implementation for `baml.time` (`Instant`, `ZonedDateTime`,
//! system timezone, and IANA timezone resolution).
//!
//! Timezone rules come from the `jiff-tzdb` crate, compiled in. A new IANA release
//! needs `cargo update -p jiff-tzdb`.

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

/// Follows links from an absolute path that does not itself name a zone, such as
/// `/etc/localtime`. The wasm target cannot, so there such a path is an error.
fn linked_zone_path(setting: &str) -> Option<String> {
    if cfg!(target_family = "wasm") || !setting.starts_with('/') || setting.contains("zoneinfo/") {
        return None;
    }
    let target = std::fs::canonicalize(setting).ok()?;
    target.into_os_string().into_string().ok()
}

/// The rules of the timezone called `name`. They come from the data compiled
/// into this crate and never from the system, so that a program gives the same
/// answer on every machine and target.
fn zone_rules(name: &str) -> Result<jiff::tz::TimeZone, jiff::Error> {
    static BUNDLED: std::sync::LazyLock<jiff::tz::TimeZoneDatabase> =
        std::sync::LazyLock::new(jiff::tz::TimeZoneDatabase::bundled);
    BUNDLED.get(name)
}

/// Resolves a timezone setting to its IANA name, or `None` if it does not name a
/// known zone. A setting is a name or a path containing `zoneinfo/<name>`.
fn zone_name(setting: &str) -> Option<String> {
    let link = linked_zone_path(setting);
    let setting = link.as_deref().unwrap_or(setting);
    let name = setting
        .rfind("zoneinfo/")
        .map_or(setting, |at| &setting[at + "zoneinfo/".len()..]);
    let tz = zone_rules(name).ok()?;
    if tz.is_unknown() {
        return None;
    }
    tz.iana_name().map(str::to_owned)
}

/// Resolves the value of the `TZ` variable: empty means UTC, a leading `:` is
/// ignored, and `/etc/localtime` means the system's own setting. A value without
/// an IANA name, such as the POSIX rule `EST5EDT,M3.2.0,M11.1.0`, is an error.
fn zone_from_tz_variable(
    value: Vec<u8>,
    system: impl FnOnce() -> Option<String>,
) -> Result<String, String> {
    let value =
        String::from_utf8(value).map_err(|_| "the TZ variable is not valid UTF-8".to_owned())?;
    match value.strip_prefix(':').unwrap_or(&value) {
        _ if value.is_empty() => Some("UTC".to_owned()),
        "/etc/localtime" => system(),
        setting => zone_name(setting),
    }
    .ok_or_else(|| format!("TZ={value:?} does not name an IANA timezone"))
}

/// The IANA name of the timezone the system is configured for, ignoring `TZ`.
#[cfg(not(target_family = "wasm"))]
fn configured_zone() -> Option<String> {
    let tz = jiff::tz::TimeZone::try_system().ok()?;
    zone_name(tz.iana_name()?)
}

#[cfg(target_family = "wasm")]
fn configured_zone() -> Option<String> {
    use baml_native_rt::host::{HostFact, host_fact};
    zone_name(&host_fact(HostFact::Timezone)?)
}

#[cfg(not(target_family = "wasm"))]
fn wall_clock_nanos() -> NumBigInt {
    use std::time::{SystemTime, UNIX_EPOCH};
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => NumBigInt::from(duration.as_nanos()),
        Err(err) => -NumBigInt::from(err.duration().as_nanos()),
    }
}

#[cfg(target_family = "wasm")]
fn wall_clock_nanos() -> NumBigInt {
    NumBigInt::from(baml_native_rt::host::wall_time_ns())
}

impl crate::bindings::time::Rust for Natives {
    async fn system_timezone()
    -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
        match baml_native_rt::host::process_env("TZ").map_err(|e| io_err(e.to_string()))? {
            Some(value) => zone_from_tz_variable(value, configured_zone).map_err(io_err),
            None => configured_zone()
                .ok_or_else(|| io_err("could not determine the system's IANA timezone")),
        }
    }

    async fn _tz_offset_at(timezone: String, at_ns: crate::bindings::__rt::BigInt) -> Option<i64> {
        let tz = zone_rules(&timezone).ok()?;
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
        let Ok(tz) = zone_rules(&timezone) else {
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
        let nanos = wall_clock_nanos();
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

    #[test]
    fn tz_variable_names_a_zone_or_fails() {
        let zone = |value: &[u8]| {
            crate::zone_from_tz_variable(value.to_vec(), || Some("Asia/Tokyo".to_owned())).ok()
        };
        let new_york = Some("America/New_York".to_owned());
        assert_eq!(zone(b"America/New_York"), new_york);
        assert_eq!(zone(b":America/New_York"), new_york);
        assert_eq!(zone(b"america/new_york"), new_york);
        assert_eq!(zone(b"/usr/share/zoneinfo/America/New_York"), new_york);
        assert_eq!(zone(b":/etc/localtime").as_deref(), Some("Asia/Tokyo"));
        assert_eq!(zone(b"").as_deref(), Some("UTC"));
        for bad in [
            &b"Not/AZone"[..],
            b":",
            b"EST5EDT,M3.2.0,M11.1.0",
            b"Etc/Unknown",
            b"\xff",
        ] {
            assert_eq!(zone(bad), None, "{}", String::from_utf8_lossy(bad));
        }
        #[cfg(unix)]
        {
            let dir = std::env::temp_dir().join(format!("baml-tz-{}", std::process::id()));
            let link = dir.join("link");
            std::fs::create_dir_all(dir.join("zoneinfo/Asia/Tokyo")).unwrap();
            std::os::unix::fs::symlink(dir.join("zoneinfo/Asia/Tokyo"), &link).unwrap();
            let found = zone(link.to_str().unwrap().as_bytes());
            std::fs::remove_dir_all(&dir).unwrap();
            assert_eq!(found.as_deref(), Some("Asia/Tokyo"));
        }
    }

    /// Runs itself again with a system database that claims Vancouver is on UTC.
    #[cfg(unix)]
    #[test]
    fn zone_rules_ignore_the_system_database() {
        const CHILD: &str = "BAML_TEST_ZONE_RULES_CHILD";
        let offset_hours = |name: &str| {
            let at: jiff::Timestamp = "2026-12-15T12:00:00Z".parse().unwrap();
            crate::zone_rules(name).unwrap().to_offset(at).seconds() / 3600
        };
        // Both zones changed their rules in 2026.
        assert_eq!(offset_hours("America/Vancouver"), -7);
        assert_eq!(offset_hours("Africa/Casablanca"), 0);
        if std::env::var_os(CHILD).is_some() {
            // The substitute is really in use.
            let system = jiff::tz::TimeZone::get("America/Vancouver").unwrap();
            assert_eq!(system.to_offset(jiff::Timestamp::UNIX_EPOCH).seconds(), 0);
            return;
        }

        let mut block = b"TZif2".to_vec();
        block.extend([0; 15]);
        for count in [0_u32, 0, 0, 0, 1, 4] {
            block.extend(count.to_be_bytes());
        }
        block.extend(b"\0\0\0\0\0\0UTC\0");
        let dir = std::env::temp_dir().join(format!("baml-tzdir-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("America")).unwrap();
        let file = [&block[..], &block[..], b"\nUTC0\n"].concat();
        std::fs::write(dir.join("America/Vancouver"), file).unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::zone_rules_ignore_the_system_database"])
            .env(CHILD, "1")
            .env("TZDIR", &dir)
            .output();
        std::fs::remove_dir_all(&dir).unwrap();
        let out = out.unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{stdout}"
        );
    }
}
