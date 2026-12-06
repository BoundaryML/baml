//! JSON parsing and serialization for BAML runtime values.
//!
//! Supports all BAML value and type kinds (`RealizedTy<TypeHead>` & `TyTemplate`),
//! respects `ClassFieldAttributes` (`json_rename`, `alias`, `skip`, `json_omit_null`)
//! and `EnumVariantAttributes`, invokes custom BAML `from_json` / `to_json` hooks
//! inside the live [`OSWorker`] with full GC rooting and cycle guards, and cleans up
//! any secondary exception state on error paths.

use std::{
    ffi::c_void,
    ptr::{self, NonNull},
    sync::atomic::{AtomicU32, Ordering},
};

use baml_type::{Literal, Name, QualifiedTypeName, RealizedTy, TyTemplate};
use bex2_abi::{
    OSWorker, TAG_OBJ_GENERIC, array_storage_data_ptr, enum_variant_to_value, instance_slots_ptr,
    lookup_class_from_json, lookup_class_to_json, map_entries_hashes_ptr_raw,
    map_entries_records_ptr, tuple_data_ptr, value_as_raw_ptr, value_from_parts, value_layout,
    value_to_parts,
};
use bex2_heap_types::{
    ArrayObject, ClassKind, ClassObject, EnumObject, EnumVariantObject, InstanceObject,
    MapEntriesObject, MapObject, Object, ObjectHeader, ObjectLayout, PackageObject,
    RustInstanceObject, ThinPtr, TupleObject, TypeHead, TypeObject, Value,
};

use crate::ops::{
    MAX_RECURSION_DEPTH, alloc_num_bigint, array_push, bigint_to_num, format_value_to_string,
    map_set, read_str, snapshot_array_len_and_storage,
};

fn qtn_namespace_string(qtn: &QualifiedTypeName) -> String {
    qtn.namespace()
        .iter()
        .map(Name::as_str)
        .collect::<Vec<_>>()
        .join(".")
}

fn resolve_class_in_packages(
    owner_pkg: Option<ThinPtr<PackageObject>>,
    qtn: &QualifiedTypeName,
) -> Option<ThinPtr<ClassObject>> {
    let owner_pkg = owner_pkg?;
    let target_pkg = qtn.package().as_str();
    let target_ns = qtn_namespace_string(qtn);
    let target_name = qtn.name().as_str();

    let search_pkg = |pkg: &PackageObject| -> Option<ThinPtr<ClassObject>> {
        if &*pkg.claimed_name != target_pkg {
            return None;
        }
        let entries = unsafe { pkg.classes.as_slice_unchecked() };
        for (local, cls) in entries {
            if &*local.name == target_name && *local.namespace == target_ns {
                return Some(*cls);
            }
        }
        None
    };

    let root_pkg = unsafe { owner_pkg.as_ref() };
    if let Some(cls) = search_pkg(&root_pkg) {
        return Some(cls);
    }
    let deps = unsafe { root_pkg.dependencies.as_slice_unchecked() };
    for edge in deps {
        let layout = unsafe { (*edge.target.addr().as_ptr().cast::<ObjectHeader>()).layout };
        if layout == ObjectLayout::Package {
            let dep_pkg = unsafe { edge.target.cast::<PackageObject>().as_ref() };
            if let Some(cls) = search_pkg(&dep_pkg) {
                return Some(cls);
            }
        }
    }
    None
}

fn resolve_enum_in_packages(
    owner_pkg: Option<ThinPtr<PackageObject>>,
    qtn: &QualifiedTypeName,
) -> Option<ThinPtr<EnumObject>> {
    let owner_pkg = owner_pkg?;
    let target_pkg = qtn.package().as_str();
    let target_ns = qtn_namespace_string(qtn);
    let target_name = qtn.name().as_str();

    let search_pkg = |pkg: &PackageObject| -> Option<ThinPtr<EnumObject>> {
        if &*pkg.claimed_name != target_pkg {
            return None;
        }
        let entries = unsafe { pkg.enums.as_slice_unchecked() };
        for (local, en) in entries {
            if &*local.name == target_name && *local.namespace == target_ns {
                return Some(*en);
            }
        }
        None
    };

    let root_pkg = unsafe { owner_pkg.as_ref() };
    if let Some(en) = search_pkg(&root_pkg) {
        return Some(en);
    }
    let deps = unsafe { root_pkg.dependencies.as_slice_unchecked() };
    for edge in deps {
        let layout = unsafe { (*edge.target.addr().as_ptr().cast::<ObjectHeader>()).layout };
        if layout == ObjectLayout::Package {
            let dep_pkg = unsafe { edge.target.cast::<PackageObject>().as_ref() };
            if let Some(en) = search_pkg(&dep_pkg) {
                return Some(en);
            }
        }
    }
    None
}

/// Unified borrowed type view spanning both realized `TypeObject::ty`
/// (`RealizedTy<TypeHead>`) and class-field `ClassField::ty` (`TyTemplate`).
#[derive(Clone, Copy)]
enum JsonTy<'a> {
    Realized(&'a RealizedTy<TypeHead>),
    Template(&'a TyTemplate),
    Dynamic,
}

/// Structured JSON decode error carrying a message and jq-style path
/// (`.field`, `[0]`, `["key"]`; `""` for root).
struct DecodeErr {
    message: String,
    path: String,
}

impl DecodeErr {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            path: String::new(),
        }
    }

    fn prepend_field(mut self, name: &str) -> Self {
        self.path = format!(".{name}{}", self.path);
        self
    }

    fn prepend_index(mut self, idx: usize) -> Self {
        self.path = format!("[{idx}]{}", self.path);
        self
    }

    fn prepend_key(mut self, key: &str) -> Self {
        let escaped = serde_json::to_string(key).unwrap_or_else(|_| format!("\"{key}\""));
        self.path = format!("[{escaped}]{}", self.path);
        self
    }

    fn into_display_string(self) -> String {
        if self.path.is_empty() {
            self.message
        } else {
            format!("{}: {}", self.path, self.message)
        }
    }
}

enum ParseOrDecodeErr {
    Parse(String),
    Decode(DecodeErr),
}

impl ParseOrDecodeErr {
    fn into_display_string(self) -> String {
        match self {
            Self::Parse(msg) => msg,
            Self::Decode(err) => err.into_display_string(),
        }
    }
}

/// Structured JSON serialization error matching `baml.json.SerializationError`.
struct SerializeErr {
    message: String,
    path: String,
    reason: &'static str,
}

impl SerializeErr {
    fn new(reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            path: String::new(),
            reason,
        }
    }

    fn prepend_field(mut self, name: &str) -> Self {
        self.path = format!(".{name}{}", self.path);
        self
    }

    fn prepend_index(mut self, idx: usize) -> Self {
        self.path = format!("[{idx}]{}", self.path);
        self
    }

    fn prepend_key(mut self, key: &str) -> Self {
        let escaped = serde_json::to_string(key).unwrap_or_else(|_| format!("\"{key}\""));
        self.path = format!("[{escaped}]{}", self.path);
        self
    }

    fn into_display_string(self) -> String {
        if self.path.is_empty() {
            self.message
        } else {
            format!("{}: {}", self.path, self.message)
        }
    }
}

#[inline]
unsafe fn ty_from_ptr<'a>(ty: *const TypeObject) -> JsonTy<'a> {
    if ty.is_null() {
        JsonTy::Dynamic
    } else {
        JsonTy::Realized(unsafe { &(*ty).ty })
    }
}

unsafe fn parse_json_value_typed(
    worker: &mut OSWorker,
    raw: &str,
    ty: *const TypeObject,
    skip_top_custom_hook: bool,
) -> Result<Value, ParseOrDecodeErr> {
    let node: serde_json::Value = serde_json::from_str(raw)
        .map_err(|e| ParseOrDecodeErr::Parse(format!("invalid JSON: {e}")))?;
    let jty = unsafe { ty_from_ptr(ty) };
    unsafe { parse_serde_json_depth(worker, &node, jty, &[], None, 0, skip_top_custom_hook) }
        .map_err(ParseOrDecodeErr::Decode)
}

