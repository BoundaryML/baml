use std::{fmt::Write as _, sync::Arc};

use bex_heap::TlabHolder;
use bex_vm_types::types::Value;
use time::{
    Date, Month, OffsetDateTime,
    format_description::well_known::{Iso8601, Rfc2822, Rfc3339},
    macros::{date, format_description},
};

use super::{
    BamlClassTimeInstant, BamlClassTimeZonedDateTime, BamlNamespaceTime, PackageBamlImpl, copy,
};
use crate::{
    BexVm,
    errors::{VmBamlError, VmRustFnError},
};

pub(crate) const NANOS_PER_SECOND: i64 = 1_000_000_000;
pub(crate) const NANOS_PER_MINUTE: i64 = 60 * NANOS_PER_SECOND;
pub(crate) const NANOS_PER_HOUR: i64 = 60 * NANOS_PER_MINUTE;
pub(crate) const NANOS_PER_DAY: i128 = 24 * NANOS_PER_HOUR as i128;
const UNIX_EPOCH_DATE: Date = date!(1970 - 01 - 01);

fn invalid_argument(message: String) -> VmRustFnError {
    VmRustFnError::BamlError(VmBamlError::InvalidArgument { message })
}

fn parse_error(message: String) -> VmRustFnError {
    VmRustFnError::BamlError(VmBamlError::ParseError { message })
}

/// Interprets a civil ("wall-clock") reading — nanoseconds since
/// 1970-01-01T00:00:00, as if the reading were UTC — as a datetime.
pub(crate) fn civil_datetime(
    ns: &num_bigint::BigInt,
    what: &str,
) -> Result<OffsetDateTime, VmRustFnError> {
    i128::try_from(ns)
        .ok()
        .and_then(|n| OffsetDateTime::from_unix_timestamp_nanos(n).ok())
        .ok_or_else(|| {
            invalid_argument(format!("{what}: value is outside the supported year range"))
        })
}

pub(crate) fn date_from_components(year: i64, month: i64, day: i64) -> Result<Date, VmRustFnError> {
    let y = i32::try_from(year)
        .map_err(|_| invalid_argument(format!("year {year} is out of range")))?;
    let m = u8::try_from(month)
        .ok()
        .and_then(|m| Month::try_from(m).ok())
        .ok_or_else(|| invalid_argument(format!("month {month} is out of range [1, 12]")))?;
    let d =
        u8::try_from(day).map_err(|_| invalid_argument(format!("day {day} is out of range")))?;
    Date::from_calendar_date(y, m, d)
        .map_err(|e| invalid_argument(format!("invalid date {year:04}-{month:02}-{day:02}: {e}")))
}

pub(crate) fn days_since_epoch(date: Date) -> i64 {
    (date - UNIX_EPOCH_DATE).whole_days()
}

pub(crate) fn date_for_days(days: i64, what: &str) -> Result<Date, VmRustFnError> {
    UNIX_EPOCH_DATE
        .checked_add(time::Duration::days(days))
        .ok_or_else(|| {
            invalid_argument(format!("{what}: date is outside the supported year range"))
        })
}

/// Formats `2026-03-18` into `out`. Negative years carry a sign.
pub(crate) fn format_date_into(out: &mut String, date: Date) {
    let year = date.year();
    if year < 0 {
        let _ = write!(out, "-{:04}", -i64::from(year));
    } else {
        let _ = write!(out, "{year:04}");
    }
    let _ = write!(out, "-{:02}-{:02}", u8::from(date.month()), date.day());
}

/// Formats `07:32:00` / `07:32:00.5` into `out`, truncating trailing
/// subsecond zeros.
pub(crate) fn format_clock_into(
    out: &mut String,
    hour: u8,
    minute: u8,
    second: u8,
    subsec_nanos: u32,
) {
    let _ = write!(out, "{hour:02}:{minute:02}:{second:02}");
    if subsec_nanos != 0 {
        let digits = format!("{subsec_nanos:09}");
        let _ = write!(out, ".{}", digits.trim_end_matches('0'));
    }
}

pub(crate) fn format_plain_date(days: i64) -> Result<String, VmRustFnError> {
    let date = date_for_days(days, "PlainDate.to_string")?;
    let mut out = String::new();
    format_date_into(&mut out, date);
    Ok(out)
}

pub(crate) fn format_plain_datetime(nanos: &num_bigint::BigInt) -> Result<String, VmRustFnError> {
    let dt = civil_datetime(nanos, "PlainDateTime.to_string")?;
    let mut out = String::new();
    format_date_into(&mut out, dt.date());
    out.push('T');
    format_clock_into(
        &mut out,
        dt.hour(),
        dt.minute(),
        dt.second(),
        dt.nanosecond(),
    );
    Ok(out)
}

