//! JSON parsing and serialization for BAML runtime values.
//!
//! Supports all BAML value and type kinds, respects `FieldDesc::json_name` and
//! `FIELD_FLAG_*` / `ClassObject::json_omit_nulls`, invokes custom BAML
//! `ClassObject::from_json_fn` / `ClassObject::to_json_fn` hooks inside the
//! live [`Mutator`] with full GC rooting and cycle guards, and cleans up any
//! secondary exception state on error paths.

use std::{ffi::c_void, ptr};

use baml_runtime_abi::{
    layout::{FIELD_FLAG_JSON_OMIT_NULL, FIELD_FLAG_OPTIONAL, FIELD_FLAG_SKIP},
    object::{
        ArrayObject, ArrayStorageObject, ClassObject, EnumVariantObject, FieldDesc, InstanceObject,
        MapEntriesObject, MapObject, TupleObject, TypeKind, TypeObject,
    },
    value::{Value, atomic_load_value_relaxed, atomic_store_value_pub, tag},
};

use crate::{
    mutator::Mutator,
    ops::{MAX_RECURSION_DEPTH, array_push, format_value_to_string, map_set, raw_str, read_str},
};

/// Parses a JSON text string into a BAML [`Value`] conforming to `ty`.
pub unsafe fn parse_json_value(
    mutator: &mut Mutator,
    raw: &str,
    ty: *const TypeObject,
) -> Result<Value, String> {
    let node: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid JSON: {e}"))?;
    unsafe { parse_serde_json_value(mutator, &node, ty) }
}

/// Parses a JSON text string structurally into `ty`, bypassing only the top-level
/// custom `from_json_fn` hook on `ty` (used by `baml._from_json_structural_default`
/// so custom `FromJson` hooks can delegate without infinite recursion).
pub unsafe fn parse_json_value_structural(
    mutator: &mut Mutator,
    raw: &str,
    ty: *const TypeObject,
) -> Result<Value, String> {
    let node: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid JSON: {e}"))?;
    unsafe { parse_serde_json_depth(mutator, &node, ty, 0, true) }
}

/// Converts a parsed [`serde_json::Value`] into a BAML [`Value`] conforming to `ty`.
///
/// Every intermediate heap allocation is rooted in `mutator.root_values` so
/// custom `from_json_fn` hooks (and any GC cycles they trigger) cannot corrupt
/// partially built structures or sibling arguments.
pub unsafe fn parse_serde_json_value(
    mutator: &mut Mutator,
    node: &serde_json::Value,
    ty: *const TypeObject,
) -> Result<Value, String> {
    unsafe { parse_serde_json_depth(mutator, node, ty, 0, false) }
}

