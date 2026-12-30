//! Lean JSON encoder and value printer for [`crate::embed`]. Decoding is
//! [`crate::json_decode`]'s.
//!
//! Keeps wasm32 binaries free of `serde_json`, `BTreeMap`, `baml_type::normalize`,
//! `baml_type::family`, `resumable::Driver`, `reflect`, and `num_bigint` arithmetic
//! when a program does not use custom `FromJson`/`ToJson`/`ToString` hooks. Programs
//! that do define custom hooks register the full resumable codec automatically
//! via [`crate::embed::install_full_codec`].

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::too_many_lines
)]

use std::{fmt::Write as _, ptr::NonNull};

use bex2_abi::{
    OSWorker, array_storage_data_ptr, bigint_limbs_ptr, instance_slots_ptr, tuple_data_ptr,
    value_as_raw_ptr, value_layout,
};
use bex2_heap_types::{
    ArrayObject, BigIntObject, BytesObject, CellObject, ClassField, EnumVariantObject,
    InstanceObject, ObjectLayout, ThinPtr, TupleObject, Value,
};

use crate::{
    json::enum_variant_json_key,
    json_text::{write_escaped_str, write_twos_comp_decimal},
    ops::{
        format_float, instance_class_ref, read_str, snapshot_array_len_and_storage,
        snapshot_map_entries_rooted, unwrap_cells,
    },
};

const MAX_DEPTH: usize = 128;

// ============================================================================
// Lean direct host-boundary JSON encoder (`Value` -> JSON string)
// ============================================================================

fn field_json_key(field: &ClassField) -> &str {
    field.attrs.json_rename.as_deref().unwrap_or(&field.name)
}

