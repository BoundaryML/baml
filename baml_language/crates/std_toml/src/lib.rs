#![allow(non_snake_case, non_camel_case_types)]

pub mod bindings;
mod glue;

use std::{fmt::Write as _, ptr::NonNull, str::FromStr as _};

use baml_native_rt::{
    BigInt as RtBigInt, Map, RawVal,
    heap::{ClassObject, InstanceObject, LangPackage, ObjectLayout, PackageKind, ThinPtr},
};
use indexmap::IndexMap;
use num_bigint::BigInt;
use time::{Date, Month, OffsetDateTime, macros::date};
use toml_edit::{DocumentMut, Item, TableLike};

use crate::bindings::{
    Any, GcThrow, Root, Scope, Str,
    errors::InvalidArgument,
    time::{PlainDate, PlainDateTime, PlainTime, ZonedDateTime},
    toml::{ParseError, Table},
};

const NANOS_PER_SECOND: i64 = 1_000_000_000;
const NANOS_PER_MINUTE: i64 = 60 * NANOS_PER_SECOND;
const NANOS_PER_HOUR: i64 = 60 * NANOS_PER_MINUTE;
const NANOS_PER_DAY: i128 = 24 * (NANOS_PER_HOUR as i128);
const UNIX_EPOCH_DATE: Date = date!(1970 - 01 - 01);

pub struct Natives;

impl crate::bindings::toml::Table::Rust for Natives {
    fn _to_string_impl<'s>(
        cx: &mut Scope<'s>,
        this: Root<'s, Table::Instance>,
    ) -> Result<Root<'s, Str>, GcThrow<'s, Root<'s, InvalidArgument::Instance>>> {
        let table_val = cx.raw_value(&this);
        match serialize_toml_table(cx, table_val) {
            Ok(text) => Ok(cx.alloc_str(&text)),
            Err(message) => Err(GcThrow::Error(
                cx.root_owned(InvalidArgument::Owned { message }),
            )),
        }
    }

    fn parse<'s>(
        cx: &mut Scope<'s>,
        s: Root<'s, Str>,
    ) -> Result<Root<'s, Table::Instance>, GcThrow<'s, Root<'s, ParseError::Instance>>> {
        let input = cx.str_as_str(&s).to_owned();
        let table = match ::toml::Table::from_str(&input) {
            Ok(t) => t,
            Err(e) => {
                return Err(GcThrow::Error(cx.root_owned(ParseError::Owned {
                    message: e.to_string(),
                })));
            }
        };

        convert_toml_table(cx, table, Some(&input))
            .map_err(|message| GcThrow::Error(cx.root_owned(ParseError::Owned { message })))
    }
}

// ============================================================================
// Parsing (`toml::Value` -> BAML `Value`)
// ============================================================================

fn convert_toml_value<'s>(
    cx: &mut Scope<'s>,
    value: ::toml::Value,
) -> Result<Root<'s, Any>, String> {
    match value {
        ::toml::Value::String(s) => {
            let rooted = cx.alloc_str(&s);
            let raw = cx.raw_value(&rooted);
            Ok(cx.root_value(raw))
        }
        ::toml::Value::Integer(i) => Ok(cx.root_value(RawVal::int(i))),
        ::toml::Value::Float(f) => Ok(cx.root_value(RawVal::float(f))),
        ::toml::Value::Boolean(b) => Ok(cx.root_value(RawVal::boolean(b))),
        ::toml::Value::Datetime(datetime) => convert_toml_datetime(cx, datetime),
        ::toml::Value::Array(values) => {
            let mut roots = Vec::with_capacity(values.len());
            for item in values {
                roots.push(convert_toml_value(cx, item)?);
            }
            let elems: Vec<RawVal> = roots.iter().map(|r| cx.raw_value(r)).collect();
            let arr = cx.alloc_array::<Any>(&elems);
            let raw = cx.raw_value(&arr);
            Ok(cx.root_value(raw))
        }
        ::toml::Value::Table(map) => {
            let tbl = convert_toml_table(cx, map, None)?;
            let raw = cx.raw_value(&tbl);
            Ok(cx.root_value(raw))
        }
    }
}