unsafe fn parse_serde_json_depth(
    mutator: &mut Mutator,
    node: &serde_json::Value,
    ty: *const TypeObject,
    depth: usize,
    skip_top_custom_hook: bool,
) -> Result<Value, String> {
    if depth >= MAX_RECURSION_DEPTH {
        return Err("maximum JSON nesting depth exceeded".to_string());
    }
    if ty.is_null() {
        return Ok(json_node_to_dynamic_value(mutator, node));
    }

    let kind = unsafe { (*ty).kind };
    match kind {
        TypeKind::Unknown => Ok(json_node_to_dynamic_value(mutator, node)),
        TypeKind::Never => Err("cannot parse value of type `never`".to_string()),
        TypeKind::Null => match node {
            serde_json::Value::Null => Ok(Value::NULL),
            _ => Err(format!("expected `null`, got {node}")),
        },
        TypeKind::Bool => match node {
            serde_json::Value::Bool(b) => Ok(Value::bool(*b)),
            _ => Err(format!("expected `bool`, got {node}")),
        },
        TypeKind::Int => match node {
            serde_json::Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Ok(Value::int(i))
                } else {
                    Err(format!("expected 64-bit integer, got {node}"))
                }
            }
            _ => Err(format!("expected `int`, got {node}")),
        },
        TypeKind::Float => match node {
            serde_json::Value::Number(n) => {
                if let Some(f) = n.as_f64() {
                    Ok(Value::float(f))
                } else {
                    Err(format!("expected float, got {node}"))
                }
            }
            _ => Err(format!("expected `float`, got {node}")),
        },
        TypeKind::String => match node {
            serde_json::Value::String(s) => Ok(mutator.alloc_string(s)),
            _ => Err(format!("expected `string`, got {node}")),
        },
        TypeKind::LiteralInt => {
            let expected = unsafe { (*ty).literal_payload };
            #[allow(clippy::cast_possible_wrap)]
            let expected_i64 = expected as i64;
            match node.as_i64() {
                Some(i) if i == expected_i64 => Ok(Value::int(i)),
                _ => Err(format!("expected literal int `{expected_i64}`, got {node}")),
            }
        }
        TypeKind::LiteralBool => {
            let expected = unsafe { (*ty).literal_payload } != 0;
            match node.as_bool() {
                Some(b) if b == expected => Ok(Value::bool(b)),
                _ => Err(format!("expected literal bool `{expected}`, got {node}")),
            }
        }
        TypeKind::LiteralFloat => {
            let expected = f64::from_bits(unsafe { (*ty).literal_payload } as u64);
            match node.as_f64() {
                Some(f) if f == expected => Ok(Value::float(f)),
                _ => Err(format!("expected literal float `{expected}`, got {node}")),
            }
        }
        TypeKind::LiteralString => {
            let lit_ptr = unsafe { (*ty).literal_payload as *const u8 };
            let lit_len = unsafe { (*ty).literal_tag };
            let expected = unsafe { raw_str(lit_ptr, lit_len) };
            match node.as_str() {
                Some(s) if s == expected => Ok(mutator.alloc_string(s)),
                _ => Err(format!(
                    "expected literal string \"{expected}\", got {node}"
                )),
            }
        }
        TypeKind::Optional => {
            if node.is_null() {
                return Ok(Value::NULL);
            }
            let inner = if unsafe { (*ty).args_len > 0 && !(*ty).args_ptr.is_null() } {
                unsafe { *(*ty).args_ptr }
            } else {
                ptr::null()
            };
            unsafe { parse_serde_json_depth(mutator, node, inner, depth + 1, false) }
        }
        TypeKind::Union => {
            let args_len = unsafe { (*ty).args_len };
            let args_ptr = unsafe { (*ty).args_ptr };
            if args_len == 0 || args_ptr.is_null() {
                return Err("empty union type".to_string());
            }
            let mut last_err = String::new();
            for i in 0..args_len {
                let member = unsafe { *args_ptr.add(i) };
                match unsafe { parse_serde_json_depth(mutator, node, member, depth + 1, false) } {
                    Ok(v) => return Ok(v),
                    Err(e) => {
                        // Ensure a failing union member never leaves a dirty exception behind.
                        let _ = mutator.take_exception();
                        last_err = e;
                    }
                }
            }
            Err(format!(
                "value did not match any union variant ({last_err})"
            ))
        }
        TypeKind::Array => {
            let serde_json::Value::Array(items) = node else {
                return Err(format!("expected JSON array, got {node}"));
            };
            let elem_ty = if unsafe { (*ty).args_len > 0 && !(*ty).args_ptr.is_null() } {
                unsafe { *(*ty).args_ptr }
            } else {
                ptr::null()
            };

            let mark = mutator.root_mark();
            let arr = mutator.alloc_array(items.len(), elem_ty);
            let r_arr = mutator.push_root(arr);

            for (i, item) in items.iter().enumerate() {
                let elem = match unsafe {
                    parse_serde_json_depth(mutator, item, elem_ty, depth + 1, false)
                } {
                    Ok(v) => v,
                    Err(e) => {
                        mutator.pop_roots_to(mark);
                        return Err(format!("array element [{i}]: {e}"));
                    }
                };
                let cur_arr = mutator.get_root(r_arr);
                unsafe { array_push(mutator, cur_arr, elem) };
            }

            let out = mutator.get_root(r_arr);
            mutator.pop_roots_to(mark);
            Ok(out)
        }
        TypeKind::Map => {
            let serde_json::Value::Object(entries) = node else {
                return Err(format!("expected JSON object for map, got {node}"));
            };
            let (key_ty, val_ty) = if unsafe { (*ty).args_len >= 2 && !(*ty).args_ptr.is_null() } {
                unsafe { (*(*ty).args_ptr, *(*ty).args_ptr.add(1)) }
            } else {
                (ptr::null(), ptr::null())
            };

            let mark = mutator.root_mark();
            let map = mutator.alloc_map(entries.len(), key_ty, val_ty);
            let r_map = mutator.push_root(map);

            for (k, v) in entries {
                let key_val = match unsafe { parse_json_map_key(mutator, k, key_ty) } {
                    Ok(kv) => kv,
                    Err(e) => {
                        mutator.pop_roots_to(mark);
                        return Err(format!("map key `{k}`: {e}"));
                    }
                };
                let r_key = mutator.push_root(key_val);

                let val_val =
                    match unsafe { parse_serde_json_depth(mutator, v, val_ty, depth + 1, false) } {
                        Ok(vv) => vv,
                        Err(e) => {
                            mutator.pop_roots_to(mark);
                            return Err(format!("map key `{k}`: {e}"));
                        }
                    };
                let cur_map = mutator.get_root(r_map);
                let cur_key = mutator.get_root(r_key);
                unsafe { map_set(mutator, cur_map, cur_key, val_val) };
                if let Some((exc, _)) = mutator.take_exception() {
                    let msg = format_exception_clearing(mutator, exc, "map key insertion failed");
                    mutator.pop_roots_to(mark);
                    return Err(msg);
                }
                mutator.pop_roots_to(r_map + 1);
            }

            let out = mutator.get_root(r_map);
            mutator.pop_roots_to(mark);
            Ok(out)
        }
        TypeKind::Tuple => {
            let serde_json::Value::Array(items) = node else {
                return Err(format!("expected JSON array for tuple, got {node}"));
            };
            let args_len = unsafe { (*ty).args_len };
            let args_ptr = unsafe { (*ty).args_ptr };
            if items.len() != args_len || (args_len > 0 && args_ptr.is_null()) {
                return Err(format!(
                    "tuple length mismatch: expected {args_len}, got {}",
                    items.len()
                ));
            }
            let mark = mutator.root_mark();
            for (i, item) in items.iter().enumerate() {
                let elem_ty = unsafe { *args_ptr.add(i) };
                let v = match unsafe {
                    parse_serde_json_depth(mutator, item, elem_ty, depth + 1, false)
                } {
                    Ok(v) => v,
                    Err(e) => {
                        mutator.pop_roots_to(mark);
                        return Err(format!("tuple element [{i}]: {e}"));
                    }
                };
                mutator.push_root(v);
            }
            let elems: Vec<Value> = (0..args_len).map(|i| mutator.get_root(mark + i)).collect();
            let tup = mutator.alloc_tuple(&elems);
            mutator.pop_roots_to(mark);
            Ok(tup)
        }
        TypeKind::Enum => {
            let serde_json::Value::String(s) = node else {
                return Err(format!("expected JSON string for enum, got {node}"));
            };
            let class = unsafe { (*ty).class };
            if class.is_null() {
                return Err("enum type has null ClassObject".to_string());
            }
            unsafe { parse_enum_variant_str(class, s) }
        }
        TypeKind::Class => {
            let class = unsafe { (*ty).class };
            if class.is_null() {
                return Err("class type has null ClassObject".to_string());
            }

            // Custom `implements baml.FromJson` hook takes precedence unless bypassed
            // by a top-level structural-default delegation.
            if !skip_top_custom_hook && let Some(from_json_fn) = unsafe { (*class).from_json_fn } {
                let mark = mutator.root_mark();
                let json_val = json_node_to_dynamic_value(mutator, node);
                let r_json = mutator.push_root(json_val);
                let (jh, jp) = mutator.get_root(r_json).to_parts();
                let mut out = Value::NULL;
                let m_ptr = ptr::from_mut(mutator).cast::<c_void>();
                unsafe { from_json_fn(m_ptr, jh, jp, &raw mut out) };
                mutator.pop_roots_to(mark);

                if let Some((exc, _ctx)) = mutator.take_exception() {
                    let msg =
                        format_exception_clearing(mutator, exc, "from_json threw an exception");
                    return Err(msg);
                }
                return Ok(out);
            }

            let serde_json::Value::Object(obj_map) = node else {
                let cname = unsafe { raw_str((*class).name_ptr, (*class).name_len) };
                return Err(format!(
                    "expected JSON object for class `{cname}`, got {node}"
                ));
            };

            let field_count = unsafe { (*class).field_count as usize };
            let generic_count = unsafe { (*class).generic_count as usize };
            let fields_ptr = unsafe { (*class).fields_ptr };

            let mark = mutator.root_mark();
            let inst = unsafe { mutator.alloc_instance(class) };
            let r_inst = mutator.push_root(inst);

            for i in 0..field_count {
                let fd: *const FieldDesc = unsafe { fields_ptr.add(i) };
                let flags = unsafe { (*fd).flags };
                if flags & FIELD_FLAG_SKIP != 0 {
                    continue;
                }
                let field_name = unsafe { raw_str((*fd).name_ptr, (*fd).name_len) };
                let json_name = unsafe { raw_str((*fd).json_name_ptr, (*fd).json_name_len) };
                let lookup_name = if json_name.is_empty() {
                    field_name
                } else {
                    json_name
                };
                let field_ty = unsafe { (*fd).ty };

                let field_val = if let Some(field_node) = obj_map.get(lookup_name).or_else(|| {
                    if lookup_name != field_name {
                        obj_map.get(field_name)
                    } else {
                        None
                    }
                }) {
                    match unsafe {
                        parse_serde_json_depth(mutator, field_node, field_ty, depth + 1, false)
                    } {
                        Ok(v) => v,
                        Err(e) => {
                            mutator.pop_roots_to(mark);
                            return Err(format!("field `{lookup_name}`: {e}"));
                        }
                    }
                } else if flags & FIELD_FLAG_OPTIONAL != 0 || unsafe { type_accepts_null(field_ty) }
                {
                    Value::NULL
                } else {
                    let cname = unsafe { raw_str((*class).name_ptr, (*class).name_len) };
                    mutator.pop_roots_to(mark);
                    return Err(format!(
                        "missing required field `{lookup_name}` on class `{cname}`"
                    ));
                };

                let cur_inst = mutator
                    .get_root(r_inst)
                    .as_ptr_unchecked()
                    .cast::<InstanceObject>();
                unsafe {
                    atomic_store_value_pub(
                        InstanceObject::slots_ptr(cur_inst).add(generic_count + i),
                        field_val,
                    );
                }
            }

            let out = mutator.get_root(r_inst);
            mutator.pop_roots_to(mark);
            Ok(out)
        }
        other => Err(format!("cannot parse JSON into type kind `{other:?}`")),
    }
}

