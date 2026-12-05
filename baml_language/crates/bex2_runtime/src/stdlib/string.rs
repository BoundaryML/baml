//! Native C-ABI implementations for `baml.String` stdlib methods.

use baml_heap2_types::Value;
use bex2_heap::OSWorker;

use super::{
    alloc_int_array, alloc_string_array, arg, read_int, read_int_array, throw_baml_error, write_out,
};
use crate::ops::read_str;

fn resolve_char_at(s: &str, idx: i64) -> Option<char> {
    if idx >= 0 {
        usize::try_from(idx).ok().and_then(|i| s.chars().nth(i))
    } else {
        let char_len = s.chars().count();
        #[allow(clippy::cast_possible_wrap)]
        let resolved = idx.checked_add(char_len as i64)?;
        usize::try_from(resolved)
            .ok()
            .and_then(|i| s.chars().nth(i))
    }
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_15_to_ulower_ucase")]
pub unsafe extern "C" fn string_to_lower_case(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let lower = unsafe { read_str(arg(argv, 0)) }
        .unwrap_or("")
        .to_lowercase();
    let w = unsafe { &mut *worker };
    let val = w.alloc_string(&lower);
    unsafe { write_out(out, val) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_15_to_uupper_ucase")]
pub unsafe extern "C" fn string_to_upper_case(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let upper = unsafe { read_str(arg(argv, 0)) }
        .unwrap_or("")
        .to_uppercase();
    let w = unsafe { &mut *worker };
    let val = w.alloc_string(&upper);
    unsafe { write_out(out, val) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_4_trim")]
pub unsafe extern "C" fn string_trim(worker: *mut OSWorker, argv: *const Value, out: *mut Value) {
    let trimmed = unsafe { read_str(arg(argv, 0)) }
        .unwrap_or("")
        .trim()
        .to_owned();
    let w = unsafe { &mut *worker };
    let val = w.alloc_string(&trimmed);
    unsafe { write_out(out, val) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_11_trim_ustart")]
pub unsafe extern "C" fn string_trim_start(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let trimmed = unsafe { read_str(arg(argv, 0)) }
        .unwrap_or("")
        .trim_start()
        .to_owned();
    let w = unsafe { &mut *worker };
    let val = w.alloc_string(&trimmed);
    unsafe { write_out(out, val) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_9_trim_uend")]
pub unsafe extern "C" fn string_trim_end(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let trimmed = unsafe { read_str(arg(argv, 0)) }
        .unwrap_or("")
        .trim_end()
        .to_owned();
    let w = unsafe { &mut *worker };
    let val = w.alloc_string(&trimmed);
    unsafe { write_out(out, val) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_8_includes")]
pub unsafe extern "C" fn string_includes(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    let search = unsafe { read_str(arg(argv, 1)) }.unwrap_or("");
    unsafe { write_out(out, Value::bool(s.contains(search))) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_12_starts_uwith")]
pub unsafe extern "C" fn string_starts_with(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    let prefix = unsafe { read_str(arg(argv, 1)) }.unwrap_or("");
    unsafe { write_out(out, Value::bool(s.starts_with(prefix))) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_10_ends_uwith")]
pub unsafe extern "C" fn string_ends_with(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    let suffix = unsafe { read_str(arg(argv, 1)) }.unwrap_or("");
    unsafe { write_out(out, Value::bool(s.ends_with(suffix))) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_5_split")]
pub unsafe extern "C" fn string_split(worker: *mut OSWorker, argv: *const Value, out: *mut Value) {
    let parts: Vec<String> = {
        let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
        let delimiter = unsafe { read_str(arg(argv, 1)) }.unwrap_or("");
        if delimiter.is_empty() {
            s.chars().map(|c| c.to_string()).collect()
        } else {
            s.split(delimiter).map(str::to_owned).collect()
        }
    };
    let w = unsafe { &mut *worker };
    let val = alloc_string_array(w, &parts);
    unsafe { write_out(out, val) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_5_lines")]
pub unsafe extern "C" fn string_lines(worker: *mut OSWorker, argv: *const Value, out: *mut Value) {
    let parts: Vec<String> = {
        let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
        s.lines().map(str::to_owned).collect()
    };
    let w = unsafe { &mut *worker };
    let val = alloc_string_array(w, &parts);
    unsafe { write_out(out, val) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_9_index_uof")]
pub unsafe extern "C" fn string_index_of(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    let search = unsafe { read_str(arg(argv, 1)) }.unwrap_or("");
    let val = if search.is_empty() {
        Value::int(0)
    } else if let Some(byte_idx) = s.find(search) {
        #[allow(clippy::cast_possible_wrap)]
        let char_idx = s[..byte_idx].chars().count() as i64;
        Value::int(char_idx)
    } else {
        Value::NULL
    };
    unsafe { write_out(out, val) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_15_last_uindex_uof")]
pub unsafe extern "C" fn string_last_index_of(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    let search = unsafe { read_str(arg(argv, 1)) }.unwrap_or("");
    let val = if search.is_empty() {
        #[allow(clippy::cast_possible_wrap)]
        let char_len = s.chars().count() as i64;
        Value::int(char_len)
    } else if let Some(byte_idx) = s.rfind(search) {
        #[allow(clippy::cast_possible_wrap)]
        let char_idx = s[..byte_idx].chars().count() as i64;
        Value::int(char_idx)
    } else {
        Value::NULL
    };
    unsafe { write_out(out, val) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_2_at")]
pub unsafe extern "C" fn string_at(worker: *mut OSWorker, argv: *const Value, out: *mut Value) {
    let ch = {
        let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
        let idx = read_int(unsafe { arg(argv, 1) });
        resolve_char_at(s, idx)
    };
    let val = match ch {
        Some(c) => {
            let mut buf = [0u8; 4];
            let encoded = c.encode_utf8(&mut buf);
            let w = unsafe { &mut *worker };
            w.alloc_string(encoded)
        }
        None => Value::NULL,
    };
    unsafe { write_out(out, val) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_15_code_upoint_uat")]
pub unsafe extern "C" fn string_code_point_at(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    let idx = read_int(unsafe { arg(argv, 1) });
    let val = resolve_char_at(s, idx).map_or(Value::NULL, |c| Value::int(i64::from(u32::from(c))));
    unsafe { write_out(out, val) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_6_repeat")]
pub unsafe extern "C" fn string_repeat(worker: *mut OSWorker, argv: *const Value, out: *mut Value) {
    let repeated = {
        let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
        let count = read_int(unsafe { arg(argv, 1) });
        let n = usize::try_from(count.max(0)).unwrap_or(0);
        s.repeat(n)
    };
    let w = unsafe { &mut *worker };
    let val = w.alloc_string(&repeated);
    unsafe { write_out(out, val) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_18__ureplace_uliteral")]
pub unsafe extern "C" fn string_replace_literal(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let replaced = {
        let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
        let search = unsafe { read_str(arg(argv, 1)) }.unwrap_or("");
        let replacement = unsafe { read_str(arg(argv, 2)) }.unwrap_or("");
        s.replacen(search, replacement, 1)
    };
    let w = unsafe { &mut *worker };
    let val = w.alloc_string(&replaced);
    unsafe { write_out(out, val) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_23__ureplace_uall_uliteral")]
pub unsafe extern "C" fn string_replace_all_literal(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let replaced = {
        let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
        let search = unsafe { read_str(arg(argv, 1)) }.unwrap_or("");
        let replacement = unsafe { read_str(arg(argv, 2)) }.unwrap_or("");
        s.replace(search, replacement)
    };
    let w = unsafe { &mut *worker };
    let val = w.alloc_string(&replaced);
    unsafe { write_out(out, val) };
}

// ============================================================================
// Unicode Character-Class Predicates
// ============================================================================

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_11_is_unumeric")]
pub unsafe extern "C" fn string_is_numeric(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    unsafe { write_out(out, Value::bool(s.chars().all(char::is_numeric))) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_14_is_ualphabetic")]
pub unsafe extern "C" fn string_is_alphabetic(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    unsafe { write_out(out, Value::bool(s.chars().all(char::is_alphabetic))) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_16_is_ualphanumeric")]
pub unsafe extern "C" fn string_is_alphanumeric(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    unsafe { write_out(out, Value::bool(s.chars().all(char::is_alphanumeric))) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_13_is_uuppercase")]
pub unsafe extern "C" fn string_is_uppercase(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    unsafe { write_out(out, Value::bool(s.chars().all(char::is_uppercase))) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_13_is_ulowercase")]
pub unsafe extern "C" fn string_is_lowercase(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    unsafe { write_out(out, Value::bool(s.chars().all(char::is_lowercase))) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_14_is_uwhitespace")]
pub unsafe extern "C" fn string_is_whitespace(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    unsafe { write_out(out, Value::bool(s.chars().all(char::is_whitespace))) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_11_is_ucontrol")]
pub unsafe extern "C" fn string_is_control(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    unsafe { write_out(out, Value::bool(s.chars().all(char::is_control))) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_11_is_ugraphic")]
pub unsafe extern "C" fn string_is_graphic(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    let res = s.chars().all(|c| !c.is_control() && !c.is_whitespace());
    unsafe { write_out(out, Value::bool(res)) };
}

// ============================================================================
// ASCII-Only Character-Class Predicates
// ============================================================================

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_9_is_uascii")]
pub unsafe extern "C" fn string_is_ascii(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    unsafe { write_out(out, Value::bool(s.is_ascii())) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_18_is_uascii_unumeric")]
pub unsafe extern "C" fn string_is_ascii_numeric(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    unsafe { write_out(out, Value::bool(s.chars().all(|c| c.is_ascii_digit()))) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_21_is_uascii_ualphabetic")]
pub unsafe extern "C" fn string_is_ascii_alphabetic(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    unsafe { write_out(out, Value::bool(s.chars().all(|c| c.is_ascii_alphabetic()))) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_23_is_uascii_ualphanumeric")]
pub unsafe extern "C" fn string_is_ascii_alphanumeric(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    unsafe {
        write_out(
            out,
            Value::bool(s.chars().all(|c| c.is_ascii_alphanumeric())),
        );
    };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_20_is_uascii_uuppercase")]
pub unsafe extern "C" fn string_is_ascii_uppercase(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    unsafe { write_out(out, Value::bool(s.chars().all(|c| c.is_ascii_uppercase()))) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_20_is_uascii_ulowercase")]
pub unsafe extern "C" fn string_is_ascii_lowercase(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    unsafe { write_out(out, Value::bool(s.chars().all(|c| c.is_ascii_lowercase()))) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_21_is_uascii_uwhitespace")]
pub unsafe extern "C" fn string_is_ascii_whitespace(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    unsafe { write_out(out, Value::bool(s.chars().all(|c| c.is_ascii_whitespace()))) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_18_is_uascii_ucontrol")]
pub unsafe extern "C" fn string_is_ascii_control(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    unsafe { write_out(out, Value::bool(s.chars().all(|c| c.is_ascii_control()))) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_18_is_uascii_ugraphic")]
pub unsafe extern "C" fn string_is_ascii_graphic(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    unsafe { write_out(out, Value::bool(s.chars().all(|c| c.is_ascii_graphic()))) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_14_is_uascii_uhex")]
pub unsafe extern "C" fn string_is_ascii_hex(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    unsafe { write_out(out, Value::bool(s.chars().all(|c| c.is_ascii_hexdigit()))) };
}

// ============================================================================
// Code Points
// ============================================================================

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_16_to_ucode_upoints")]
pub unsafe extern "C" fn string_to_code_points(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let points: Vec<i64> = {
        let s = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
        s.chars().map(|c| i64::from(u32::from(c))).collect()
    };
    let w = unsafe { &mut *worker };
    let val = alloc_int_array(w, &points);
    unsafe { write_out(out, val) };
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_String_18_from_ucode_upoints")]
pub unsafe extern "C" fn string_from_code_points(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let code_points = unsafe { read_int_array(arg(argv, 0)) };
    let w = unsafe { &mut *worker };
    let mut result = String::with_capacity(code_points.len());
    for (i, n) in code_points.into_iter().enumerate() {
        let Some(cp) = u32::try_from(n).ok().and_then(char::from_u32) else {
            throw_baml_error(
                w,
                "errors.InvalidArgument",
                &format!(
                    "string.from_code_points: value {n} at index {i} is not a valid Unicode code point (must be in [0, 0x10FFFF] and not a surrogate)"
                ),
            );
            unsafe { write_out(out, Value::NULL) };
            return;
        };
        result.push(cp);
    }
    let val = w.alloc_string(&result);
    unsafe { write_out(out, val) };
}