fn encode_map_key_text(val: Value) -> Result<String, String> {
    if let Some(s) = unsafe { read_str(val) } {
        return Ok(s.to_owned());
    }
    if let Some(i) = val.as_int() {
        return Ok(i.to_string());
    }
    if let Some(b) = val.as_boolean() {
        return Ok(if b { "true" } else { "false" }.to_owned());
    }
    match unsafe { value_layout(val) } {
        Some(ObjectLayout::EnumVariant) => {
            let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
            Ok(enum_variant_json_key(unsafe { &*ev }, false).to_owned())
        }
        Some(ObjectLayout::BigInt) => {
            let raw = value_as_raw_ptr(val);
            let obj =
                unsafe { ThinPtr::<BigIntObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let count = unsafe { *obj.as_ref().limb_count() } as usize;
            let limbs = unsafe { std::slice::from_raw_parts(bigint_limbs_ptr(raw), count) };
            let mut s = String::new();
            write_twos_comp_decimal(limbs, &mut s);
            Ok(s)
        }
        _ => Err("map key cannot be serialized to JSON string".into()),
    }
}

/// Safety bounds on lean JSON serialization so shared DAGs (`x = [x, x]`)
/// return a clean render error instead of exhausting Wasm linear memory.
const JSON_MAX_NODES: usize = 1_000_000;
const JSON_MAX_OUTPUT_BYTES: usize = 32 * 1024 * 1024;

/// Encodes a live BAML [`Value`] directly into JSON text (no `resumable::Driver`,
/// no `baml_type::normalize`, no `num_bigint`).
pub(crate) unsafe fn encode_value_json_lean(
    w: &mut OSWorker,
    val: Value,
    out: &mut String,
) -> Result<(), String> {
    let mut active = Vec::new();
    let mut nodes = 0usize;
    unsafe { encode_value_json_depth(w, val, &mut active, &mut nodes, 0, out) }
}

/// Element `i` of the rooted array `arr`, or `None` if the array is now
/// shorter. Reads the storage through the array each time, so the caller holds
/// no reference to storage the array may have outgrown.
unsafe fn rooted_array_element(w: &OSWorker, arr: usize, i: usize) -> Option<Value> {
    let raw = value_as_raw_ptr(w.get_root(arr));
    let (len, storage) = unsafe { snapshot_array_len_and_storage(raw.cast::<ArrayObject>()) };
    (i < len).then(|| unsafe {
        (*array_storage_data_ptr(storage.addr().as_ptr().cast::<u8>()).add(i)).get_relaxed()
    })
}

unsafe fn encode_value_json_depth(
    w: &mut OSWorker,
    val: Value,
    active: &mut Vec<usize>,
    nodes: &mut usize,
    depth: usize,
    out: &mut String,
) -> Result<(), String> {
    if depth >= MAX_DEPTH {
        return Err("maximum recursion depth exceeded in JSON serialization".into());
    }
    if *nodes >= JSON_MAX_NODES || out.len() >= JSON_MAX_OUTPUT_BYTES {
        return Err("JSON serialization output limit exceeded".into());
    }
    *nodes += 1;
    if val.is_null() {
        out.push_str("null");
        return Ok(());
    }
    if let Some(b) = val.as_boolean() {
        out.push_str(if b { "true" } else { "false" });
        return Ok(());
    }
    if let Some(i) = val.as_int() {
        let _ = write!(out, "{i}");
        return Ok(());
    }
    if let Some(f) = val.as_float() {
        if !f.is_finite() {
            return Err("cannot serialize non-finite float to JSON".into());
        }
        let s = f.to_string();
        out.push_str(&s);
        // Preserve float-vs-integer distinction at the JSON boundary (matching
        // `serde_json`) so large integral floats like `9007199254740992.0`
        // remain JS `number` rather than being treated as unsafe integers.
        if !s.contains('.') && !s.contains('e') && !s.contains('E') {
            out.push_str(".0");
        }
        return Ok(());
    }
    let Some(layout) = (unsafe { value_layout(val) }) else {
        return Err("cannot serialize value to JSON".into());
    };
    match layout {
        ObjectLayout::Cell => {
            let inner = unsafe {
                (*value_as_raw_ptr(val).cast::<CellObject>())
                    .value
                    .get_relaxed()
            };
            unsafe { encode_value_json_depth(w, inner, active, nodes, depth + 1, out) }
        }
        ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice => {
            let s = unsafe { read_str(val).unwrap_or("") };
            write_escaped_str(out, s);
            Ok(())
        }
        ObjectLayout::BigInt => {
            let raw = value_as_raw_ptr(val);
            let obj =
                unsafe { ThinPtr::<BigIntObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let count = unsafe { *obj.as_ref().limb_count() } as usize;
            let limbs = unsafe { std::slice::from_raw_parts(bigint_limbs_ptr(raw), count) };
            write_twos_comp_decimal(limbs, out);
            Ok(())
        }
        ObjectLayout::EnumVariant => {
            let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
            write_escaped_str(out, enum_variant_json_key(unsafe { &*ev }, false));
            Ok(())
        }
        ObjectLayout::Array => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                return Err("cyclic array in JSON serialization".into());
            }
            let mark = w.root_mark();
            let r_arr = w.push_root(val);
            active.push(r_arr);
            out.push('[');
            let (len, _) = unsafe { snapshot_array_len_and_storage(raw.cast::<ArrayObject>()) };
            for i in 0..len {
                let Some(elem) = (unsafe { rooted_array_element(w, r_arr, i) }) else {
                    break;
                };
                if i > 0 {
                    out.push(',');
                }
                if let Err(e) =
                    unsafe { encode_value_json_depth(w, elem, active, nodes, depth + 1, out) }
                {
                    active.pop();
                    w.pop_roots_to(mark);
                    return Err(e);
                }
            }
            out.push(']');
            active.pop();
            w.pop_roots_to(mark);
            Ok(())
        }
        ObjectLayout::Tuple => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                return Err("cyclic tuple in JSON serialization".into());
            }
            let mark = w.root_mark();
            let r_tup = w.push_root(val);
            active.push(r_tup);
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            out.push('[');
            for i in 0..len {
                if i > 0 {
                    out.push(',');
                }
                let cur_raw = value_as_raw_ptr(w.get_root(r_tup));
                let elem = unsafe { (*tuple_data_ptr(cur_raw).add(i)).value };
                if let Err(e) =
                    unsafe { encode_value_json_depth(w, elem, active, nodes, depth + 1, out) }
                {
                    active.pop();
                    w.pop_roots_to(mark);
                    return Err(e);
                }
            }
            out.push(']');
            active.pop();
            w.pop_roots_to(mark);
            Ok(())
        }
        ObjectLayout::Map => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                return Err("cyclic map in JSON serialization".into());
            }
            let mark = w.root_mark();
            let r_map = w.push_root(val);
            active.push(r_map);
            let snapshot = unsafe { snapshot_map_entries_rooted(w, r_map) };
            let mut rooted = Vec::with_capacity(snapshot.len());
            for (k, v, _) in snapshot {
                rooted.push((w.push_root(k), w.push_root(v)));
            }
            out.push('{');
            for (idx, (rk, rv)) in rooted.into_iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                let k_str = match encode_map_key_text(w.get_root(rk)) {
                    Ok(s) => s,
                    Err(e) => {
                        active.pop();
                        w.pop_roots_to(mark);
                        return Err(e);
                    }
                };
                write_escaped_str(out, &k_str);
                out.push(':');
                if let Err(e) = unsafe {
                    encode_value_json_depth(w, w.get_root(rv), active, nodes, depth + 1, out)
                } {
                    active.pop();
                    w.pop_roots_to(mark);
                    return Err(e);
                }
            }
            out.push('}');
            active.pop();
            w.pop_roots_to(mark);
            Ok(())
        }
        ObjectLayout::Instance => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                return Err("cyclic object in JSON serialization".into());
            }
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let cls_ref = unsafe { inst.as_ref().class().as_ref() };
            let type_args = usize::from(*cls_ref.type_args());
            let fields = cls_ref.fields();
            let mark = w.root_mark();
            let r_inst = w.push_root(val);
            active.push(r_inst);
            out.push('{');
            let mut written = 0usize;
            for (i, field) in fields.iter().enumerate() {
                let cur_raw = value_as_raw_ptr(w.get_root(r_inst));
                let raw_fv =
                    unsafe { (*instance_slots_ptr(cur_raw).add(type_args + i)).get_relaxed() };
                let fv = unwrap_cells(raw_fv).unwrap_or(raw_fv);
                if field.attrs.json_omit_null && fv.is_null() {
                    continue;
                }
                if written > 0 {
                    out.push(',');
                }
                written += 1;
                write_escaped_str(out, field_json_key(field));
                out.push(':');
                if let Err(e) =
                    unsafe { encode_value_json_depth(w, fv, active, nodes, depth + 1, out) }
                {
                    active.pop();
                    w.pop_roots_to(mark);
                    return Err(e);
                }
            }
            out.push('}');
            active.pop();
            w.pop_roots_to(mark);
            Ok(())
        }
        ObjectLayout::Bytes => {
            Err("uint8array requires explicit encoding (use to_base64() or to_hex())".into())
        }
        ObjectLayout::Closure
        | ObjectLayout::BoundMethod
        | ObjectLayout::RawFunction
        | ObjectLayout::RealizedFunction
        | ObjectLayout::HostClosure => Err("cannot serialize function to JSON".into()),
        ObjectLayout::Future => Err("cannot serialize `future` to JSON".into()),
        _ => Err("cannot serialize value to JSON".into()),
    }
}