/// Strictly parses a JSON object key string into a BAML map key [`Value`] according to `key_ty`.
unsafe fn parse_json_map_key(
    mutator: &mut Mutator,
    key: &str,
    key_ty: *const TypeObject,
) -> Result<Value, String> {
    if key_ty.is_null() {
        return Ok(mutator.alloc_string(key));
    }
    match unsafe { (*key_ty).kind } {
        TypeKind::String | TypeKind::Unknown => Ok(mutator.alloc_string(key)),
        TypeKind::Enum => {
            let class = unsafe { (*key_ty).class };
            if class.is_null() {
                return Err("enum key type has null ClassObject".to_string());
            }
            unsafe { parse_enum_variant_str(class, key) }
        }
        TypeKind::Int => key
            .parse::<i64>()
            .map(Value::int)
            .map_err(|e| format!("expected integer map key: {e}")),
        TypeKind::Float => key
            .parse::<f64>()
            .map(Value::float)
            .map_err(|e| format!("expected float map key: {e}")),
        TypeKind::Bool => match key {
            "true" => Ok(Value::bool(true)),
            "false" => Ok(Value::bool(false)),
            _ => Err(format!(
                "expected boolean map key (`true`/`false`), got `{key}`"
            )),
        },
        TypeKind::LiteralString => {
            let lit_ptr = unsafe { (*key_ty).literal_payload as *const u8 };
            let lit_len = unsafe { (*key_ty).literal_tag };
            let expected = unsafe { raw_str(lit_ptr, lit_len) };
            if key == expected {
                Ok(mutator.alloc_string(key))
            } else {
                Err(format!(
                    "expected literal string key \"{expected}\", got \"{key}\""
                ))
            }
        }
        TypeKind::LiteralInt => {
            #[allow(clippy::cast_possible_wrap)]
            let expected = unsafe { (*key_ty).literal_payload as i64 };
            match key.parse::<i64>() {
                Ok(v) if v == expected => Ok(Value::int(v)),
                _ => Err(format!(
                    "expected literal int key `{expected}`, got `{key}`"
                )),
            }
        }
        TypeKind::LiteralBool => {
            let expected = unsafe { (*key_ty).literal_payload != 0 };
            let parsed = match key {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            };
            if parsed == Some(expected) {
                Ok(Value::bool(expected))
            } else {
                Err(format!(
                    "expected literal bool key `{expected}`, got `{key}`"
                ))
            }
        }
        TypeKind::Union => {
            let len = unsafe { (*key_ty).args_len };
            let ptr = unsafe { (*key_ty).args_ptr };
            if len == 0 || ptr.is_null() {
                return Err("empty union map key type".to_string());
            }
            let mut last_err = String::new();
            for i in 0..len {
                let member = unsafe { *ptr.add(i) };
                match unsafe { parse_json_map_key(mutator, key, member) } {
                    Ok(v) => return Ok(v),
                    Err(e) => last_err = e,
                }
            }
            Err(format!(
                "key `{key}` did not match union key type ({last_err})"
            ))
        }
        other => Err(format!("unsupported JSON map key type `{other:?}`")),
    }
}

