//! Native BEP-092 C-ABI implementations for `baml.toml.Table`:
//! - `baml.toml.Table.parse(s: string) -> Table throws ParseError`
//! - `baml.toml.Table._to_string_impl(self) -> string throws root.errors.InvalidArgument`
//!
//! Format-preserving TOML serialization reconciles BAML `Table` values against
//! `_source` via `toml_edit::DocumentMut`, preserving untouched comments and
//! formatting while honoring `_renamed`.

use std::{fmt::Write as _, str::FromStr as _};

use baml_heap2_types::{ClassObject, ThinPtr, Value, tag};
use bex2_heap::OSWorker;
use indexmap::IndexMap;
use num_bigint::BigInt;
use time::{Date, Month, OffsetDateTime, macros::date};
use toml_edit::{DocumentMut, Item, TableLike};

use super::{
    alloc_baml_instance, alloc_string_keyed_map, alloc_value_array, arg, instance_class_ptr,
    read_bigint, read_bool, read_float, read_instance_field, read_int, read_int_opt,
    read_str_owned, read_value_array, read_value_map, throw_baml_error, write_out,
};
use crate::native_abi::lookup_class;

const NANOS_PER_SECOND: i64 = 1_000_000_000;
const NANOS_PER_MINUTE: i64 = 60 * NANOS_PER_SECOND;
const NANOS_PER_HOUR: i64 = 60 * NANOS_PER_MINUTE;
const NANOS_PER_DAY: i128 = 24 * (NANOS_PER_HOUR as i128);
const UNIX_EPOCH_DATE: Date = date!(1970 - 01 - 01);