fn convert_toml_table<'s>(
    cx: &mut Scope<'s>,
    map: ::toml::Table,
    source: Option<&str>,
) -> Result<Root<'s, Table::Instance>, String> {
    let mut key_roots = Vec::with_capacity(map.len());
    let mut val_roots = Vec::with_capacity(map.len());
    for (k, v) in map {
        key_roots.push(cx.alloc_str(&k));
        val_roots.push(convert_toml_value(cx, v)?);
    }
    let keys: Vec<RawVal> = key_roots.iter().map(|r| cx.raw_value(r)).collect();
    let vals: Vec<RawVal> = val_roots.iter().map(|r| cx.raw_value(r)).collect();
    let map_root: Root<'s, Map<Str, Any>> = cx.alloc_map(&keys, &vals);
    let source_root = source.map(|src| cx.alloc_str(src));
    Ok(Table::alloc(cx, map_root, source_root, None))
}

fn convert_toml_datetime<'s>(
    cx: &mut Scope<'s>,
    datetime: ::toml::value::Datetime,
) -> Result<Root<'s, Any>, String> {
    let days = datetime
        .date
        .map(|d| {
            date_from_components(i64::from(d.year), i64::from(d.month), i64::from(d.day))
                .map(days_since_epoch)
                .map_err(|_| format!("invalid TOML date: {datetime}"))
        })
        .transpose()?;
    let time_ns = datetime.time.map(|t| {
        i64::from(t.hour) * NANOS_PER_HOUR
            + i64::from(t.minute) * NANOS_PER_MINUTE
            + i64::from(t.second) * NANOS_PER_SECOND
            + i64::from(t.nanosecond)
    });

    match (days, time_ns, datetime.offset) {
        // Offset Date-Time -> ZonedDateTime (fixed offset).
        (Some(days), Some(time_ns), Some(offset)) => {
            let offset_ns = match offset {
                ::toml::value::Offset::Z => 0,
                ::toml::value::Offset::Custom { minutes } => i64::from(minutes) * NANOS_PER_MINUTE,
            };
            let civil = i128::from(days) * NANOS_PER_DAY + i128::from(time_ns);
            let epoch = civil - i128::from(offset_ns);
            Ok(cx.root_owned(ZonedDateTime::Owned {
                _nanoseconds: RtBigInt(epoch.to_le_bytes().to_vec()),
                _offset_ns: Some(offset_ns),
                _iana: None,
            }))
        }
        // Local Date-Time -> PlainDateTime.
        (Some(days), Some(time_ns), None) => {
            let civil = i128::from(days) * NANOS_PER_DAY + i128::from(time_ns);
            Ok(cx.root_owned(PlainDateTime::Owned {
                _nanoseconds: RtBigInt(civil.to_le_bytes().to_vec()),
            }))
        }
        // Local Date -> PlainDate.
        (Some(days), None, None) => Ok(cx.root_owned(PlainDate::Owned { _days: days })),
        // Local Time -> PlainTime.
        (None, Some(time_ns), None) => Ok(cx.root_owned(PlainTime::Owned {
            _nanoseconds: time_ns,
        })),
        _ => Err(format!("invalid TOML datetime: {datetime}")),
    }
}

// ============================================================================
// Date/Time Conversion & Formatting Helpers
// ============================================================================

fn date_from_components(year: i64, month: i64, day: i64) -> Result<Date, String> {
    let y = i32::try_from(year).map_err(|_| format!("year {year} is out of range"))?;
    let m = u8::try_from(month)
        .ok()
        .and_then(|m| Month::try_from(m).ok())
        .ok_or_else(|| format!("month {month} is out of range [1, 12]"))?;
    let d = u8::try_from(day).map_err(|_| format!("day {day} is out of range"))?;
    Date::from_calendar_date(y, m, d)
        .map_err(|e| format!("invalid date {year:04}-{month:02}-{day:02}: {e}"))
}

fn days_since_epoch(date: Date) -> i64 {
    (date - UNIX_EPOCH_DATE).whole_days()
}

fn date_for_days(days: i64, what: &str) -> Result<Date, String> {
    UNIX_EPOCH_DATE
        .checked_add(::time::Duration::days(days))
        .ok_or_else(|| format!("{what}: date is outside the supported year range"))
}

fn civil_datetime(ns: &BigInt, what: &str) -> Result<OffsetDateTime, String> {
    i128::try_from(ns)
        .ok()
        .and_then(|n| OffsetDateTime::from_unix_timestamp_nanos(n).ok())
        .ok_or_else(|| format!("{what}: value is outside the supported year range"))
}

fn format_date_into(out: &mut String, date: Date) {
    let year = date.year();
    if year < 0 {
        let _ = write!(out, "-{:04}", -i64::from(year));
    } else {
        let _ = write!(out, "{year:04}");
    }
    let _ = write!(out, "-{:02}-{:02}", u8::from(date.month()), date.day());
}