/// Formats an exception value into a string and clears any secondary exception
/// that `format_value_to_string` itself might have raised.
fn format_exception_clearing(mutator: &mut Mutator, exc: Value, fallback: &str) -> String {
    if let Some(msg) = unsafe { format_value_to_string(mutator, exc) } {
        msg
    } else {
        let _ = mutator.take_exception();
        fallback.to_string()
    }
}

/// Resolves an enum variant by its JSON name or BAML name.
pub unsafe fn parse_enum_variant_str(
    class: *const ClassObject,
    text: &str,
) -> Result<Value, String> {
    let count = unsafe { (*class).variant_count };
    let variants = unsafe { (*class).variants_ptr };
    if !variants.is_null() {
        for i in 0..count {
            let v = unsafe { *variants.add(i) };
            if v.is_null() {
                continue;
            }
            let jname = unsafe { raw_str((*v).json_name_ptr, (*v).json_name_len) };
            let name = unsafe { raw_str((*v).name_ptr, (*v).name_len) };
            if (!jname.is_empty() && jname == text) || name == text {
                return Ok(Value::ptr(tag::ENUM_VARIANT, v.cast_mut().cast::<u8>()));
            }
        }
    }
    let cname = unsafe { raw_str((*class).name_ptr, (*class).name_len) };
    Err(format!("unknown variant `{text}` for enum `{cname}`"))
}