pub(crate) fn format_plain_time(nanos: i64) -> String {
    let ns = nanos.rem_euclid(24 * NANOS_PER_HOUR);
    let mut out = String::new();
    format_clock_into(
        &mut out,
        u8::try_from(ns / NANOS_PER_HOUR).expect("hour fits in u8"),
        u8::try_from(ns / NANOS_PER_MINUTE % 60).expect("minute fits in u8"),
        u8::try_from(ns / NANOS_PER_SECOND % 60).expect("second fits in u8"),
        u32::try_from(ns % NANOS_PER_SECOND).expect("subsecond fits in u32"),
    );
    out
}

pub(crate) fn format_zoned_offset(
    epoch_ns: &num_bigint::BigInt,
    offset_ns: i64,
) -> Result<String, VmRustFnError> {
    let civil = epoch_ns + num_bigint::BigInt::from(offset_ns);
    let dt = civil_datetime(&civil, "ZonedDateTime.to_string")?;
    let mut out = String::new();
    format_date_into(&mut out, dt.date());
    out.push('T');
    format_clock_into(
        &mut out,
        dt.hour(),
        dt.minute(),
        dt.second(),
        dt.nanosecond(),
    );
    if offset_ns == 0 {
        out.push('Z');
    } else {
        let sign = if offset_ns < 0 { '-' } else { '+' };
        let abs = offset_ns.unsigned_abs();
        let hours = abs / NANOS_PER_HOUR.unsigned_abs();
        let minutes = abs / NANOS_PER_MINUTE.unsigned_abs() % 60;
        let _ = write!(out, "{sign}{hours:02}:{minutes:02}");
    }
    Ok(out)
}

pub(crate) const DATE_FORMAT: &[time::format_description::BorrowedFormatItem<'_>] =
    format_description!("[year]-[month]-[day]");
pub(crate) const DATETIME_FORMAT: &[time::format_description::BorrowedFormatItem<'_>] =
    format_description!("[year]-[month]-[day]T[hour]:[minute]:[second][optional [.[subsecond]]]");

impl BamlClassTimeInstant for PackageBamlImpl {
    fn parse(vm: &mut BexVm, s: &bex_str::BexStr) -> Result<Value, VmRustFnError> {
        let s = s.as_str();
        let datetime = OffsetDateTime::parse(s, &Rfc3339)
            .or_else(|_| OffsetDateTime::parse(s, &Iso8601::DEFAULT))
            .or_else(|_| OffsetDateTime::parse(s, &Rfc2822))
            .map_err(|e| VmBamlError::ParseError {
                message: format!("Instant.parse: cannot parse {s:?} as an RFC 3339, ISO 8601, or RFC 2822 timestamp: {e}"),
            })?;
        let instant = copy::time::Instant {
            _nanoseconds: Arc::new(num_bigint::BigInt::from(datetime.unix_timestamp_nanos())),
        };
        Ok(instant.to_value(vm))
    }
}

impl BamlClassTimeZonedDateTime for PackageBamlImpl {
    fn parse(vm: &mut BexVm, s: &bex_str::BexStr) -> Result<Value, VmRustFnError> {
        let full = s.as_str();
        // Split an optional RFC 9557 bracketed timezone annotation:
        // `2026-03-18T13:04:27-07:00[America/Los_Angeles]`.
        let (timestamp, iana) = match (full.strip_suffix(']'), full.find('[')) {
            (Some(stripped), Some(open)) if open < stripped.len() => {
                let annotation = &stripped[open + 1..];
                // RFC 9557 marks annotations the producer considers essential
                // with a leading `!`; the identifier follows either way.
                let annotation = annotation.strip_prefix('!').unwrap_or(annotation);
                if annotation.is_empty() {
                    return Err(parse_error(format!(
                        "ZonedDateTime.parse: empty timezone annotation in {full:?}"
                    )));
                }
                (&full[..open], Some(annotation.to_string()))
            }
            _ => (full, None),
        };
        let datetime = OffsetDateTime::parse(timestamp, &Rfc3339).map_err(|e| {
            parse_error(format!(
                "ZonedDateTime.parse: cannot parse {timestamp:?} as an RFC 3339 timestamp \
                 (zoneless strings belong to PlainDateTime.parse): {e}"
            ))
        })?;
        let offset_ns = i64::from(datetime.offset().whole_seconds()) * NANOS_PER_SECOND;
        let (offset_value, iana_value) = match iana {
            // An IANA annotation wins over the numeric offset; the offset was
            // still used above to compute the absolute time. The identifier
            // is validated lazily, on first resolution against the host's
            // timezone database.
            Some(iana) => (Value::NULL, Value::object(vm.alloc_string(iana))),
            None => (vm.int_value(offset_ns), Value::NULL),
        };
        let zoned = copy::time::ZonedDateTime {
            _nanoseconds: Arc::new(num_bigint::BigInt::from(datetime.unix_timestamp_nanos())),
            _offset_ns: offset_value,
            _iana: iana_value,
        };
        Ok(zoned.to_value(vm))
    }
}

impl BamlNamespaceTime for PackageBamlImpl {}
