//! Native BEP-092 implementations for `baml.time` (`Instant`, `ZonedDateTime`,
//! system timezone, and IANA timezone resolution) plus shared civil-time
//! formatting helpers reused by `baml.toml`.

use std::{
    ffi::c_void,
    fmt::Write as _,
    time::{SystemTime, UNIX_EPOCH},
};

use baml_heap2_types::Value;
use bex2_heap::OSWorker;
use num_bigint::{BigInt, Sign};
use time::{
    Date, Month, OffsetDateTime,
    format_description::well_known::{Iso8601, Rfc2822, Rfc3339},
    macros::date,
};

use super::{
    alloc_baml_instance, alloc_bigint, arg, read_bigint, read_str_owned, start_ready_async,
    throw_baml_error, throw_baml_panic, write_out,
};

pub(crate) const NANOS_PER_SECOND: i64 = 1_000_000_000;
#[allow(dead_code)]
pub(crate) const NANOS_PER_MINUTE: i64 = 60 * NANOS_PER_SECOND;
#[allow(dead_code)]
pub(crate) const NANOS_PER_HOUR: i64 = 60 * NANOS_PER_MINUTE;
#[allow(dead_code)]
pub(crate) const NANOS_PER_DAY: i128 = 24 * 60 * 60 * 1_000_000_000;
#[allow(dead_code)]
const UNIX_EPOCH_DATE: Date = date!(1970 - 01 - 01);

// ============================================================================
// Shared Civil-Time & Formatting Helpers (reused by `stdlib::toml`)
// ============================================================================

/// Interprets a civil ("wall-clock") reading — nanoseconds since
/// `1970-01-01T00:00:00`, as if the reading were UTC — as an [`OffsetDateTime`].
#[allow(dead_code)]
pub(crate) fn civil_datetime(ns: &BigInt, what: &str) -> Result<OffsetDateTime, String> {
    i128::try_from(ns)
        .ok()
        .and_then(|n| OffsetDateTime::from_unix_timestamp_nanos(n).ok())
        .ok_or_else(|| format!("{what}: value is outside the supported year range"))
}

#[allow(dead_code)]
pub(crate) fn date_from_components(year: i64, month: i64, day: i64) -> Result<Date, String> {
    let y = i32::try_from(year).map_err(|_| format!("year {year} is out of range"))?;
    let m = u8::try_from(month)
        .ok()
        .and_then(|m| Month::try_from(m).ok())
        .ok_or_else(|| format!("month {month} is out of range [1, 12]"))?;
    let d = u8::try_from(day).map_err(|_| format!("day {day} is out of range"))?;
    Date::from_calendar_date(y, m, d)
        .map_err(|e| format!("invalid date {year:04}-{month:02}-{day:02}: {e}"))
}

#[allow(dead_code)]
pub(crate) fn days_since_epoch(date: Date) -> i64 {
    (date - UNIX_EPOCH_DATE).whole_days()
}

#[allow(dead_code)]
pub(crate) fn date_for_days(days: i64, what: &str) -> Result<Date, String> {
    UNIX_EPOCH_DATE
        .checked_add(time::Duration::days(days))
        .ok_or_else(|| format!("{what}: date is outside the supported year range"))
}

/// Formats `2026-03-18` into `out`. Negative years carry a leading `-`.
#[allow(dead_code)]
pub(crate) fn format_date_into(out: &mut String, date: Date) {
    let year = date.year();
    if year < 0 {
        let _ = write!(out, "-{:04}", -i64::from(year));
    } else {
        let _ = write!(out, "{year:04}");
    }
    let _ = write!(out, "-{:02}-{:02}", u8::from(date.month()), date.day());
}

/// Formats `07:32:00` / `07:32:00.5` into `out`, stripping trailing subsecond zeros.
#[allow(dead_code)]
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

#[allow(dead_code)]
pub(crate) fn format_plain_date(days: i64) -> Result<String, String> {
    let date = date_for_days(days, "PlainDate.to_string")?;
    let mut out = String::new();
    format_date_into(&mut out, date);
    Ok(out)
}