unsafe fn type_accepts_null(ty: *const TypeObject) -> bool {
    if ty.is_null() {
        return true;
    }
    match unsafe { (*ty).kind } {
        TypeKind::Null | TypeKind::Optional | TypeKind::Unknown => true,
        TypeKind::Union => {
            let len = unsafe { (*ty).args_len };
            let ptr = unsafe { (*ty).args_ptr };
            if ptr.is_null() {
                return false;
            }
            for i in 0..len {
                if unsafe { type_accepts_null(*ptr.add(i)) } {
                    return true;
                }
            }
            false
        }
        _ => false,
    }
}

/// Converts a `serde_json::Value` into a dynamic BAML `json` [`Value`]
/// (`null`, `bool`, `int`, `float`, `string`, `Array`, or `Map`), rooting all
/// intermediate allocations across GC.
pub fn json_node_to_dynamic_value(mutator: &mut Mutator, node: &serde_json::Value) -> Value {
    match node {
        serde_json::Value::Null => Value::NULL,
        serde_json::Value::Bool(b) => Value::bool(*b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::int(i)
            } else if let Some(f) = n.as_f64() {
                Value::float(f)
            } else {
                Value::NULL
            }
        }
        serde_json::Value::String(s) => mutator.alloc_string(s),
        serde_json::Value::Array(items) => {
            let mark = mutator.root_mark();
            let arr = mutator.alloc_array(items.len(), ptr::null());
            let r_arr = mutator.push_root(arr);
            for item in items {
                let elem = json_node_to_dynamic_value(mutator, item);
                let cur_arr = mutator.get_root(r_arr);
                unsafe { array_push(mutator, cur_arr, elem) };
            }
            let out = mutator.get_root(r_arr);
            mutator.pop_roots_to(mark);
            out
        }
        serde_json::Value::Object(entries) => {
            let mark = mutator.root_mark();
            let map = mutator.alloc_map(entries.len(), ptr::null(), ptr::null());
            let r_map = mutator.push_root(map);
            for (k, v) in entries {
                let key = mutator.alloc_string(k);
                let r_key = mutator.push_root(key);
                let val = json_node_to_dynamic_value(mutator, v);
                let cur_map = mutator.get_root(r_map);
                let cur_key = mutator.get_root(r_key);
                unsafe { map_set(mutator, cur_map, cur_key, val) };
                mutator.pop_roots_to(r_map + 1);
            }
            let out = mutator.get_root(r_map);
            mutator.pop_roots_to(mark);
            out
        }
    }
}

/// Serializes a BAML [`Value`] into a JSON string, invoking custom
/// `ClassObject::to_json_fn` hooks when present.
pub unsafe fn stringify_json_value(
    mutator: &mut Mutator,
    val: Value,
    ty: *const TypeObject,
) -> Result<String, String> {
    let node = unsafe { value_to_serde_json(mutator, val, ty)? };
    serde_json::to_string(&node).map_err(|e| format!("JSON serialization error: {e}"))
}

/// Serializes a BAML [`Value`] structurally into a JSON string, bypassing only
/// the top-level custom `ClassObject::to_json_fn` hook on `val` (used by
/// `baml._to_json_default` so custom `ToJson` hooks can delegate without
/// infinite recursion while still honoring nested custom hooks).
pub unsafe fn stringify_json_value_structural(
    mutator: &mut Mutator,
    val: Value,
    ty: *const TypeObject,
) -> Result<String, String> {
    let node = unsafe { value_to_serde_json_depth(mutator, val, ty, 0, true)? };
    serde_json::to_string(&node).map_err(|e| format!("JSON serialization error: {e}"))
}