#[unsafe(export_name = "__baml_rust_M_4_baml_1_4_toml_5_Table_5_parse")]
pub unsafe extern "C" fn baml_toml_table_parse(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let input = unsafe { read_str_owned(arg(argv, 0)) };

    let table = match ::toml::Table::from_str(&input) {
        Ok(t) => t,
        Err(e) => {
            throw_baml_error(w, "toml.ParseError", &e.to_string());
            unsafe { write_out(out, Value::NULL) };
            return;
        }
    };

    match convert_toml_table(w, table, Some(&input)) {
        Ok(val) => unsafe { write_out(out, val) },
        Err(msg) => {
            throw_baml_error(w, "toml.ParseError", &msg);
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

#[unsafe(export_name = "__baml_rust_M_4_baml_1_4_toml_5_Table_18__uto_ustring_uimpl")]
pub unsafe extern "C" fn baml_toml_table_to_string_impl(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let table_val = unsafe { arg(argv, 0) };

    match serialize_toml_table(table_val) {
        Ok(text) => {
            let val = w.alloc_string(&text);
            unsafe { write_out(out, val) };
        }
        Err(msg) => {
            throw_baml_error(w, "errors.InvalidArgument", &msg);
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

// ============================================================================
// Parsing (`toml::Value` -> BAML `Value`)
// ============================================================================

fn convert_toml_value(w: &mut OSWorker, value: ::toml::Value) -> Result<Value, String> {
    match value {
        ::toml::Value::String(s) => Ok(w.alloc_string(&s)),
        ::toml::Value::Integer(i) => Ok(Value::int(i)),
        ::toml::Value::Float(f) => Ok(Value::float(f)),
        ::toml::Value::Boolean(b) => Ok(Value::bool(b)),
        ::toml::Value::Datetime(datetime) => convert_toml_datetime(w, datetime),
        ::toml::Value::Array(values) => {
            let mark = w.root_mark();
            let mut roots = Vec::with_capacity(values.len());
            for item in values {
                match convert_toml_value(w, item) {
                    Ok(v) => roots.push(w.push_root(v)),
                    Err(msg) => {
                        w.pop_roots_to(mark);
                        return Err(msg);
                    }
                }
            }
            let elems: Vec<Value> = roots.into_iter().map(|r| w.get_root(r)).collect();
            let arr = alloc_value_array(w, &elems);
            w.pop_roots_to(mark);
            Ok(arr)
        }
        ::toml::Value::Table(map) => convert_toml_table(w, map, None),
    }
}

fn convert_toml_table(
    w: &mut OSWorker,
    map: ::toml::Table,
    source: Option<&str>,
) -> Result<Value, String> {
    let mark = w.root_mark();
    let mut entries: Vec<(String, usize)> = Vec::with_capacity(map.len());
    for (k, v) in map {
        match convert_toml_value(w, v) {
            Ok(val) => {
                let r = w.push_root(val);
                entries.push((k, r));
            }
            Err(msg) => {
                w.pop_roots_to(mark);
                return Err(msg);
            }
        }
    }
    let pairs: Vec<(String, Value)> = entries
        .into_iter()
        .map(|(k, r)| (k, w.get_root(r)))
        .collect();
    let map_val = alloc_string_keyed_map(w, pairs);
    let r_map = w.push_root(map_val);
    let source_val = match source {
        Some(src) => w.alloc_string(src),
        None => Value::NULL,
    };
    let cur_map = w.get_root(r_map);
    let inst = alloc_baml_instance(w, "toml.Table", &[cur_map, source_val, Value::NULL]);
    w.pop_roots_to(mark);
    Ok(inst)
}

fn convert_toml_datetime(
    w: &mut OSWorker,
    datetime: ::toml::value::Datetime,
) -> Result<Value, String> {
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
            let epoch_val = w.alloc_bigint_i128(epoch);
            Ok(alloc_baml_instance(
                w,
                "time.ZonedDateTime",
                &[epoch_val, Value::int(offset_ns), Value::NULL],
            ))
        }
        // Local Date-Time -> PlainDateTime.
        (Some(days), Some(time_ns), None) => {
            let civil = i128::from(days) * NANOS_PER_DAY + i128::from(time_ns);
            let civil_val = w.alloc_bigint_i128(civil);
            Ok(alloc_baml_instance(w, "time.PlainDateTime", &[civil_val]))
        }
        // Local Date -> PlainDate.
        (Some(days), None, None) => Ok(alloc_baml_instance(
            w,
            "time.PlainDate",
            &[Value::int(days)],
        )),
        // Local Time -> PlainTime.
        (None, Some(time_ns), None) => Ok(alloc_baml_instance(
            w,
            "time.PlainTime",
            &[Value::int(time_ns)],
        )),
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
        .checked_add(time::Duration::days(days))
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

struct TomlClasses {
    toml_table: Option<ThinPtr<ClassObject>>,
    plain_date: Option<ThinPtr<ClassObject>>,
    plain_datetime: Option<ThinPtr<ClassObject>>,
    plain_time: Option<ThinPtr<ClassObject>>,
    zoned_datetime: Option<ThinPtr<ClassObject>>,
}

impl TomlClasses {
    fn resolve() -> Self {
        Self {
            toml_table: lookup_class("baml", "toml.Table"),
            plain_date: lookup_class("baml", "time.PlainDate"),
            plain_datetime: lookup_class("baml", "time.PlainDateTime"),
            plain_time: lookup_class("baml", "time.PlainTime"),
            zoned_datetime: lookup_class("baml", "time.ZonedDateTime"),
        }
    }
}

enum Node {
    Scalar(toml_edit::Value),
    Array(Vec<Node>),
    Table {
        items: IndexMap<String, Node>,
        renamed: IndexMap<String, Option<String>>,
    },
}

fn serialize_toml_table(table_val: Value) -> Result<String, String> {
    let classes = TomlClasses::resolve();
    let source_val = unsafe { read_instance_field(table_val, 1) };
    let mut document = if source_val.is_null() {
        DocumentMut::new()
    } else {
        if !source_val.is_string() {
            return Err("TOML _source must be a string".to_string());
        }
        let src = unsafe { read_str_owned(source_val) };
        src.parse::<DocumentMut>().map_err(|e| e.to_string())?
    };

    let node = snapshot(&classes, table_val, &mut Vec::new())?;
    reconcile(document.as_item_mut(), &node);
    Ok(document.to_string())
}

fn snapshot(classes: &TomlClasses, value: Value, active: &mut Vec<usize>) -> Result<Node, String> {
    match value.type_id() {
        tag::BOOL => return Ok(Node::Scalar(read_bool(value).into())),
        tag::INT => return Ok(Node::Scalar(read_int(value).into())),
        tag::FLOAT => return Ok(Node::Scalar(read_float(value).into())),
        tid if tag::is_heap_tag(tid) => {}
        _ => return Err("Value is not a TOML item".to_string()),
    }

    let ptr_addr = value.as_ptr_unchecked() as usize;
    if active.contains(&ptr_addr) || active.len() >= 128 {
        return Err("TOML values must be acyclic and at most 128 levels deep".to_string());
    }
    active.push(ptr_addr);

    let result = match value.type_id() {
        tag::SMOL_STRING | tag::STRING | tag::STRING_SLICE => {
            let s = unsafe { read_str_owned(value) };
            Ok(Node::Scalar(s.as_str().into()))
        }
        tag::ARRAY => {
            let values = unsafe { read_value_array(value) };
            values
                .into_iter()
                .map(|v| snapshot(classes, v, active))
                .collect::<Result<Vec<_>, _>>()
                .map(Node::Array)
        }
        tag::INSTANCE => snapshot_instance(classes, value, active),
        _ => Err("Value is not a TOML item".to_string()),
    };

    active.pop();
    result
}

fn snapshot_instance(
    classes: &TomlClasses,
    value: Value,
    active: &mut Vec<usize>,
) -> Result<Node, String> {
    let Some(cls) = (unsafe { instance_class_ptr(value) }) else {
        return Err("Value is not a TOML item".to_string());
    };

    if Some(cls) == classes.toml_table {
        let items_val = unsafe { read_instance_field(value, 0) };
        if items_val.type_id() != tag::MAP {
            return Err("TOML Table.items must be a map".to_string());
        }
        let mut items = IndexMap::new();
        for (k, v) in unsafe { read_value_map(items_val) } {
            if !k.is_string() {
                return Err("TOML table keys must be strings".to_string());
            }
            let key = unsafe { read_str_owned(k) };
            let node = snapshot(classes, v, active)?;
            items.insert(key, node);
        }

        let names_val = unsafe { read_instance_field(value, 2) };
        let mut renamed = IndexMap::new();
        if !names_val.is_null() {
            if names_val.type_id() != tag::MAP {
                return Err("TOML Table._renamed must be a map".to_string());
            }
            for (k, v) in unsafe { read_value_map(names_val) } {
                if !k.is_string() {
                    return Err("TOML _renamed keys must be strings".to_string());
                }
                let key = unsafe { read_str_owned(k) };
                let source = if v.is_null() {
                    None
                } else if v.is_string() {
                    Some(unsafe { read_str_owned(v) })
                } else {
                    return Err("TOML _renamed values must be string or null".to_string());
                };
                renamed.insert(key, source);
            }
        }
        return Ok(Node::Table { items, renamed });
    }

    let text = if Some(cls) == classes.plain_date {
        let days = read_int(unsafe { read_instance_field(value, 0) });
        format_plain_date(days)?
    } else if Some(cls) == classes.plain_datetime {
        let nanos = unsafe { read_bigint(read_instance_field(value, 0)) };
        format_plain_datetime(&nanos)?
    } else if Some(cls) == classes.plain_time {
        let nanos = read_int(unsafe { read_instance_field(value, 0) });
        format_plain_time(nanos)
    } else if Some(cls) == classes.zoned_datetime {
        let nanos = unsafe { read_bigint(read_instance_field(value, 0)) };
        // TOML has offsets, not IANA zone identifiers. Named zones serialize as
        // UTC while preserving the absolute instant.
        let offset = read_int_opt(unsafe { read_instance_field(value, 1) }).unwrap_or(0);
        if offset % NANOS_PER_MINUTE != 0 {
            return Err("TOML offsets must be whole minutes".to_string());
        }
        format_zoned_offset(&nanos, offset)?
    } else {
        return Err("Value is not a TOML item".to_string());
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
        .map(|(k, _)| k.to_string())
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