fn format_clock_into(out: &mut String, hour: u8, minute: u8, second: u8, subsec_nanos: u32) {
    let _ = write!(out, "{hour:02}:{minute:02}:{second:02}");
    if subsec_nanos != 0 {
        let digits = format!("{subsec_nanos:09}");
        let _ = write!(out, ".{}", digits.trim_end_matches('0'));
    }
}

fn format_plain_date(days: i64) -> Result<String, String> {
    let date = date_for_days(days, "PlainDate.to_string")?;
    let mut out = String::new();
    format_date_into(&mut out, date);
    Ok(out)
}

fn format_plain_datetime(nanos: &BigInt) -> Result<String, String> {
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

fn format_plain_time(nanos: i64) -> String {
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

fn format_zoned_offset(epoch_ns: &BigInt, offset_ns: i64) -> Result<String, String> {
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

// ============================================================================
// Format-Preserving Serialization (`Table` -> `toml_edit::DocumentMut`)
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TomlClassKind {
    Table,
    PlainDate,
    PlainDateTime,
    PlainTime,
    ZonedDateTime,
}

#[allow(unsafe_code)]
fn classify_instance(cx: &Scope<'_>, value: RawVal) -> Option<TomlClassKind> {
    if cx.value_layout(value) != Some(ObjectLayout::Instance) {
        return None;
    }
    let ptr = value.as_ptr()?;
    let nn = NonNull::new(ptr.addr().as_ptr().cast::<()>())?;
    // SAFETY: layout was just checked to be `ObjectLayout::Instance`.
    let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(nn) };
    let cls_ptr: ThinPtr<ClassObject> = unsafe { *inst.as_ref().class() };
    let cls = unsafe { cls_ptr.as_ref() };

    let pkg_ptr = (*cls.package())?;
    let pkg = unsafe { pkg_ptr.as_ref() };
    let is_baml = matches!(pkg.kind, PackageKind::Language(LangPackage::Baml))
        || &*pkg.claimed_name == "baml";
    if !is_baml {
        return None;
    }

    let ns = cls.namespace_path().as_deref();
    let name: &str = cls.name();
    match (ns, name) {
        (Some("toml"), "Table") => Some(TomlClassKind::Table),
        (Some("time"), "PlainDate") => Some(TomlClassKind::PlainDate),
        (Some("time"), "PlainDateTime") => Some(TomlClassKind::PlainDateTime),
        (Some("time"), "PlainTime") => Some(TomlClassKind::PlainTime),
        (Some("time"), "ZonedDateTime") => Some(TomlClassKind::ZonedDateTime),
        _ => None,
    }
}

fn is_string_val(cx: &Scope<'_>, val: RawVal) -> bool {
    matches!(
        cx.value_layout(val),
        Some(ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice)
    )
}

enum Node {
    Scalar(toml_edit::Value),
    Array(Vec<Node>),
    Table {
        items: IndexMap<String, Node>,
        renamed: IndexMap<String, Option<String>>,
    },
}

fn serialize_toml_table(cx: &Scope<'_>, table_val: RawVal) -> Result<String, String> {
    let source_val = cx.raw_instance_get_field(table_val, 1);
    let mut document = if source_val.is_null() {
        DocumentMut::new()
    } else {
        if !is_string_val(cx, source_val) {
            return Err("TOML _source must be a string".to_owned());
        }
        let src = cx.raw_str(source_val);
        src.parse::<DocumentMut>().map_err(|e| e.to_string())?
    };

    let node = snapshot(cx, table_val, &mut Vec::new())?;
    reconcile(document.as_item_mut(), &node);
    Ok(document.to_string())
}

fn snapshot(cx: &Scope<'_>, value: RawVal, active: &mut Vec<usize>) -> Result<Node, String> {
    if let Some(b) = value.as_boolean() {
        return Ok(Node::Scalar(b.into()));
    }
    if let Some(i) = value.as_int() {
        return Ok(Node::Scalar(i.into()));
    }
    if let Some(f) = value.as_float() {
        return Ok(Node::Scalar(f.into()));
    }
    let Some(layout) = cx.value_layout(value) else {
        return Err("Value is not a TOML item".to_owned());
    };

    let ptr_addr = value.as_ptr().map_or(0, |p| p.addr().as_ptr() as usize);
    if active.contains(&ptr_addr) || active.len() >= 128 {
        return Err("TOML values must be acyclic and at most 128 levels deep".to_owned());
    }
    active.push(ptr_addr);

    let result = match layout {
        ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice => {
            Ok(Node::Scalar(cx.raw_str(value).into()))
        }
        ObjectLayout::Array => {
            let len = cx.raw_array_len(value);
            let mut out = Vec::with_capacity(len);
            for i in 0..len {
                if let Some(v) = cx.raw_array_get(value, i) {
                    out.push(snapshot(cx, v, active)?);
                }
            }
            Ok(Node::Array(out))
        }
        ObjectLayout::Instance => snapshot_instance(cx, value, active),
        _ => Err("Value is not a TOML item".to_owned()),
    };

    active.pop();
    result
}

fn snapshot_instance(
    cx: &Scope<'_>,
    value: RawVal,
    active: &mut Vec<usize>,
) -> Result<Node, String> {
    let Some(kind) = classify_instance(cx, value) else {
        return Err("Value is not a TOML item".to_owned());
    };

    if kind == TomlClassKind::Table {
        let items_val = cx.raw_instance_get_field(value, 0);
        if cx.value_layout(items_val) != Some(ObjectLayout::Map) {
            return Err("TOML Table.items must be a map".to_owned());
        }
        let mut items = IndexMap::new();
        let len = cx.raw_map_len(items_val);
        for i in 0..len {
            if let Some((k, v)) = cx.raw_map_entry(items_val, i) {
                if !is_string_val(cx, k) {
                    return Err("TOML table keys must be strings".to_owned());
                }
                let key = cx.raw_str(k).to_owned();
                let node = snapshot(cx, v, active)?;
                items.insert(key, node);
            }
        }

        let names_val = cx.raw_instance_get_field(value, 2);
        let mut renamed = IndexMap::new();
        if !names_val.is_null() {
            if cx.value_layout(names_val) != Some(ObjectLayout::Map) {
                return Err("TOML Table._renamed must be a map".to_owned());
            }
            let rlen = cx.raw_map_len(names_val);
            for i in 0..rlen {
                if let Some((k, v)) = cx.raw_map_entry(names_val, i) {
                    if !is_string_val(cx, k) {
                        return Err("TOML _renamed keys must be strings".to_owned());
                    }
                    let key = cx.raw_str(k).to_owned();
                    let source = if v.is_null() {
                        None
                    } else if is_string_val(cx, v) {
                        Some(cx.raw_str(v).to_owned())
                    } else {
                        return Err("TOML _renamed values must be string or null".to_owned());
                    };
                    renamed.insert(key, source);
                }
            }
        }
        return Ok(Node::Table { items, renamed });
    }

    let text = match kind {
        TomlClassKind::PlainDate => {
            let days = cx.raw_instance_get_field(value, 0).as_int().unwrap_or(0);
            format_plain_date(days)?
        }
        TomlClassKind::PlainDateTime => {
            let nanos = BigInt::from_signed_bytes_le(
                &cx.raw_bigint_le_bytes(cx.raw_instance_get_field(value, 0)),
            );
            format_plain_datetime(&nanos)?
        }
        TomlClassKind::PlainTime => {
            let nanos = cx.raw_instance_get_field(value, 0).as_int().unwrap_or(0);
            format_plain_time(nanos)
        }
        TomlClassKind::ZonedDateTime => {
            let nanos = BigInt::from_signed_bytes_le(
                &cx.raw_bigint_le_bytes(cx.raw_instance_get_field(value, 0)),
            );
            // TOML has offsets, not IANA zone identifiers. Named zones serialize as
            // UTC while preserving the absolute instant.
            let offset = cx.raw_instance_get_field(value, 1).as_int().unwrap_or(0);
            if offset % NANOS_PER_MINUTE != 0 {
                return Err("TOML offsets must be whole minutes".to_owned());
            }
            format_zoned_offset(&nanos, offset)?
        }
        TomlClassKind::Table => unreachable!(),
    };

    let datetime = text
        .as_str()
        .parse::<toml_edit::Datetime>()
        .map_err(|e| e.to_string())?;
    Ok(Node::Scalar(datetime.into()))
}

fn as_value(node: &Node) -> toml_edit::Value {
    match node {
        Node::Scalar(value) => value.clone(),
        Node::Array(values) => {
            let mut array = toml_edit::Array::new();
            for value in values {
                array.push(as_value(value));
            }
            toml_edit::Value::Array(array)
        }
        Node::Table { items, .. } => {
            let mut table = toml_edit::InlineTable::new();
            for (key, value) in items {
                table.insert(key, as_value(value));
            }
            toml_edit::Value::InlineTable(table)
        }
    }
}

/// Compare scalar values without treating equivalent zero-offset spellings as edits.
fn scalar_eq(left: &toml_edit::Value, right: &toml_edit::Value) -> bool {
    use toml_edit::Value as V;
    match (left, right) {
        (V::String(a), V::String(b)) => a.value() == b.value(),
        (V::Integer(a), V::Integer(b)) => a.value() == b.value(),
        (V::Float(a), V::Float(b)) => a.value().to_bits() == b.value().to_bits(),
        (V::Boolean(a), V::Boolean(b)) => a.value() == b.value(),
        (V::Datetime(a), V::Datetime(b)) => {
            let offset = |value: &toml_edit::Datetime| {
                value.offset.map(|offset| match offset {
                    toml_edit::Offset::Z => 0,
                    toml_edit::Offset::Custom { minutes } => minutes,
                })
            };
            a.value().date == b.value().date
                && a.value().time == b.value().time
                && offset(a.value()) == offset(b.value())
        }
        _ => false,
    }
}

fn reconcile_table(
    table: &mut dyn TableLike,
    items: &IndexMap<String, Node>,
    renamed: &IndexMap<String, Option<String>>,
    inline: bool,
) {
    // Capture all original entries before inserting destinations. Otherwise
    // a key swap overwrites the next source and loses its comments/formatting.
    let mut moved = Vec::new();
    for (to, from) in renamed {
        if let Some(from) = from
            && to != from
            && let Some(key) = table.key(from).cloned()
            && let Some(item) = table.remove(from)
        {
            moved.push((to, key, item));
        }
    }
    // New entries must not inherit an earlier, removed entry's comments.
    // Do this after capturing moves so a reused source name cannot erase them.
    for (key, source) in renamed {
        if source.is_none() {
            table.remove(key);
        }
    }
    for (to, key, item) in moved {
        let mut new_key = toml_edit::Key::new(to);
        *new_key.leaf_decor_mut() = key.leaf_decor().clone();
        table.remove(to);
        table.entry_format(&new_key).or_insert(item);
    }
    let removed: Vec<_> = table
        .iter()
        .filter(|(k, _)| !items.contains_key(*k))
        .map(|(k, _)| k.to_owned())
        .collect();
    for key in removed {
        table.remove(&key);
    }
    for (key, value) in items {
        let entry = table.entry(key).or_insert(Item::None);
        reconcile(entry, value);
        if inline && !entry.is_value() {
            *entry = Item::Value(
                std::mem::take(entry)
                    .into_value()
                    .expect("TOML array and table items convert to values"),
            );
        }
    }
}

fn reconcile(item: &mut Item, node: &Node) {
    match node {
        Node::Table { items, renamed } => {
            if item.as_table_like().is_none() {
                let mut table = toml_edit::Table::new();
                if let Some(old) = item.as_value() {
                    *table.decor_mut() = old.decor().clone();
                }
                *item = Item::Table(table);
            }
            let inline = item.is_inline_table();
            reconcile_table(
                item.as_table_like_mut().expect("table initialized"),
                items,
                renamed,
                inline,
            );
        }
        Node::Array(values) => {
            if let Some(tables) = item.as_array_of_tables_mut()
                && !values.is_empty()
                && values.iter().all(|v| matches!(v, Node::Table { .. }))
            {
                while tables.len() > values.len() {
                    tables.remove(tables.len() - 1);
                }
                for (index, value) in values.iter().enumerate() {
                    if index >= tables.len() {
                        tables.push(toml_edit::Table::new());
                    }
                    if let Node::Table { items, renamed } = value {
                        reconcile_table(
                            tables.get_mut(index).expect("table initialized"),
                            items,
                            renamed,
                            false,
                        );
                    }
                }
                return;
            }
            if let Some(array) = item.as_array_mut() {
                while array.len() > values.len() {
                    array.remove(array.len() - 1);
                }
                for (index, node) in values.iter().enumerate() {
                    if let Some(value) = array.get_mut(index) {
                        let mut entry = Item::Value(value.clone());
                        reconcile(&mut entry, node);
                        // Array entries are values, so a newly inserted table
                        // must be inline rather than a document section.
                        *value = entry.into_value().unwrap_or_else(|_| as_value(node));
                    } else {
                        array.push(as_value(node));
                    }
                }
            } else {
                replace_value(item, as_value(node));
            }
        }
        Node::Scalar(value) => {
            if !item.as_value().is_some_and(|old| scalar_eq(old, value)) {
                replace_value(item, value.clone());
            }
        }
    }
}

fn replace_value(item: &mut Item, mut value: toml_edit::Value) {
    if let Some(old) = item.as_value() {
        *value.decor_mut() = old.decor().clone();
    }
    *item = Item::Value(value);
}