/// Converts a BAML [`Value`] into a [`serde_json::Value`], guarded against cycles.
pub unsafe fn value_to_serde_json(
    mutator: &mut Mutator,
    val: Value,
    ty: *const TypeObject,
) -> Result<serde_json::Value, String> {
    unsafe { value_to_serde_json_depth(mutator, val, ty, 0, false) }
}

unsafe fn unwrap_optional_type(mut ty: *const TypeObject) -> *const TypeObject {
    while !ty.is_null() && unsafe { (*ty).kind } == TypeKind::Optional {
        if unsafe { (*ty).args_len > 0 && !(*ty).args_ptr.is_null() } {
            ty = unsafe { *(*ty).args_ptr };
        } else {
            return ptr::null();
        }
    }
    ty
}

unsafe fn value_to_serde_json_depth(
    mutator: &mut Mutator,
    val: Value,
    ty: *const TypeObject,
    depth: usize,
    skip_top_custom_hook: bool,
) -> Result<serde_json::Value, String> {
    if depth >= MAX_RECURSION_DEPTH {
        return Err("cycle or maximum JSON serialization depth exceeded".to_string());
    }
    let eff_ty = unsafe { unwrap_optional_type(ty) };

    match val.type_id() {
        tag::NULL => Ok(serde_json::Value::Null),
        tag::BOOL => Ok(serde_json::Value::Bool(val.payload.0 != 0)),
        tag::INT => {
            #[allow(clippy::cast_possible_wrap)]
            let i = val.payload.0 as i64;
            Ok(serde_json::Value::Number(i.into()))
        }
        tag::FLOAT => {
            let f = f64::from_bits(val.payload.0 as u64);
            serde_json::Number::from_f64(f)
                .map(serde_json::Value::Number)
                .ok_or_else(|| format!("cannot serialize non-finite float `{f}` to JSON"))
        }
        tag::STRING | tag::STRING_SLICE => {
            let s = unsafe { read_str(val).unwrap_or("") };
            Ok(serde_json::Value::String(s.to_string()))
        }
        tag::ENUM_VARIANT => {
            let ev = val.as_ptr_unchecked().cast::<EnumVariantObject>();
            let jname = unsafe { raw_str((*ev).json_name_ptr, (*ev).json_name_len) };
            let name = unsafe { raw_str((*ev).name_ptr, (*ev).name_len) };
            let out_name = if jname.is_empty() { name } else { jname };
            Ok(serde_json::Value::String(out_name.to_string()))
        }
        tag::ARRAY => {
            let mark = mutator.root_mark();
            let r_arr = mutator.push_root(val);
            let elem_ty = if !eff_ty.is_null()
                && unsafe {
                    (*eff_ty).kind == TypeKind::Array
                        && (*eff_ty).args_len > 0
                        && !(*eff_ty).args_ptr.is_null()
                } {
                unsafe { *(*eff_ty).args_ptr }
            } else {
                ptr::null()
            };

            let mut out = Vec::new();
            let mut i = 0usize;
            loop {
                let cur_arr = mutator
                    .get_root(r_arr)
                    .as_ptr_unchecked()
                    .cast::<ArrayObject>();
                let cur_len = unsafe { (*cur_arr).len };
                let storage = unsafe { (*cur_arr).storage };
                if i >= cur_len || storage.is_null() {
                    break;
                }
                let elem = unsafe {
                    atomic_load_value_relaxed(ArrayStorageObject::data_ptr(storage).add(i))
                };
                match unsafe { value_to_serde_json_depth(mutator, elem, elem_ty, depth + 1, false) }
                {
                    Ok(v) => out.push(v),
                    Err(e) => {
                        mutator.pop_roots_to(mark);
                        return Err(e);
                    }
                }
                i += 1;
            }
            mutator.pop_roots_to(mark);
            Ok(serde_json::Value::Array(out))
        }
        tag::TUPLE => {
            let mark = mutator.root_mark();
            let r_tup = mutator.push_root(val);
            let tup = val.as_ptr_unchecked().cast::<TupleObject>();
            let len = unsafe { (*tup).len };
            let mut out = Vec::with_capacity(len);
            for i in 0..len {
                let cur_tup = mutator
                    .get_root(r_tup)
                    .as_ptr_unchecked()
                    .cast::<TupleObject>();
                let elem =
                    unsafe { atomic_load_value_relaxed(TupleObject::slots_ptr(cur_tup).add(i)) };
                let elem_ty = if !eff_ty.is_null()
                    && unsafe {
                        (*eff_ty).kind == TypeKind::Tuple
                            && i < (*eff_ty).args_len
                            && !(*eff_ty).args_ptr.is_null()
                    } {
                    unsafe { *(*eff_ty).args_ptr.add(i) }
                } else {
                    ptr::null()
                };
                match unsafe { value_to_serde_json_depth(mutator, elem, elem_ty, depth + 1, false) }
                {
                    Ok(v) => out.push(v),
                    Err(e) => {
                        mutator.pop_roots_to(mark);
                        return Err(e);
                    }
                }
            }
            mutator.pop_roots_to(mark);
            Ok(serde_json::Value::Array(out))
        }
        tag::MAP => {
            let mark = mutator.root_mark();
            let r_map = mutator.push_root(val);
            let val_ty = if !eff_ty.is_null()
                && unsafe {
                    (*eff_ty).kind == TypeKind::Map
                        && (*eff_ty).args_len >= 2
                        && !(*eff_ty).args_ptr.is_null()
                } {
                unsafe { *(*eff_ty).args_ptr.add(1) }
            } else {
                ptr::null()
            };

            let mut out = serde_json::Map::new();
            let mut i = 0usize;
            loop {
                let cur_map = mutator
                    .get_root(r_map)
                    .as_ptr_unchecked()
                    .cast::<MapObject>();
                let cur_used = unsafe { (*cur_map).used };
                let entries = unsafe { (*cur_map).entries };
                if i >= cur_used || entries.is_null() {
                    break;
                }
                let entry_ptr = unsafe { MapEntriesObject::entries_ptr(entries).add(i) };
                if unsafe { (*entry_ptr).occupied } == 0 {
                    i += 1;
                    continue;
                }
                let entry_key = unsafe { atomic_load_value_relaxed(&raw const (*entry_ptr).key) };
                let k_str = if entry_key.type_id() == tag::ENUM_VARIANT {
                    let ev = entry_key.as_ptr_unchecked().cast::<EnumVariantObject>();
                    let jname = unsafe { raw_str((*ev).json_name_ptr, (*ev).json_name_len) };
                    let name = unsafe { raw_str((*ev).name_ptr, (*ev).name_len) };
                    (if jname.is_empty() { name } else { jname }).to_string()
                } else {
                    let Some(s) = (unsafe { format_value_to_string(mutator, entry_key) }) else {
                        let _ = mutator.take_exception();
                        mutator.pop_roots_to(mark);
                        return Err("map key formatting threw an exception".to_string());
                    };
                    s
                };
                // Reload and re-check bounds after possible GC / mutation.
                let cur_map = mutator
                    .get_root(r_map)
                    .as_ptr_unchecked()
                    .cast::<MapObject>();
                let cur_used = unsafe { (*cur_map).used };
                let entries = unsafe { (*cur_map).entries };
                if i >= cur_used || entries.is_null() {
                    break;
                }
                let entry_ptr = unsafe { MapEntriesObject::entries_ptr(entries).add(i) };
                if unsafe { (*entry_ptr).occupied } == 0 {
                    i += 1;
                    continue;
                }
                let entry_val = unsafe { atomic_load_value_relaxed(&raw const (*entry_ptr).val) };
                match unsafe {
                    value_to_serde_json_depth(mutator, entry_val, val_ty, depth + 1, false)
                } {
                    Ok(v) => {
                        out.insert(k_str, v);
                    }
                    Err(e) => {
                        mutator.pop_roots_to(mark);
                        return Err(e);
                    }
                }
                i += 1;
            }
            mutator.pop_roots_to(mark);
            Ok(serde_json::Value::Object(out))
        }
        tag::INSTANCE => {
            let mark = mutator.root_mark();
            let r_inst = mutator.push_root(val);
            let inst = val.as_ptr_unchecked().cast::<InstanceObject>();
            let class = unsafe { (*inst).class };

            // Custom `implements baml.ToJson` hook takes precedence unless bypassed
            // by a top-level structural-default delegation.
            if !skip_top_custom_hook && let Some(to_json_fn) = unsafe { (*class).to_json_fn } {
                let (ih, ip) = mutator.get_root(r_inst).to_parts();
                let mut out = Value::NULL;
                let m_ptr = ptr::from_mut(mutator).cast::<c_void>();
                unsafe { to_json_fn(m_ptr, ih, ip, &raw mut out) };
                if let Some((exc, _ctx)) = mutator.take_exception() {
                    let msg = format_exception_clearing(mutator, exc, "to_json threw an exception");
                    mutator.pop_roots_to(mark);
                    return Err(msg);
                }
                let res = unsafe {
                    value_to_serde_json_depth(mutator, out, ptr::null(), depth + 1, false)
                };
                mutator.pop_roots_to(mark);
                return res;
            }

            let generic_count = unsafe { (*class).generic_count as usize };
            let field_count = unsafe { (*class).field_count as usize };
            let fields_ptr = unsafe { (*class).fields_ptr };
            let omit_nulls = unsafe { (*class).json_omit_nulls != 0 };

            let mut obj = serde_json::Map::new();
            for i in 0..field_count {
                let fd = unsafe { fields_ptr.add(i) };
                let flags = unsafe { (*fd).flags };
                if flags & FIELD_FLAG_SKIP != 0 {
                    continue;
                }
                let cur_inst = mutator
                    .get_root(r_inst)
                    .as_ptr_unchecked()
                    .cast::<InstanceObject>();
                let field_val = unsafe {
                    atomic_load_value_relaxed(
                        InstanceObject::slots_ptr(cur_inst).add(generic_count + i),
                    )
                };
                if (omit_nulls || (flags & FIELD_FLAG_JSON_OMIT_NULL != 0)) && field_val.is_null() {
                    continue;
                }
                let fname = unsafe { raw_str((*fd).name_ptr, (*fd).name_len) };
                let jname = unsafe { raw_str((*fd).json_name_ptr, (*fd).json_name_len) };
                let key = if jname.is_empty() { fname } else { jname };
                let fty = unsafe { (*fd).ty };
                match unsafe {
                    value_to_serde_json_depth(mutator, field_val, fty, depth + 1, false)
                } {
                    Ok(jv) => {
                        obj.insert(key.to_string(), jv);
                    }
                    Err(e) => {
                        mutator.pop_roots_to(mark);
                        return Err(format!("field `{key}`: {e}"));
                    }
                }
            }
            mutator.pop_roots_to(mark);
            Ok(serde_json::Value::Object(obj))
        }
        other => Err(format!("cannot serialize value with tag {other} to JSON")),
    }
}