/// Parses a JSON text string into a BAML [`Value`] conforming to `ty`.
pub unsafe fn parse_json_value(
    worker: &mut OSWorker,
    raw: &str,
    ty: *const TypeObject,
) -> Result<Value, String> {
    unsafe { parse_json_value_typed(worker, raw, ty, false) }
        .map_err(ParseOrDecodeErr::into_display_string)
}

/// Parses a JSON text string structurally into `ty`, bypassing only the top-level
/// custom `from_json` hook on `ty`.
pub unsafe fn parse_json_value_structural(
    worker: &mut OSWorker,
    raw: &str,
    ty: *const TypeObject,
) -> Result<Value, String> {
    unsafe { parse_json_value_typed(worker, raw, ty, true) }
        .map_err(ParseOrDecodeErr::into_display_string)
}

/// Converts a parsed [`serde_json::Value`] into a BAML [`Value`] conforming to `ty`.
pub unsafe fn parse_serde_json_value(
    worker: &mut OSWorker,
    node: &serde_json::Value,
    ty: *const TypeObject,
) -> Result<Value, String> {
    let jty = unsafe { ty_from_ptr(ty) };
    unsafe { parse_serde_json_depth(worker, node, jty, &[], None, 0, false) }
        .map_err(DecodeErr::into_display_string)
}

/// Parses a signed decimal integer string into a `num_bigint::BigInt` without
/// passing through `f64`, enforcing `baml_type::MAX_BIGINT_DECIMAL_DIGITS` and
/// `baml_type::MAX_BIGINT_BITS`.
fn parse_decimal_bigint(text: &str) -> Option<num_bigint::BigInt> {
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    if digits.is_empty()
        || digits.len() > baml_type::MAX_BIGINT_DECIMAL_DIGITS
        || !digits.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let magnitude = num_bigint::BigInt::parse_bytes(digits.as_bytes(), 10)?;
    let value = if negative { -magnitude } else { magnitude };
    (value.bits() <= baml_type::MAX_BIGINT_BITS).then_some(value)
}

/// Decodes a JSON integral number or decimal string node into a `num_bigint::BigInt`
/// without losing precision through `f64` or `i64`.
fn decode_bigint_node(node: &serde_json::Value) -> Option<num_bigint::BigInt> {
    match node {
        serde_json::Value::Number(n) => {
            let raw = n.as_str();
            if raw.contains('.') || raw.contains('e') || raw.contains('E') {
                return None;
            }
            if let Some(i) = n.as_i64() {
                return Some(num_bigint::BigInt::from(i));
            }
            parse_decimal_bigint(raw)
        }
        serde_json::Value::String(s) => parse_decimal_bigint(s),
        _ => None,
    }
}

fn decode_literal_value(
    worker: &mut OSWorker,
    node: &serde_json::Value,
    lit: &Literal,
) -> Result<Value, DecodeErr> {
    match lit {
        Literal::Int(expected) => match node.as_i64() {
            Some(i) if i == *expected => Ok(Value::int(i)),
            _ => Err(DecodeErr::new(format!(
                "expected literal int `{expected}`, got {node}"
            ))),
        },
        Literal::Bool(expected) => match node.as_bool() {
            Some(b) if b == *expected => Ok(Value::boolean(b)),
            _ => Err(DecodeErr::new(format!(
                "expected literal bool `{expected}`, got {node}"
            ))),
        },
        Literal::Float(expected_str) => {
            let expected = expected_str.parse::<f64>().unwrap_or(f64::NAN);
            match node.as_f64() {
                Some(f) if f == expected => Ok(Value::float(f)),
                _ => Err(DecodeErr::new(format!(
                    "expected literal float `{expected_str}`, got {node}"
                ))),
            }
        }
        Literal::String(expected) => match node.as_str() {
            Some(s) if s == expected => Ok(worker.alloc_string_val(s)),
            _ => Err(DecodeErr::new(format!(
                "expected literal string \"{expected}\", got {node}"
            ))),
        },
        Literal::Bigint(expected) => match decode_bigint_node(node) {
            Some(actual) if actual == *expected => Ok(alloc_num_bigint(worker, &actual)),
            _ => Err(DecodeErr::new(format!(
                "expected literal bigint `{expected}`, got {node}"
            ))),
        },
    }
}