// ============================================================================
// Lean direct Display formatter (`Value` -> plain text, zero `LoweringTy::fmt`)
// ============================================================================

/// Formats a live BAML [`Value`] for plain-text display / uncaught error
/// rendering without pulling `ops::format_value_depth`, `LoweringTy::fmt`,
/// or `num_bigint`.
const DISPLAY_MAX_NODES: usize = 4_096;
const DISPLAY_MAX_BYTES: usize = 256 * 1024;

struct DisplayBudget {
    nodes: usize,
    truncated: bool,
}

pub(crate) unsafe fn format_value_display_lean(w: &mut OSWorker, val: Value) -> String {
    let mut out = String::new();
    let mut active = Vec::new();
    let mut budget = DisplayBudget {
        nodes: 0,
        truncated: false,
    };
    unsafe { format_display_depth(w, val, false, &mut active, 0, &mut budget, &mut out) };
    out
}

unsafe fn format_display_depth(
    w: &mut OSWorker,
    val: Value,
    nested: bool,
    active: &mut Vec<usize>,
    depth: usize,
    budget: &mut DisplayBudget,
    out: &mut String,
) {
    if depth >= MAX_DEPTH {
        out.push_str("<...>");
        return;
    }
    budget.nodes += 1;
    if budget.nodes > DISPLAY_MAX_NODES || out.len() >= DISPLAY_MAX_BYTES {
        if !budget.truncated {
            budget.truncated = true;
            out.push_str("<...>");
        }
        return;
    }
    if val.is_null() {
        out.push_str("null");
        return;
    }
    if val.is_omitted() {
        out.push_str("<omitted>");
        return;
    }
    if let Some(b) = val.as_boolean() {
        out.push_str(if b { "true" } else { "false" });
        return;
    }
    if let Some(i) = val.as_int() {
        let _ = write!(out, "{i}");
        return;
    }
    if let Some(f) = val.as_float() {
        out.push_str(&format_float(f));
        return;
    }
    let Some(layout) = (unsafe { value_layout(val) }) else {
        out.push_str("<value>");
        return;
    };
    match layout {
        ObjectLayout::Cell => {
            let inner = unsafe {
                (*value_as_raw_ptr(val).cast::<CellObject>())
                    .value
                    .get_relaxed()
            };
            unsafe { format_display_depth(w, inner, nested, active, depth + 1, budget, out) };
        }
        ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice => {
            let s = unsafe { read_str(val).unwrap_or("") };
            if nested {
                write_escaped_str(out, s);
            } else {
                out.push_str(s);
            }
        }
        ObjectLayout::BigInt => {
            let raw = value_as_raw_ptr(val);
            let obj =
                unsafe { ThinPtr::<BigIntObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let count = unsafe { *obj.as_ref().limb_count() } as usize;
            let limbs = unsafe { std::slice::from_raw_parts(bigint_limbs_ptr(raw), count) };
            write_twos_comp_decimal(limbs, out);
        }
        ObjectLayout::EnumVariant => {
            let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
            out.push_str(unsafe { &(*ev).name });
        }
        ObjectLayout::Bytes => {
            let raw = value_as_raw_ptr(val).cast::<BytesObject>();
            let len = unsafe { (*raw).len };
            let _ = write!(out, "uint8array({len})");
        }
        ObjectLayout::Type => out.push_str("<type>"),
        ObjectLayout::RustInstance => {
            if let Some(cls) = unsafe { instance_class_ref(val) } {
                out.push_str(cls.name());
            } else {
                out.push_str("<rust>");
            }
        }
        ObjectLayout::Instance => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                out.push_str("<...>");
                return;
            }
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let cls_ref = unsafe { inst.as_ref().class().as_ref() };
            out.push_str(cls_ref.name());
            let fields = cls_ref.fields();
            if fields.is_empty() {
                return;
            }
            let mark = w.root_mark();
            let r_inst = w.push_root(val);
            active.push(r_inst);
            let type_args = usize::from(*cls_ref.type_args());
            out.push_str(" { ");
            for (i, field) in fields.iter().enumerate() {
                if budget.truncated {
                    break;
                }
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(&field.name);
                out.push_str(": ");
                let cur_raw = value_as_raw_ptr(w.get_root(r_inst));
                let fv = unsafe { (*instance_slots_ptr(cur_raw).add(type_args + i)).get_relaxed() };
                unsafe { format_display_depth(w, fv, true, active, depth + 1, budget, out) };
            }
            out.push_str(" }");
            active.pop();
            w.pop_roots_to(mark);
        }
        ObjectLayout::Array => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                out.push_str("<...>");
                return;
            }
            let mark = w.root_mark();
            let r_arr = w.push_root(val);
            active.push(r_arr);
            let (len, _) = unsafe { snapshot_array_len_and_storage(raw.cast::<ArrayObject>()) };
            out.push('[');
            for i in 0..len {
                if budget.truncated {
                    break;
                }
                let Some(elem) = (unsafe { rooted_array_element(w, r_arr, i) }) else {
                    break;
                };
                if i > 0 {
                    out.push_str(", ");
                }
                unsafe { format_display_depth(w, elem, true, active, depth + 1, budget, out) };
            }
            out.push(']');
            active.pop();
            w.pop_roots_to(mark);
        }
        ObjectLayout::Tuple => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                out.push_str("<...>");
                return;
            }
            let mark = w.root_mark();
            let r_tup = w.push_root(val);
            active.push(r_tup);
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            out.push('(');
            for i in 0..len {
                if budget.truncated {
                    break;
                }
                if i > 0 {
                    out.push_str(", ");
                }
                let cur_raw = value_as_raw_ptr(w.get_root(r_tup));
                let elem = unsafe { (*tuple_data_ptr(cur_raw).add(i)).value };
                unsafe { format_display_depth(w, elem, true, active, depth + 1, budget, out) };
            }
            out.push(')');
            active.pop();
            w.pop_roots_to(mark);
        }
        ObjectLayout::Map => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                out.push_str("<...>");
                return;
            }
            let mark = w.root_mark();
            let r_map = w.push_root(val);
            active.push(r_map);
            let snapshot = unsafe { snapshot_map_entries_rooted(w, r_map) };
            let mut rooted = Vec::with_capacity(snapshot.len());
            for (k, v, _) in snapshot {
                rooted.push((w.push_root(k), w.push_root(v)));
            }
            out.push('{');
            for (i, (rk, rv)) in rooted.into_iter().enumerate() {
                if budget.truncated {
                    break;
                }
                if i > 0 {
                    out.push_str(", ");
                }
                unsafe {
                    format_display_depth(w, w.get_root(rk), true, active, depth + 1, budget, out);
                }
                if budget.truncated {
                    break;
                }
                out.push_str(": ");
                unsafe {
                    format_display_depth(w, w.get_root(rv), true, active, depth + 1, budget, out);
                }
            }
            out.push('}');
            active.pop();
            w.pop_roots_to(mark);
        }
        _ => out.push_str("<value>"),
    }
}