// ============================================================================
// Cross-Platform C-ABI Entrypoints (`baml.json.parse<T>` / `baml.json.stringify`)
// ============================================================================

/// Parses a BAML string as JSON into `ty`, writing the result to `out`; sets an exception on error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_json_parse(
    mutator: *mut Mutator,
    json_hdr: usize,
    json_pay: usize,
    ty: *const TypeObject,
    out: *mut Value,
) {
    let m = unsafe { &mut *mutator };
    let json_str = Value::from_parts(json_hdr, json_pay);
    let Some(raw) = (unsafe { read_str(json_str) }) else {
        m.throw_message("JsonParseError: expected string input");
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };
    let owned = raw.to_string();
    let res = match unsafe { parse_json_value(m, &owned, ty) } {
        Ok(val) => val,
        Err(err) => {
            m.throw_message(&format!("JsonParseError: {err}"));
            Value::NULL
        }
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Parses a BAML string structurally as JSON into `ty`, bypassing only the
/// top-level custom `from_json_fn` hook on `ty`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_json_parse_structural(
    mutator: *mut Mutator,
    json_hdr: usize,
    json_pay: usize,
    ty: *const TypeObject,
    out: *mut Value,
) {
    let m = unsafe { &mut *mutator };
    let json_str = Value::from_parts(json_hdr, json_pay);
    let Some(raw) = (unsafe { read_str(json_str) }) else {
        m.throw_message("JsonParseError: expected string input");
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };
    let owned = raw.to_string();
    let res = match unsafe { parse_json_value_structural(m, &owned, ty) } {
        Ok(val) => val,
        Err(err) => {
            m.throw_message(&format!("JsonParseError: {err}"));
            Value::NULL
        }
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Serializes a BAML [`Value`] into a JSON `StringObject` written to `out`; sets an exception on error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_json_stringify(
    mutator: *mut Mutator,
    val_hdr: usize,
    val_pay: usize,
    ty: *const TypeObject,
    out: *mut Value,
) {
    let m = unsafe { &mut *mutator };
    let res = match unsafe { stringify_json_value(m, Value::from_parts(val_hdr, val_pay), ty) } {
        Ok(s) => m.alloc_string(&s),
        Err(err) => {
            m.throw_message(&format!("JsonStringifyError: {err}"));
            Value::NULL
        }
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Serializes a BAML [`Value`] structurally into a JSON `StringObject`,
/// bypassing only the top-level custom `to_json_fn` hook on `val`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_json_stringify_structural(
    mutator: *mut Mutator,
    val_hdr: usize,
    val_pay: usize,
    ty: *const TypeObject,
    out: *mut Value,
) {
    let m = unsafe { &mut *mutator };
    let res = match unsafe {
        stringify_json_value_structural(m, Value::from_parts(val_hdr, val_pay), ty)
    } {
        Ok(s) => m.alloc_string(&s),
        Err(err) => {
            m.throw_message(&format!("JsonStringifyError: {err}"));
            Value::NULL
        }
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}