unsafe fn decode_class(
    worker: &mut OSWorker,
    node: &serde_json::Value,
    class: ThinPtr<ClassObject>,
    child_type_args: &[JsonTy<'_>],
    depth: usize,
    skip_top_custom_hook: bool,
) -> Result<Value, DecodeErr> {
    let cls_ref = unsafe { class.as_ref() };

    if !skip_top_custom_hook && let Some(from_json_fn) = unsafe { lookup_class_from_json(cls_ref) }
    {
        let mark = worker.root_mark();
        let json_val = json_node_to_dynamic_value(worker, node);
        let r_json = worker.push_root(json_val);
        let (jh, jp) = value_to_parts(worker.get_root(r_json));
        let mut out = Value::NULL;
        let w_ptr = ptr::from_mut(worker).cast::<c_void>();
        unsafe { from_json_fn(w_ptr, jh, jp, &raw mut out) };
        worker.pop_roots_to(mark);

        if let Some((exc, _ctx)) = worker.take_exception() {
            if let Some(decoded) = unsafe { extract_decode_error_instance(worker, exc) } {
                return Err(decoded);
            }
            let msg = format_exception_clearing(worker, exc, "from_json threw an exception");
            return Err(DecodeErr::new(msg));
        }
        return Ok(out);
    }

    if cls_ref.kind().contains(ClassKind::RUST) {
        return Err(DecodeErr::new(format!(
            "cannot decode JSON into native class `{}`",
            &**cls_ref.name()
        )));
    }

    let serde_json::Value::Object(obj_map) = node else {
        return Err(DecodeErr::new(format!(
            "expected JSON object for class `{}`, got {node}",
            &**cls_ref.name()
        )));
    };

    let type_args = usize::from(*cls_ref.type_args());
    let fields = cls_ref.fields();
    let enclosing_pkg = *cls_ref.package();

    let mark = worker.root_mark();
    let inst = unsafe { worker.alloc_instance_val(class) };
    let r_inst = worker.push_root(inst);

    for (i, field) in fields.iter().enumerate() {
        if field.attrs.skip {
            continue;
        }
        let field_name: &str = &field.name;
        let lookup_name: &str = field
            .attrs
            .json_rename
            .as_deref()
            .or(field.attrs.alias.as_deref())
            .unwrap_or(field_name);
        let field_ty = JsonTy::Template(&field.ty);

        let field_val = if let Some(field_node) = obj_map.get(lookup_name).or_else(|| {
            if lookup_name != field_name {
                obj_map.get(field_name)
            } else {
                None
            }
        }) {
            match unsafe {
                parse_serde_json_depth(
                    worker,
                    field_node,
                    field_ty,
                    child_type_args,
                    enclosing_pkg,
                    depth + 1,
                    false,
                )
            } {
                Ok(v) => v,
                Err(e) => {
                    worker.pop_roots_to(mark);
                    return Err(e.prepend_field(lookup_name));
                }
            }
        } else if ty_accepts_null(field_ty, child_type_args) {
            Value::NULL
        } else {
            worker.pop_roots_to(mark);
            return Err(DecodeErr::new(format!(
                "missing required field `{lookup_name}` on class `{}`",
                &**cls_ref.name()
            ))
            .prepend_field(lookup_name));
        };

        let cur_raw = value_as_raw_ptr(worker.get_root(r_inst));
        worker.heap().store_slot(
            worker.no_gc(),
            unsafe { &*instance_slots_ptr(cur_raw).add(type_args + i) },
            field_val,
        );
    }

    let out = worker.get_root(r_inst);
    worker.pop_roots_to(mark);
    Ok(out)
}

unsafe fn decode_array(
    worker: &mut OSWorker,
    node: &serde_json::Value,
    elem_ty: JsonTy<'_>,
    type_args: &[JsonTy<'_>],
    enclosing_pkg: Option<ThinPtr<PackageObject>>,
    depth: usize,
) -> Result<Value, DecodeErr> {
    let serde_json::Value::Array(items) = node else {
        return Err(DecodeErr::new(format!("expected JSON array, got {node}")));
    };

    let mark = worker.root_mark();
    let arr = worker.alloc_array_val(items.len(), None);
    let r_arr = worker.push_root(arr);

    for (i, item) in items.iter().enumerate() {
        let elem = match unsafe {
            parse_serde_json_depth(
                worker,
                item,
                elem_ty,
                type_args,
                enclosing_pkg,
                depth + 1,
                false,
            )
        } {
            Ok(v) => v,
            Err(e) => {
                worker.pop_roots_to(mark);
                return Err(e.prepend_index(i));
            }
        };
        let cur_arr = worker.get_root(r_arr);
        unsafe { array_push(worker, cur_arr, elem) };
    }

    let out = worker.get_root(r_arr);
    worker.pop_roots_to(mark);
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
unsafe fn decode_map(
    worker: &mut OSWorker,
    node: &serde_json::Value,
    key_ty: JsonTy<'_>,
    val_ty: JsonTy<'_>,
    type_args: &[JsonTy<'_>],
    enclosing_pkg: Option<ThinPtr<PackageObject>>,
    depth: usize,
) -> Result<Value, DecodeErr> {
    let serde_json::Value::Object(entries) = node else {
        return Err(DecodeErr::new(format!(
            "expected JSON object for map, got {node}"
        )));
    };

    let mark = worker.root_mark();
    let map = worker.alloc_map_val(entries.len(), None, None);
    let r_map = worker.push_root(map);

    for (k, v) in entries {
        let key_val =
            match unsafe { parse_json_map_key(worker, k, key_ty, type_args, enclosing_pkg) } {
                Ok(kv) => kv,
                Err(e) => {
                    worker.pop_roots_to(mark);
                    return Err(DecodeErr::new(e).prepend_key(k));
                }
            };
        let r_key = worker.push_root(key_val);

        let val_val = match unsafe {
            parse_serde_json_depth(
                worker,
                v,
                val_ty,
                type_args,
                enclosing_pkg,
                depth + 1,
                false,
            )
        } {
            Ok(vv) => vv,
            Err(e) => {
                worker.pop_roots_to(mark);
                return Err(e.prepend_key(k));
            }
        };
        let cur_map = worker.get_root(r_map);
        let cur_key = worker.get_root(r_key);
        unsafe { map_set(worker, cur_map, cur_key, val_val) };
        if let Some((exc, _)) = worker.take_exception() {
            let msg = format_exception_clearing(worker, exc, "map key insertion failed");
            worker.pop_roots_to(mark);
            return Err(DecodeErr::new(msg).prepend_key(k));
        }
        worker.pop_roots_to(r_map + 1);
    }

    let out = worker.get_root(r_map);
    worker.pop_roots_to(mark);
    Ok(out)
}

unsafe fn decode_tuple(
    worker: &mut OSWorker,
    node: &serde_json::Value,
    elem_tys: &[JsonTy<'_>],
    type_args: &[JsonTy<'_>],
    enclosing_pkg: Option<ThinPtr<PackageObject>>,
    depth: usize,
) -> Result<Value, DecodeErr> {
    let serde_json::Value::Array(items) = node else {
        return Err(DecodeErr::new(format!(
            "expected JSON array for tuple, got {node}"
        )));
    };
    if items.len() != elem_tys.len() {
        return Err(DecodeErr::new(format!(
            "tuple length mismatch: expected {}, got {}",
            elem_tys.len(),
            items.len()
        )));
    }
    let mark = worker.root_mark();
    for (i, (item, &elem_ty)) in items.iter().zip(elem_tys.iter()).enumerate() {
        let v = match unsafe {
            parse_serde_json_depth(
                worker,
                item,
                elem_ty,
                type_args,
                enclosing_pkg,
                depth + 1,
                false,
            )
        } {
            Ok(v) => v,
            Err(e) => {
                worker.pop_roots_to(mark);
                return Err(e.prepend_index(i));
            }
        };
        worker.push_root(v);
    }
    let elems: Vec<Value> = (0..elem_tys.len())
        .map(|i| worker.get_root(mark + i))
        .collect();
    let tup = worker.alloc_tuple_val(&elems);
    worker.pop_roots_to(mark);
    Ok(tup)
}

unsafe fn decode_union(
    worker: &mut OSWorker,
    node: &serde_json::Value,
    members: &[JsonTy<'_>],
    type_args: &[JsonTy<'_>],
    enclosing_pkg: Option<ThinPtr<PackageObject>>,
    depth: usize,
) -> Result<Value, DecodeErr> {
    if members.is_empty() {
        return Err(DecodeErr::new("empty union type"));
    }
    // Fast path for nullable unions (`T | null`).
    if node.is_null() && members.iter().any(|&m| ty_accepts_null(m, type_args)) {
        return Ok(Value::NULL);
    }
    // Single non-null optional `T | null`: preserve nested error path directly!
    let non_null: Vec<JsonTy<'_>> = members
        .iter()
        .copied()
        .filter(|&m| !ty_is_null(m, type_args))
        .collect();
    if non_null.len() == 1 && non_null.len() < members.len() {
        return unsafe {
            parse_serde_json_depth(
                worker,
                node,
                non_null[0],
                type_args,
                enclosing_pkg,
                depth + 1,
                false,
            )
        };
    }

    let mut last_err = String::new();
    for &member in members {
        match unsafe {
            parse_serde_json_depth(
                worker,
                node,
                member,
                type_args,
                enclosing_pkg,
                depth + 1,
                false,
            )
        } {
            Ok(v) => return Ok(v),
            Err(e) => {
                let _ = worker.take_exception();
                last_err = e.into_display_string();
            }
        }
    }
    Err(DecodeErr::new(format!(
        "value did not match any union variant ({last_err})"
    )))
}

#[allow(clippy::too_many_arguments)]
unsafe fn parse_serde_json_depth(
    worker: &mut OSWorker,
    node: &serde_json::Value,
    ty: JsonTy<'_>,
    type_args: &[JsonTy<'_>],
    enclosing_pkg: Option<ThinPtr<PackageObject>>,
    depth: usize,
    skip_top_custom_hook: bool,
) -> Result<Value, DecodeErr> {
    if depth >= MAX_RECURSION_DEPTH {
        return Err(DecodeErr::new("maximum JSON nesting depth exceeded"));
    }

    match ty {
        JsonTy::Dynamic => Ok(json_node_to_dynamic_value(worker, node)),
        JsonTy::Realized(rty) => match rty {
            RealizedTy::Unknown => Ok(json_node_to_dynamic_value(worker, node)),
            RealizedTy::Never => Err(DecodeErr::new("cannot parse value of type `never`")),
            RealizedTy::Null => match node {
                serde_json::Value::Null => Ok(Value::NULL),
                _ => Err(DecodeErr::new(format!("expected `null`, got {node}"))),
            },
            RealizedTy::Bool => match node {
                serde_json::Value::Bool(b) => Ok(Value::boolean(*b)),
                _ => Err(DecodeErr::new(format!("expected `bool`, got {node}"))),
            },
            RealizedTy::Int => match node {
                serde_json::Value::Number(n) => n
                    .as_i64()
                    .map(Value::int)
                    .ok_or_else(|| DecodeErr::new(format!("expected 64-bit integer, got {node}"))),
                _ => Err(DecodeErr::new(format!("expected `int`, got {node}"))),
            },
            RealizedTy::Bigint => decode_bigint_node(node)
                .map(|bi| alloc_num_bigint(worker, &bi))
                .ok_or_else(|| DecodeErr::new(format!("expected `bigint`, got {node}"))),
            RealizedTy::Float => match node {
                serde_json::Value::Number(n) => n
                    .as_f64()
                    .map(Value::float)
                    .ok_or_else(|| DecodeErr::new(format!("expected float, got {node}"))),
                _ => Err(DecodeErr::new(format!("expected `float`, got {node}"))),
            },
            RealizedTy::String => match node {
                serde_json::Value::String(s) => Ok(worker.alloc_string_val(s)),
                _ => Err(DecodeErr::new(format!("expected `string`, got {node}"))),
            },
            RealizedTy::Literal(lit, _) => decode_literal_value(worker, node, lit),
            RealizedTy::Union(members) => {
                let m: Vec<JsonTy<'_>> = members.iter().map(JsonTy::Realized).collect();
                unsafe { decode_union(worker, node, &m, type_args, enclosing_pkg, depth) }
            }
            RealizedTy::List(elem) => unsafe {
                decode_array(
                    worker,
                    node,
                    JsonTy::Realized(elem),
                    type_args,
                    enclosing_pkg,
                    depth,
                )
            },
            RealizedTy::Map { key, value } => unsafe {
                decode_map(
                    worker,
                    node,
                    JsonTy::Realized(key),
                    JsonTy::Realized(value),
                    type_args,
                    enclosing_pkg,
                    depth,
                )
            },
            RealizedTy::Tuple(elems) => {
                let et: Vec<JsonTy<'_>> = elems.iter().map(JsonTy::Realized).collect();
                unsafe { decode_tuple(worker, node, &et, type_args, enclosing_pkg, depth) }
            }
            RealizedTy::Enum(head) => {
                let serde_json::Value::String(s) = node else {
                    return Err(DecodeErr::new(format!(
                        "expected JSON string for enum, got {node}"
                    )));
                };
                let en = unsafe { head.declaration.cast::<EnumObject>() };
                unsafe { parse_enum_variant_str(en, s) }.map_err(DecodeErr::new)
            }
            RealizedTy::EnumVariant(head, variant_name) => {
                let serde_json::Value::String(s) = node else {
                    return Err(DecodeErr::new(format!(
                        "expected JSON string for enum variant, got {node}"
                    )));
                };
                let en = unsafe { head.declaration.cast::<EnumObject>() };
                let val = unsafe { parse_enum_variant_str(en, s) }.map_err(DecodeErr::new)?;
                let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
                if unsafe { &*(*ev).name } == variant_name.as_str() {
                    Ok(val)
                } else {
                    Err(DecodeErr::new(format!(
                        "expected enum variant `{variant_name}`, got {node}"
                    )))
                }
            }
            RealizedTy::Class(head, args) => {
                let class = unsafe { head.declaration.cast::<ClassObject>() };
                let child_args: Vec<JsonTy<'_>> = args.iter().map(JsonTy::Realized).collect();
                unsafe {
                    decode_class(
                        worker,
                        node,
                        class,
                        &child_args,
                        depth,
                        skip_top_custom_hook,
                    )
                }
            }
            other => Err(DecodeErr::new(format!(
                "cannot parse JSON into type `{other:?}`"
            ))),
        },
        JsonTy::Template(tt) => match tt {
            TyTemplate::Unknown => Ok(json_node_to_dynamic_value(worker, node)),
            TyTemplate::Never => Err(DecodeErr::new("cannot parse value of type `never`")),
            TyTemplate::Null => match node {
                serde_json::Value::Null => Ok(Value::NULL),
                _ => Err(DecodeErr::new(format!("expected `null`, got {node}"))),
            },
            TyTemplate::Bool => match node {
                serde_json::Value::Bool(b) => Ok(Value::boolean(*b)),
                _ => Err(DecodeErr::new(format!("expected `bool`, got {node}"))),
            },
            TyTemplate::Int => match node {
                serde_json::Value::Number(n) => n
                    .as_i64()
                    .map(Value::int)
                    .ok_or_else(|| DecodeErr::new(format!("expected 64-bit integer, got {node}"))),
                _ => Err(DecodeErr::new(format!("expected `int`, got {node}"))),
            },
            TyTemplate::Bigint => decode_bigint_node(node)
                .map(|bi| alloc_num_bigint(worker, &bi))
                .ok_or_else(|| DecodeErr::new(format!("expected `bigint`, got {node}"))),
            TyTemplate::Float => match node {
                serde_json::Value::Number(n) => n
                    .as_f64()
                    .map(Value::float)
                    .ok_or_else(|| DecodeErr::new(format!("expected float, got {node}"))),
                _ => Err(DecodeErr::new(format!("expected `float`, got {node}"))),
            },
            TyTemplate::String => match node {
                serde_json::Value::String(s) => Ok(worker.alloc_string_val(s)),
                _ => Err(DecodeErr::new(format!("expected `string`, got {node}"))),
            },
            TyTemplate::Literal(lit, _) => decode_literal_value(worker, node, lit),
            TyTemplate::TypeArgRef(idx) => {
                let resolved = type_args
                    .get(*idx as usize)
                    .copied()
                    .unwrap_or(JsonTy::Dynamic);
                unsafe {
                    parse_serde_json_depth(
                        worker,
                        node,
                        resolved,
                        type_args,
                        enclosing_pkg,
                        depth + 1,
                        skip_top_custom_hook,
                    )
                }
            }
            TyTemplate::Union(members) => {
                let m: Vec<JsonTy<'_>> = members.iter().map(JsonTy::Template).collect();
                unsafe { decode_union(worker, node, &m, type_args, enclosing_pkg, depth) }
            }
            TyTemplate::List(elem) => unsafe {
                decode_array(
                    worker,
                    node,
                    JsonTy::Template(elem),
                    type_args,
                    enclosing_pkg,
                    depth,
                )
            },
            TyTemplate::Map { key, value } => unsafe {
                decode_map(
                    worker,
                    node,
                    JsonTy::Template(key),
                    JsonTy::Template(value),
                    type_args,
                    enclosing_pkg,
                    depth,
                )
            },
            TyTemplate::Tuple(elems) => {
                let et: Vec<JsonTy<'_>> = elems.iter().map(JsonTy::Template).collect();
                unsafe { decode_tuple(worker, node, &et, type_args, enclosing_pkg, depth) }
            }
            TyTemplate::Enum(qtn) => {
                let serde_json::Value::String(s) = node else {
                    return Err(DecodeErr::new(format!(
                        "expected JSON string for enum, got {node}"
                    )));
                };
                let Some(en) = resolve_enum_in_packages(enclosing_pkg, qtn) else {
                    return Err(DecodeErr::new(format!(
                        "enum `{}` not found in package graph",
                        qtn.display_name()
                    )));
                };
                unsafe { parse_enum_variant_str(en, s) }.map_err(DecodeErr::new)
            }
            TyTemplate::EnumVariant(qtn, variant_name) => {
                let serde_json::Value::String(s) = node else {
                    return Err(DecodeErr::new(format!(
                        "expected JSON string for enum variant, got {node}"
                    )));
                };
                let Some(en) = resolve_enum_in_packages(enclosing_pkg, qtn) else {
                    return Err(DecodeErr::new(format!(
                        "enum `{}` not found in package graph",
                        qtn.display_name()
                    )));
                };
                let val = unsafe { parse_enum_variant_str(en, s) }.map_err(DecodeErr::new)?;
                let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
                if unsafe { &*(*ev).name } == variant_name.as_str() {
                    Ok(val)
                } else {
                    Err(DecodeErr::new(format!(
                        "expected enum variant `{variant_name}`, got {node}"
                    )))
                }
            }
            TyTemplate::Class(qtn, args) => {
                let Some(class) = resolve_class_in_packages(enclosing_pkg, qtn) else {
                    return Err(DecodeErr::new(format!(
                        "class `{}` not found in package graph",
                        qtn.display_name()
                    )));
                };
                let child_args: Vec<JsonTy<'_>> = args.iter().map(JsonTy::Template).collect();
                unsafe {
                    decode_class(
                        worker,
                        node,
                        class,
                        &child_args,
                        depth,
                        skip_top_custom_hook,
                    )
                }
            }
            other => Err(DecodeErr::new(format!(
                "cannot parse JSON into type `{other:?}`"
            ))),
        },
    }
}

fn parse_literal_map_key(worker: &mut OSWorker, key: &str, lit: &Literal) -> Result<Value, String> {
    match lit {
        Literal::String(expected) => {
            if key == expected {
                Ok(worker.alloc_string_val(key))
            } else {
                Err(format!(
                    "expected literal string key \"{expected}\", got \"{key}\""
                ))
            }
        }
        Literal::Int(expected) => match key.parse::<i64>() {
            Ok(v) if v == *expected => Ok(Value::int(v)),
            _ => Err(format!(
                "expected literal int key `{expected}`, got `{key}`"
            )),
        },
        Literal::Bool(expected) => {
            let parsed = match key {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            };
            if parsed == Some(*expected) {
                Ok(Value::boolean(*expected))
            } else {
                Err(format!(
                    "expected literal bool key `{expected}`, got `{key}`"
                ))
            }
        }
        Literal::Bigint(expected) => match parse_decimal_bigint(key) {
            Some(v) if v == *expected => Ok(alloc_num_bigint(worker, &v)),
            _ => Err(format!(
                "expected literal bigint key `{expected}`, got `{key}`"
            )),
        },
        other @ Literal::Float(_) => Err(format!("unsupported JSON literal map key `{other:?}`")),
    }
}

unsafe fn parse_json_map_key(
    worker: &mut OSWorker,
    key: &str,
    key_ty: JsonTy<'_>,
    type_args: &[JsonTy<'_>],
    enclosing_pkg: Option<ThinPtr<PackageObject>>,
) -> Result<Value, String> {
    match key_ty {
        JsonTy::Dynamic => Ok(worker.alloc_string_val(key)),
        JsonTy::Realized(rty) => match rty {
            RealizedTy::String | RealizedTy::Unknown => Ok(worker.alloc_string_val(key)),
            RealizedTy::Enum(head) => {
                let en = unsafe { head.declaration.cast::<EnumObject>() };
                unsafe { parse_enum_variant_str(en, key) }
            }
            RealizedTy::Int => key
                .parse::<i64>()
                .map(Value::int)
                .map_err(|e| format!("expected integer map key: {e}")),
            RealizedTy::Bigint => parse_decimal_bigint(key)
                .map(|bi| alloc_num_bigint(worker, &bi))
                .ok_or_else(|| format!("expected bigint map key, got `{key}`")),
            RealizedTy::Float => key
                .parse::<f64>()
                .map(Value::float)
                .map_err(|e| format!("expected float map key: {e}")),
            RealizedTy::Bool => match key {
                "true" => Ok(Value::boolean(true)),
                "false" => Ok(Value::boolean(false)),
                _ => Err(format!(
                    "expected boolean map key (`true`/`false`), got `{key}`"
                )),
            },
            RealizedTy::Literal(lit, _) => parse_literal_map_key(worker, key, lit),
            RealizedTy::Union(members) => {
                if members.is_empty() {
                    return Err("empty union map key type".to_string());
                }
                let mut last_err = String::new();
                for m in members {
                    match unsafe {
                        parse_json_map_key(
                            worker,
                            key,
                            JsonTy::Realized(m),
                            type_args,
                            enclosing_pkg,
                        )
                    } {
                        Ok(v) => return Ok(v),
                        Err(e) => last_err = e,
                    }
                }
                Err(format!(
                    "key `{key}` did not match union key type ({last_err})"
                ))
            }
            other => Err(format!("unsupported JSON map key type `{other:?}`")),
        },
        JsonTy::Template(tt) => match tt {
            TyTemplate::String | TyTemplate::Unknown => Ok(worker.alloc_string_val(key)),
            TyTemplate::TypeArgRef(idx) => {
                let resolved = type_args
                    .get(*idx as usize)
                    .copied()
                    .unwrap_or(JsonTy::Dynamic);
                unsafe { parse_json_map_key(worker, key, resolved, type_args, enclosing_pkg) }
            }
            TyTemplate::Enum(qtn) => {
                let Some(en) = resolve_enum_in_packages(enclosing_pkg, qtn) else {
                    return Err(format!(
                        "enum `{}` not found in package graph",
                        qtn.display_name()
                    ));
                };
                unsafe { parse_enum_variant_str(en, key) }
            }
            TyTemplate::Int => key
                .parse::<i64>()
                .map(Value::int)
                .map_err(|e| format!("expected integer map key: {e}")),
            TyTemplate::Bigint => parse_decimal_bigint(key)
                .map(|bi| alloc_num_bigint(worker, &bi))
                .ok_or_else(|| format!("expected bigint map key, got `{key}`")),
            TyTemplate::Float => key
                .parse::<f64>()
                .map(Value::float)
                .map_err(|e| format!("expected float map key: {e}")),
            TyTemplate::Bool => match key {
                "true" => Ok(Value::boolean(true)),
                "false" => Ok(Value::boolean(false)),
                _ => Err(format!(
                    "expected boolean map key (`true`/`false`), got `{key}`"
                )),
            },
            TyTemplate::Literal(lit, _) => parse_literal_map_key(worker, key, lit),
            TyTemplate::Union(members) => {
                if members.is_empty() {
                    return Err("empty union map key type".to_string());
                }
                let mut last_err = String::new();
                for m in members {
                    match unsafe {
                        parse_json_map_key(
                            worker,
                            key,
                            JsonTy::Template(m),
                            type_args,
                            enclosing_pkg,
                        )
                    } {
                        Ok(v) => return Ok(v),
                        Err(e) => last_err = e,
                    }
                }
                Err(format!(
                    "key `{key}` did not match union key type ({last_err})"
                ))
            }
            other => Err(format!("unsupported JSON map key type `{other:?}`")),
        },
    }
}

fn format_exception_clearing(worker: &mut OSWorker, exc: Value, fallback: &str) -> String {
    if let Some(msg) = unsafe { format_value_to_string(worker, exc) } {
        msg
    } else {
        let _ = worker.take_exception();
        fallback.to_string()
    }
}

/// If `exc` is already an instance of `baml.json.DecodeError`, extracts its `(message, path)`.
unsafe fn extract_decode_error_instance(worker: &OSWorker, exc: Value) -> Option<DecodeErr> {
    if unsafe { value_layout(exc) } != Some(ObjectLayout::Instance) {
        return None;
    }
    let decode_cls = worker.runtime().json_decode_error_class()?;
    let raw = value_as_raw_ptr(exc);
    let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
    let inst_ref = unsafe { inst.as_ref() };
    let cls = *inst_ref.class();
    let cls_ref = unsafe { cls.as_ref() };
    if cls != decode_cls || *cls_ref.field_count() < 2 {
        return None;
    }
    let type_args = usize::from(*cls_ref.type_args());
    let slots = unsafe { instance_slots_ptr(raw).add(type_args) };
    let msg_val = unsafe { (*slots).get_relaxed() };
    let path_val = unsafe { (*slots.add(1)).get_relaxed() };
    let message = unsafe { read_str(msg_val) }?.to_string();
    let path = unsafe { read_str(path_val) }.unwrap_or("").to_string();
    Some(DecodeErr { message, path })
}

/// Resolves an enum variant by its JSON rename, alias, or BAML name.
pub unsafe fn parse_enum_variant_str(en: ThinPtr<EnumObject>, text: &str) -> Result<Value, String> {
    let en_ref = unsafe { en.as_ref() };
    for &vptr in en_ref.variants() {
        let v = unsafe { &*vptr.as_ref() };
        if v.attrs.skip {
            continue;
        }
        let jname = v.attrs.json_rename.as_deref().or(v.attrs.alias.as_deref());
        if jname == Some(text) || &*v.name == text {
            return Ok(unsafe { enum_variant_to_value(vptr) });
        }
    }
    Err(format!(
        "unknown variant `{text}` for enum `{}`",
        &**en_ref.name()
    ))
}

fn ty_is_null(ty: JsonTy<'_>, type_args: &[JsonTy<'_>]) -> bool {
    match ty {
        JsonTy::Realized(RealizedTy::Null) | JsonTy::Template(TyTemplate::Null) => true,
        JsonTy::Template(TyTemplate::TypeArgRef(idx)) => type_args
            .get(*idx as usize)
            .is_some_and(|&t| ty_is_null(t, type_args)),
        _ => false,
    }
}

fn ty_accepts_null(ty: JsonTy<'_>, type_args: &[JsonTy<'_>]) -> bool {
    match ty {
        JsonTy::Dynamic => true,
        JsonTy::Realized(rty) => match rty {
            RealizedTy::Null | RealizedTy::Unknown => true,
            RealizedTy::Union(members) => members
                .iter()
                .any(|m| ty_accepts_null(JsonTy::Realized(m), type_args)),
            _ => false,
        },
        JsonTy::Template(tt) => match tt {
            TyTemplate::Null | TyTemplate::Unknown => true,
            TyTemplate::TypeArgRef(idx) => type_args
                .get(*idx as usize)
                .is_none_or(|&t| ty_accepts_null(t, type_args)),
            TyTemplate::Union(members) => members
                .iter()
                .any(|m| ty_accepts_null(JsonTy::Template(m), type_args)),
            _ => false,
        },
    }
}

/// Converts a `serde_json::Value` into a dynamic BAML `json` [`Value`].
pub fn json_node_to_dynamic_value(worker: &mut OSWorker, node: &serde_json::Value) -> Value {
    match node {
        serde_json::Value::Null => Value::NULL,
        serde_json::Value::Bool(b) => Value::boolean(*b),
        serde_json::Value::Number(n) => {
            let raw = n.as_str();
            if !raw.contains('.') && !raw.contains('e') && !raw.contains('E') {
                if let Some(i) = n.as_i64() {
                    return Value::int(i);
                }
                if let Some(bi) = parse_decimal_bigint(raw) {
                    return alloc_num_bigint(worker, &bi);
                }
            }
            if let Some(f) = n.as_f64() {
                Value::float(f)
            } else {
                Value::NULL
            }
        }
        serde_json::Value::String(s) => worker.alloc_string_val(s),
        serde_json::Value::Array(items) => {
            let mark = worker.root_mark();
            let arr = worker.alloc_array_val(items.len(), None);
            let r_arr = worker.push_root(arr);
            for item in items {
                let elem = json_node_to_dynamic_value(worker, item);
                let cur_arr = worker.get_root(r_arr);
                unsafe { array_push(worker, cur_arr, elem) };
            }
            let out = worker.get_root(r_arr);
            worker.pop_roots_to(mark);
            out
        }
        serde_json::Value::Object(entries) => {
            let mark = worker.root_mark();
            let map = worker.alloc_map_val(entries.len(), None, None);
            let r_map = worker.push_root(map);
            for (k, v) in entries {
                let key = worker.alloc_string_val(k);
                let r_key = worker.push_root(key);
                let val = json_node_to_dynamic_value(worker, v);
                let cur_map = worker.get_root(r_map);
                let cur_key = worker.get_root(r_key);
                unsafe { map_set(worker, cur_map, cur_key, val) };
                worker.pop_roots_to(r_map + 1);
            }
            let out = worker.get_root(r_map);
            worker.pop_roots_to(mark);
            out
        }
    }
}

unsafe fn stringify_json_value_typed(
    worker: &mut OSWorker,
    val: Value,
    ty: *const TypeObject,
    skip_top_custom_hook: bool,
) -> Result<String, SerializeErr> {
    let jty = unsafe { ty_from_ptr(ty) };
    let node = unsafe { value_to_serde_json_depth(worker, val, jty, 0, skip_top_custom_hook)? };
    serde_json::to_string(&node)
        .map_err(|e| SerializeErr::new("unserializable", format!("JSON serialization error: {e}")))
}

/// Serializes a BAML [`Value`] into a JSON string, invoking custom
/// `ClassHooks::to_json` hooks when present.
pub unsafe fn stringify_json_value(
    worker: &mut OSWorker,
    val: Value,
    ty: *const TypeObject,
) -> Result<String, String> {
    unsafe { stringify_json_value_typed(worker, val, ty, false) }
        .map_err(SerializeErr::into_display_string)
}

/// Serializes a BAML [`Value`] structurally into a JSON string, bypassing only
/// the top-level custom `ClassHooks::to_json` hook on `val`.
pub unsafe fn stringify_json_value_structural(
    worker: &mut OSWorker,
    val: Value,
    ty: *const TypeObject,
) -> Result<String, String> {
    unsafe { stringify_json_value_typed(worker, val, ty, true) }
        .map_err(SerializeErr::into_display_string)
}

/// Converts a BAML [`Value`] into a [`serde_json::Value`], guarded against cycles.
pub unsafe fn value_to_serde_json(
    worker: &mut OSWorker,
    val: Value,
    ty: *const TypeObject,
) -> Result<serde_json::Value, String> {
    let jty = unsafe { ty_from_ptr(ty) };
    unsafe { value_to_serde_json_depth(worker, val, jty, 0, false) }
        .map_err(SerializeErr::into_display_string)
}

fn unwrap_nullable_jty(mut ty: JsonTy<'_>) -> JsonTy<'_> {
    loop {
        match ty {
            JsonTy::Realized(RealizedTy::Union(members)) => {
                let mut non_null = members.iter().filter(|m| !m.is_null());
                if let Some(first) = non_null.next()
                    && non_null.next().is_none()
                {
                    ty = JsonTy::Realized(first);
                    continue;
                }
                return ty;
            }
            JsonTy::Template(TyTemplate::Union(members)) => {
                let mut non_null = members.iter().filter(|m| !matches!(m, TyTemplate::Null));
                if let Some(first) = non_null.next()
                    && non_null.next().is_none()
                {
                    ty = JsonTy::Template(first);
                    continue;
                }
                return ty;
            }
            _ => return ty,
        }
    }
}

unsafe fn value_to_serde_json_depth(
    worker: &mut OSWorker,
    val: Value,
    ty: JsonTy<'_>,
    depth: usize,
    skip_top_custom_hook: bool,
) -> Result<serde_json::Value, SerializeErr> {
    if depth >= MAX_RECURSION_DEPTH {
        return Err(SerializeErr::new(
            "cycle",
            "cycle or maximum JSON serialization depth exceeded",
        ));
    }
    let eff_ty = unwrap_nullable_jty(ty);

    if val.is_null() {
        return Ok(serde_json::Value::Null);
    }
    if let Some(b) = val.as_boolean() {
        return Ok(serde_json::Value::Bool(b));
    }
    if let Some(i) = val.as_int() {
        return Ok(serde_json::Value::Number(i.into()));
    }
    if let Some(f) = val.as_float() {
        return serde_json::Number::from_f64(f)
            .map(serde_json::Value::Number)
            .ok_or_else(|| {
                SerializeErr::new(
                    "non_finite",
                    format!("cannot serialize non-finite float `{f}` to JSON"),
                )
            });
    }

    let Some(layout) = (unsafe { value_layout(val) }) else {
        return Err(SerializeErr::new(
            "unserializable",
            format!(
                "cannot serialize immediate value {:?} to JSON",
                val.header().type_tag()
            ),
        ));
    };

    match layout {
        ObjectLayout::BigInt => {
            let s = unsafe { bigint_to_num(val) }.to_string();
            s.parse::<serde_json::Number>()
                .map(serde_json::Value::Number)
                .map_err(|e| {
                    SerializeErr::new(
                        "unserializable",
                        format!("cannot serialize bigint `{s}` to JSON: {e}"),
                    )
                })
        }
        ObjectLayout::SmolString | ObjectLayout::String | ObjectLayout::StringSlice => {
            let s = unsafe { read_str(val).unwrap_or("") };
            Ok(serde_json::Value::String(s.to_string()))
        }
        ObjectLayout::EnumVariant => {
            let ev = unsafe { &*value_as_raw_ptr(val).cast::<EnumVariantObject>() };
            let out_name: &str = ev
                .attrs
                .json_rename
                .as_deref()
                .or(ev.attrs.alias.as_deref())
                .unwrap_or(&ev.name);
            Ok(serde_json::Value::String(out_name.to_string()))
        }
        ObjectLayout::Array => {
            let mark = worker.root_mark();
            let r_arr = worker.push_root(val);
            let elem_ty = match eff_ty {
                JsonTy::Realized(RealizedTy::List(e)) => JsonTy::Realized(e),
                JsonTy::Template(TyTemplate::List(e)) => JsonTy::Template(e),
                _ => JsonTy::Dynamic,
            };

            let mut out = Vec::new();
            let mut i = 0usize;
            loop {
                let cur_arr = value_as_raw_ptr(worker.get_root(r_arr)).cast::<ArrayObject>();
                let (cur_len, st) = unsafe { snapshot_array_len_and_storage(cur_arr) };
                if i >= cur_len {
                    break;
                }
                let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                let elem = unsafe { (*data.add(i)).get_relaxed() };
                match unsafe { value_to_serde_json_depth(worker, elem, elem_ty, depth + 1, false) }
                {
                    Ok(v) => out.push(v),
                    Err(e) => {
                        worker.pop_roots_to(mark);
                        return Err(e.prepend_index(i));
                    }
                }
                i += 1;
            }
            worker.pop_roots_to(mark);
            Ok(serde_json::Value::Array(out))
        }
        ObjectLayout::Tuple => {
            let mark = worker.root_mark();
            let r_tup = worker.push_root(val);
            let raw = value_as_raw_ptr(val);
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            let mut out = Vec::with_capacity(len);
            for i in 0..len {
                let cur_raw = value_as_raw_ptr(worker.get_root(r_tup));
                let slots = unsafe { tuple_data_ptr(cur_raw) };
                let elem = unsafe { (*slots.add(i)).value };
                let elem_ty = match eff_ty {
                    JsonTy::Realized(RealizedTy::Tuple(elems)) => {
                        elems.get(i).map_or(JsonTy::Dynamic, JsonTy::Realized)
                    }
                    JsonTy::Template(TyTemplate::Tuple(elems)) => {
                        elems.get(i).map_or(JsonTy::Dynamic, JsonTy::Template)
                    }
                    _ => JsonTy::Dynamic,
                };
                match unsafe { value_to_serde_json_depth(worker, elem, elem_ty, depth + 1, false) }
                {
                    Ok(v) => out.push(v),
                    Err(e) => {
                        worker.pop_roots_to(mark);
                        return Err(e.prepend_index(i));
                    }
                }
            }
            worker.pop_roots_to(mark);
            Ok(serde_json::Value::Array(out))
        }
        ObjectLayout::Map => {
            let mark = worker.root_mark();
            let r_map = worker.push_root(val);
            let val_ty = match eff_ty {
                JsonTy::Realized(RealizedTy::Map { value, .. }) => JsonTy::Realized(value),
                JsonTy::Template(TyTemplate::Map { value, .. }) => JsonTy::Template(value),
                _ => JsonTy::Dynamic,
            };

            let mut out = serde_json::Map::new();
            let cur_map = value_as_raw_ptr(worker.get_root(r_map)).cast::<MapObject>();
            let entries_ptr = unsafe { (*cur_map).entries };
            let used = unsafe {
                (&*(&raw const (*cur_map).used).cast::<AtomicU32>()).load(Ordering::Acquire)
            } as usize;
            #[allow(clippy::cast_possible_truncation)]
            let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
            if cap > 0 && used > 0 {
                let limit = used.min(cap);
                let r_entries = worker.push_root(unsafe {
                    Value::object(TAG_OBJ_GENERIC, entries_ptr.cast::<Object>())
                });
                for i in 0..limit {
                    let cur_entries_raw = value_as_raw_ptr(worker.get_root(r_entries));
                    let cur_entries = unsafe {
                        ThinPtr::<MapEntriesObject>::from_addr(NonNull::new_unchecked(
                            cur_entries_raw.cast(),
                        ))
                    };
                    #[allow(clippy::cast_possible_truncation)]
                    let cur_cap = unsafe { *cur_entries.as_ref().capacity() } as usize;
                    if i >= cur_cap {
                        break;
                    }
                    let hashes = unsafe { map_entries_hashes_ptr_raw(cur_entries_raw, cur_cap) };
                    let h =
                        unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
                    if h == 0 {
                        continue;
                    }
                    let rec = unsafe { &*map_entries_records_ptr(cur_entries_raw).add(i) };
                    let entry_key = rec.key.get_relaxed();
                    let entry_val = rec.value.get_relaxed();
                    let r_val = worker.push_root(entry_val);
                    let k_str = if unsafe { value_layout(entry_key) }
                        == Some(ObjectLayout::EnumVariant)
                    {
                        let ev =
                            unsafe { &*value_as_raw_ptr(entry_key).cast::<EnumVariantObject>() };
                        ev.attrs
                            .json_rename
                            .as_deref()
                            .or(ev.attrs.alias.as_deref())
                            .unwrap_or(&ev.name)
                            .to_string()
                    } else {
                        let Some(s) = (unsafe { format_value_to_string(worker, entry_key) }) else {
                            let _ = worker.take_exception();
                            worker.pop_roots_to(mark);
                            return Err(SerializeErr::new(
                                "map_key",
                                "map key formatting threw an exception",
                            ));
                        };
                        s
                    };
                    let cur_val = worker.get_root(r_val);
                    worker.pop_roots_to(r_val);
                    match unsafe {
                        value_to_serde_json_depth(worker, cur_val, val_ty, depth + 1, false)
                    } {
                        Ok(v) => {
                            out.insert(k_str, v);
                        }
                        Err(e) => {
                            worker.pop_roots_to(mark);
                            return Err(e.prepend_key(&k_str));
                        }
                    }
                }
            }
            worker.pop_roots_to(mark);
            Ok(serde_json::Value::Object(out))
        }
        ObjectLayout::RustInstance => {
            let raw = value_as_raw_ptr(val);
            let inst = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let inst_ref = unsafe { inst.as_ref() };
            let cname = unsafe { inst_ref.class().as_ref().name().to_string() };
            Err(SerializeErr::new(
                "unserializable",
                format!("cannot serialize native class `{cname}` to JSON"),
            ))
        }
        ObjectLayout::Instance => {
            let mark = worker.root_mark();
            let r_inst = worker.push_root(val);
            let raw = value_as_raw_ptr(val);
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let class = unsafe { *inst.as_ref().class() };
            let cls_ref = unsafe { class.as_ref() };

            if !skip_top_custom_hook
                && let Some(to_json_fn) = unsafe { lookup_class_to_json(cls_ref) }
            {
                let (ih, ip) = value_to_parts(worker.get_root(r_inst));
                let mut out = Value::NULL;
                let w_ptr = ptr::from_mut(worker).cast::<c_void>();
                unsafe { to_json_fn(w_ptr, ih, ip, &raw mut out) };
                if let Some((exc, _ctx)) = worker.take_exception() {
                    let msg = format_exception_clearing(worker, exc, "to_json threw an exception");
                    worker.pop_roots_to(mark);
                    return Err(SerializeErr::new("unserializable", msg));
                }
                let res = unsafe {
                    value_to_serde_json_depth(worker, out, JsonTy::Dynamic, depth + 1, false)
                };
                worker.pop_roots_to(mark);
                return res;
            }

            if cls_ref.kind().contains(ClassKind::RUST) {
                worker.pop_roots_to(mark);
                return Err(SerializeErr::new(
                    "unserializable",
                    format!(
                        "cannot serialize native class `{}` to JSON",
                        &**cls_ref.name()
                    ),
                ));
            }

            let type_args = usize::from(*cls_ref.type_args());
            let fields = cls_ref.fields();

            let mut obj = serde_json::Map::new();
            for (i, field) in fields.iter().enumerate() {
                if field.attrs.skip {
                    continue;
                }
                let cur_raw = value_as_raw_ptr(worker.get_root(r_inst));
                let field_val =
                    unsafe { (*instance_slots_ptr(cur_raw).add(type_args + i)).get_relaxed() };
                if field.attrs.json_omit_null && field_val.is_null() {
                    continue;
                }
                let key: &str = field
                    .attrs
                    .json_rename
                    .as_deref()
                    .or(field.attrs.alias.as_deref())
                    .unwrap_or(&field.name);
                let fty = JsonTy::Template(&field.ty);
                match unsafe { value_to_serde_json_depth(worker, field_val, fty, depth + 1, false) }
                {
                    Ok(jv) => {
                        obj.insert(key.to_string(), jv);
                    }
                    Err(e) => {
                        worker.pop_roots_to(mark);
                        return Err(e.prepend_field(key));
                    }
                }
            }
            worker.pop_roots_to(mark);
            Ok(serde_json::Value::Object(obj))
        }
        ObjectLayout::Bytes => Err(SerializeErr::new(
            "uint8array",
            "cannot serialize `uint8array` to JSON",
        )),
        ObjectLayout::Closure
        | ObjectLayout::BoundMethod
        | ObjectLayout::RawFunction
        | ObjectLayout::RealizedFunction
        | ObjectLayout::HostClosure => Err(SerializeErr::new(
            "function",
            "cannot serialize function to JSON",
        )),
        ObjectLayout::Future => Err(SerializeErr::new(
            "future",
            "cannot serialize `future` to JSON",
        )),
        other => Err(SerializeErr::new(
            "unserializable",
            format!("cannot serialize value with layout {other:?} to JSON"),
        )),
    }
}

// ============================================================================
// Typed JSON Error Class Registration & Construction
// ============================================================================

/// Registers the static [`ClassObject`] pointers for
/// `baml.json.{ParseError, DecodeError, SerializationError}` during `baml_program_init`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_register_json_error_classes(
    worker: *mut OSWorker,
    parse_cls: Option<ThinPtr<ClassObject>>,
    decode_cls: Option<ThinPtr<ClassObject>>,
    ser_cls: Option<ThinPtr<ClassObject>>,
) {
    if !worker.is_null() {
        let rt = unsafe { (&*worker).runtime() };
        rt.set_json_parse_error_class(parse_cls);
        rt.set_json_decode_error_class(decode_cls);
        rt.set_json_serialization_error_class(ser_cls);
    }
}

unsafe fn throw_json_parse_error(w: &mut OSWorker, message: &str) {
    let Some(cls) = w.runtime().json_parse_error_class() else {
        w.throw_message(&format!("JsonParseError: {message}"));
        return;
    };
    let cls_ref = unsafe { cls.as_ref() };
    if *cls_ref.field_count() < 1 {
        w.throw_message(&format!("JsonParseError: {message}"));
        return;
    }
    let mark = w.root_mark();
    let inst = unsafe { w.alloc_instance_val(cls) };
    let r_inst = w.push_root(inst);
    let msg_val = w.alloc_string_val(message);
    let live_inst = w.get_root(r_inst);
    let raw = value_as_raw_ptr(live_inst);
    let type_args = usize::from(*cls_ref.type_args());
    w.heap().store_slot(
        w.no_gc(),
        unsafe { &*instance_slots_ptr(raw).add(type_args) },
        msg_val,
    );
    w.set_exception(live_inst);
    w.pop_roots_to(mark);
}

unsafe fn throw_json_decode_error(w: &mut OSWorker, err: DecodeErr) {
    let Some(cls) = w.runtime().json_decode_error_class() else {
        w.throw_message(&format!("JsonParseError: {}", err.into_display_string()));
        return;
    };
    let cls_ref = unsafe { cls.as_ref() };
    if *cls_ref.field_count() < 2 {
        w.throw_message(&format!("JsonParseError: {}", err.into_display_string()));
        return;
    }
    let mark = w.root_mark();
    let inst = unsafe { w.alloc_instance_val(cls) };
    let r_inst = w.push_root(inst);
    let msg_val = w.alloc_string_val(&err.message);
    let r_msg = w.push_root(msg_val);
    let path_val = w.alloc_string_val(&err.path);
    let live_inst = w.get_root(r_inst);
    let live_msg = w.get_root(r_msg);
    let raw = value_as_raw_ptr(live_inst);
    let type_args = usize::from(*cls_ref.type_args());
    unsafe {
        let slots = instance_slots_ptr(raw).add(type_args);
        let no_gc = w.no_gc();
        w.heap().store_slot(no_gc, &*slots, live_msg);
        w.heap().store_slot(no_gc, &*slots.add(1), path_val);
    }
    w.set_exception(live_inst);
    w.pop_roots_to(mark);
}

unsafe fn throw_json_serialization_error(w: &mut OSWorker, err: SerializeErr) {
    let Some(cls) = w.runtime().json_serialization_error_class() else {
        w.throw_message(&format!(
            "JsonStringifyError: {}",
            err.into_display_string()
        ));
        return;
    };
    let cls_ref = unsafe { cls.as_ref() };
    if *cls_ref.field_count() < 3 {
        w.throw_message(&format!(
            "JsonStringifyError: {}",
            err.into_display_string()
        ));
        return;
    }
    let mark = w.root_mark();
    let inst = unsafe { w.alloc_instance_val(cls) };
    let r_inst = w.push_root(inst);
    let msg_val = w.alloc_string_val(&err.message);
    let r_msg = w.push_root(msg_val);
    let path_val = w.alloc_string_val(&err.path);
    let r_path = w.push_root(path_val);
    let reason_val = w.alloc_string_val(err.reason);
    let live_inst = w.get_root(r_inst);
    let live_msg = w.get_root(r_msg);
    let live_path = w.get_root(r_path);
    let raw = value_as_raw_ptr(live_inst);
    let type_args = usize::from(*cls_ref.type_args());
    unsafe {
        let slots = instance_slots_ptr(raw).add(type_args);
        let no_gc = w.no_gc();
        w.heap().store_slot(no_gc, &*slots, live_msg);
        w.heap().store_slot(no_gc, &*slots.add(1), live_path);
        w.heap().store_slot(no_gc, &*slots.add(2), reason_val);
    }
    w.set_exception(live_inst);
    w.pop_roots_to(mark);
}

// ============================================================================
// Cross-Platform C-ABI Entrypoints (`baml.json.parse<T>` / `baml.json.stringify`)
// ============================================================================

/// Parses a BAML string as JSON into `ty`, writing the result to `out`; sets an exception on error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_json_parse(
    worker: *mut OSWorker,
    json_hdr: usize,
    json_pay: usize,
    ty: *const TypeObject,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let json_str = value_from_parts(json_hdr, json_pay);
    let Some(raw) = (unsafe { read_str(json_str) }) else {
        unsafe { throw_json_parse_error(w, "expected string input") };
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };
    let owned = raw.to_string();
    let res = match unsafe { parse_json_value_typed(w, &owned, ty, false) } {
        Ok(val) => val,
        Err(ParseOrDecodeErr::Parse(msg)) => {
            unsafe { throw_json_parse_error(w, &msg) };
            Value::NULL
        }
        Err(ParseOrDecodeErr::Decode(err)) => {
            unsafe { throw_json_decode_error(w, err) };
            Value::NULL
        }
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Parses a BAML string structurally as JSON into `ty`, bypassing only the
/// top-level custom `from_json` hook on `ty`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_json_parse_structural(
    worker: *mut OSWorker,
    json_hdr: usize,
    json_pay: usize,
    ty: *const TypeObject,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let json_str = value_from_parts(json_hdr, json_pay);
    let Some(raw) = (unsafe { read_str(json_str) }) else {
        unsafe { throw_json_parse_error(w, "expected string input") };
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };
    let owned = raw.to_string();
    let res = match unsafe { parse_json_value_typed(w, &owned, ty, true) } {
        Ok(val) => val,
        Err(ParseOrDecodeErr::Parse(msg)) => {
            unsafe { throw_json_parse_error(w, &msg) };
            Value::NULL
        }
        Err(ParseOrDecodeErr::Decode(err)) => {
            unsafe { throw_json_decode_error(w, err) };
            Value::NULL
        }
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Serializes a BAML [`Value`] into a JSON string written to `out`; sets an exception on error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_json_stringify(
    worker: *mut OSWorker,
    val_hdr: usize,
    val_pay: usize,
    ty: *const TypeObject,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let res = match unsafe {
        stringify_json_value_typed(w, value_from_parts(val_hdr, val_pay), ty, false)
    } {
        Ok(s) => w.alloc_string_val(&s),
        Err(err) => {
            unsafe { throw_json_serialization_error(w, err) };
            Value::NULL
        }
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Serializes a BAML [`Value`] structurally into a JSON string, bypassing only
/// the top-level custom `to_json` hook on `val`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_json_stringify_structural(
    worker: *mut OSWorker,
    val_hdr: usize,
    val_pay: usize,
    ty: *const TypeObject,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let res = match unsafe {
        stringify_json_value_typed(w, value_from_parts(val_hdr, val_pay), ty, true)
    } {
        Ok(s) => w.alloc_string_val(&s),
        Err(err) => {
            unsafe { throw_json_serialization_error(w, err) };
            Value::NULL
        }
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}