#[allow(dead_code)]
pub(crate) fn format_plain_datetime(nanos: &BigInt) -> Result<String, String> {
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

#[allow(dead_code)]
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

#[allow(dead_code)]
pub(crate) fn format_zoned_offset(epoch_ns: &BigInt, offset_ns: i64) -> Result<String, String> {
    let civil = epoch_ns + BigInt::from(offset_ns);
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

/// Converts nanoseconds since the Unix epoch into a `jiff::Timestamp`,
/// saturating at `jiff::Timestamp::MIN..=jiff::Timestamp::MAX`.
fn saturating_timestamp(ns: &BigInt) -> jiff::Timestamp {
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

// ============================================================================
// Exported `baml.time` BEP-092 C-ABI Functions
// ============================================================================

/// `baml.time.Instant.now() -> Instant throws never` (ASYNC)
#[unsafe(export_name = "__baml_rust_M_4_baml_1_4_time_7_Instant_3_now")]
pub unsafe extern "C" fn baml_time_instant_now(
    worker: *mut OSWorker,
    _argv: *const Value,
) -> *mut c_void {
    unsafe {
        start_ready_async(worker, move |w| {
            let Ok(duration) = SystemTime::now().duration_since(UNIX_EPOCH) else {
                throw_baml_panic(w, "Instant.now: system clock is set before the UNIX epoch");
                return Err(());
            };
            let ns_val = alloc_bigint(w, &BigInt::from(duration.as_nanos()));
            Ok(alloc_baml_instance(w, "time.Instant", &[ns_val]))
        })
    }
}

/// `baml.time.Instant.parse(s: string) -> Instant throws root.errors.ParseError` (SYNC)
#[unsafe(export_name = "__baml_rust_M_4_baml_1_4_time_7_Instant_5_parse")]
pub unsafe extern "C" fn baml_time_instant_parse(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let s = unsafe { read_str_owned(arg(argv, 0)) };
    let datetime = match OffsetDateTime::parse(&s, &Rfc3339)
        .or_else(|_| OffsetDateTime::parse(&s, &Iso8601::DEFAULT))
        .or_else(|_| OffsetDateTime::parse(&s, &Rfc2822))
    {
        Ok(dt) => dt,
        Err(e) => {
            throw_baml_error(
                w,
                "errors.ParseError",
                &format!(
                    "Instant.parse: cannot parse {s:?} as an RFC 3339, ISO 8601, or RFC 2822 timestamp: {e}"
                ),
            );
            unsafe { write_out(out, Value::NULL) };
            return;
        }
    };
    let ns_val = alloc_bigint(w, &BigInt::from(datetime.unix_timestamp_nanos()));
    let inst = alloc_baml_instance(w, "time.Instant", &[ns_val]);
    unsafe { write_out(out, inst) };
}

/// `baml.time.ZonedDateTime.parse(s: string) -> ZonedDateTime throws root.errors.ParseError` (SYNC)
#[unsafe(export_name = "__baml_rust_M_4_baml_1_4_time_13_ZonedDateTime_5_parse")]
pub unsafe extern "C" fn baml_time_zoned_datetime_parse(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let full = unsafe { read_str_owned(arg(argv, 0)) };

    // Split an optional RFC 9557 bracketed timezone annotation:
    // `2026-03-18T13:04:27-07:00[America/Los_Angeles]`.
    let (timestamp, iana) = match (full.strip_suffix(']'), full.find('[')) {
        (Some(stripped), Some(open)) if open < stripped.len() => {
            let annotation = &stripped[open + 1..];
            // RFC 9557 marks essential annotations with a leading `!`.
            let annotation = annotation.strip_prefix('!').unwrap_or(annotation);
            if annotation.is_empty() {
                throw_baml_error(
                    w,
                    "errors.ParseError",
                    &format!("ZonedDateTime.parse: empty timezone annotation in {full:?}"),
                );
                unsafe { write_out(out, Value::NULL) };
                return;
            }
            (&full[..open], Some(annotation.to_owned()))
        }
        _ => (full.as_str(), None),
    };

    let datetime = match OffsetDateTime::parse(timestamp, &Rfc3339) {
        Ok(dt) => dt,
        Err(e) => {
            throw_baml_error(
                w,
                "errors.ParseError",
                &format!(
                    "ZonedDateTime.parse: cannot parse {timestamp:?} as an RFC 3339 timestamp \
                     (zoneless strings belong to PlainDateTime.parse): {e}"
                ),
            );
            unsafe { write_out(out, Value::NULL) };
            return;
        }
    };

    let offset_ns = i64::from(datetime.offset().whole_seconds()) * NANOS_PER_SECOND;
    let mark = w.root_mark();
    let ns_val = alloc_bigint(w, &BigInt::from(datetime.unix_timestamp_nanos()));
    let r_ns = w.push_root(ns_val);
    let (offset_val, iana_val) = match iana {
        Some(iana_str) => (Value::NULL, w.alloc_string(&iana_str)),
        None => (Value::int(offset_ns), Value::NULL),
    };
    let cur_ns = w.get_root(r_ns);
    let inst = alloc_baml_instance(w, "time.ZonedDateTime", &[cur_ns, offset_val, iana_val]);
    w.pop_roots_to(mark);
    unsafe { write_out(out, inst) };
}

/// `baml.time.system_timezone() -> string throws root.errors.Io` (ASYNC)
#[unsafe(export_name = "__baml_rust_F_4_baml_1_4_time_16_system_utimezone")]
pub unsafe extern "C" fn baml_time_system_timezone(
    worker: *mut OSWorker,
    _argv: *const Value,
) -> *mut c_void {
    unsafe {
        start_ready_async(worker, move |w| {
            if let Some(name) = jiff::tz::TimeZone::system().iana_name() {
                Ok(w.alloc_string(name))
            } else {
                throw_baml_error(
                    w,
                    "errors.Io",
                    "could not determine the system's IANA timezone",
                );
                Err(())
            }
        })
    }
}

/// `baml.time._tz_offset_at(timezone: string, at_ns: bigint) -> int? throws never` (ASYNC)
#[unsafe(export_name = "__baml_rust_F_4_baml_1_4_time_16__utz_uoffset_uat")]
pub unsafe extern "C" fn baml_time_tz_offset_at(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    let timezone = unsafe { read_str_owned(arg(argv, 0)) };
    let at_ns = unsafe { read_bigint(arg(argv, 1)) };
    unsafe {
        start_ready_async(worker, move |_w| {
            let Ok(tz) = jiff::tz::TimeZone::get(&timezone) else {
                return Ok(Value::NULL);
            };
            let offset = tz.to_offset(saturating_timestamp(&at_ns));
            Ok(Value::int(i64::from(offset.seconds()) * NANOS_PER_SECOND))
        })
    }
}

/// `baml.time._tz_to_instant(timezone: string, civil_ns: bigint, disambiguation: string) -> bigint? throws root.errors.Io` (ASYNC)
#[unsafe(export_name = "__baml_rust_F_4_baml_1_4_time_17__utz_uto_uinstant")]
pub unsafe extern "C" fn baml_time_tz_to_instant(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    let timezone = unsafe { read_str_owned(arg(argv, 0)) };
    let civil_ns = unsafe { read_bigint(arg(argv, 1)) };
    let disambiguation = unsafe { read_str_owned(arg(argv, 2)) };
    unsafe {
        start_ready_async(worker, move |w| {
            let Ok(tz) = jiff::tz::TimeZone::get(&timezone) else {
                return Ok(Value::NULL);
            };
            let Some(civil) = i128::try_from(&civil_ns)
                .ok()
                .and_then(|ns| jiff::Timestamp::from_nanosecond(ns).ok())
                .map(|ts| ts.to_zoned(jiff::tz::TimeZone::UTC).datetime())
            else {
                throw_baml_error(
                    w,
                    "errors.Io",
                    "civil time is outside the supported year range",
                );
                return Err(());
            };
            let ambiguous = tz.to_ambiguous_timestamp(civil);
            let resolved = match disambiguation.as_str() {
                "earlier" => ambiguous.earlier(),
                "later" => ambiguous.later(),
                _ => ambiguous.compatible(),
            };
            match resolved {
                Ok(ts) => Ok(alloc_bigint(w, &BigInt::from(ts.as_nanosecond()))),
                Err(e) => {
                    throw_baml_error(
                        w,
                        "errors.Io",
                        &format!("cannot resolve civil time in timezone '{timezone}': {e}"),
                    );
                    Err(())
                }
            }
        })
    }
}
