//! JSON parsing and serialization for BAML runtime values.
//!
//! Supports all BAML value and type kinds, respects `FieldDesc::json_name` and
//! `FIELD_FLAG_*` / `ClassObject::json_omit_nulls`, invokes custom BAML
//! `ClassObject::from_json_fn` / `ClassObject::to_json_fn` hooks inside the
//! live [`OSWorker`] with full GC rooting and cycle guards, and cleans up any
//! secondary exception state on error paths.

use std::{
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicU64, AtomicUsize, Ordering, fence},
};

use bex2_heap::OSWorker;
use bex2_heap_types::{
    layout::{FIELD_FLAG_JSON_OMIT_NULL, FIELD_FLAG_OPTIONAL, FIELD_FLAG_SKIP},
    object::{
        ArrayObject, ArrayStorageObject, ClassObject, EnumVariantObject, FieldDesc, InstanceObject,
        MapEntriesObject, MapObject, TupleObject, TypeKind, TypeObject,
    },
    value::{
        Value, atomic_load_u128_relaxed, atomic_load_value_relaxed, atomic_store_value_pub, tag,
    },
};

use crate::ops::{
    MAX_RECURSION_DEPTH, array_push, format_value_to_string, map_set, raw_str, read_str,
};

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

unsafe fn parse_json_value_typed(
    worker: &mut OSWorker,
    raw: &str,
    ty: *const TypeObject,
    skip_top_custom_hook: bool,
) -> Result<Value, ParseOrDecodeErr> {
    let node: serde_json::Value = serde_json::from_str(raw)
        .map_err(|e| ParseOrDecodeErr::Parse(format!("invalid JSON: {e}")))?;
    unsafe { parse_serde_json_depth(worker, &node, ty, 0, skip_top_custom_hook) }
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
/// custom `from_json_fn` hook on `ty`.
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
    unsafe { parse_serde_json_depth(worker, node, ty, 0, false) }
        .map_err(DecodeErr::into_display_string)
}

unsafe fn parse_serde_json_depth(
    worker: &mut OSWorker,
    node: &serde_json::Value,
    ty: *const TypeObject,
    depth: usize,
    skip_top_custom_hook: bool,
) -> Result<Value, DecodeErr> {
    if depth >= MAX_RECURSION_DEPTH {
        return Err(DecodeErr::new("maximum JSON nesting depth exceeded"));
    }
    if ty.is_null() {
        return Ok(json_node_to_dynamic_value(worker, node));
    }

    let kind = unsafe { (*ty).kind };
    match kind {
        TypeKind::Unknown => Ok(json_node_to_dynamic_value(worker, node)),
        TypeKind::Never => Err(DecodeErr::new("cannot parse value of type `never`")),
        TypeKind::Null => match node {
            serde_json::Value::Null => Ok(Value::NULL),
            _ => Err(DecodeErr::new(format!("expected `null`, got {node}"))),
        },
        TypeKind::Bool => match node {
            serde_json::Value::Bool(b) => Ok(Value::bool(*b)),
            _ => Err(DecodeErr::new(format!("expected `bool`, got {node}"))),
        },
        TypeKind::Int => match node {
            serde_json::Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Ok(Value::int(i))
                } else {
                    Err(DecodeErr::new(format!(
                        "expected 64-bit integer, got {node}"
                    )))
                }
            }
            _ => Err(DecodeErr::new(format!("expected `int`, got {node}"))),
        },
        TypeKind::Float => match node {
            serde_json::Value::Number(n) => {
                if let Some(f) = n.as_f64() {
                    Ok(Value::float(f))
                } else {
                    Err(DecodeErr::new(format!("expected float, got {node}")))
                }
            }
            _ => Err(DecodeErr::new(format!("expected `float`, got {node}"))),
        },
        TypeKind::String => match node {
            serde_json::Value::String(s) => Ok(worker.alloc_string(s)),
            _ => Err(DecodeErr::new(format!("expected `string`, got {node}"))),
        },
        TypeKind::LiteralInt => {
            let expected = unsafe { (*ty).literal_payload };
            #[allow(clippy::cast_possible_wrap)]
            let expected_i64 = expected as i64;
            match node.as_i64() {
                Some(i) if i == expected_i64 => Ok(Value::int(i)),
                _ => Err(DecodeErr::new(format!(
                    "expected literal int `{expected_i64}`, got {node}"
                ))),
            }
        }
        TypeKind::LiteralBool => {
            let expected = unsafe { (*ty).literal_payload } != 0;
            match node.as_bool() {
                Some(b) if b == expected => Ok(Value::bool(b)),
                _ => Err(DecodeErr::new(format!(
                    "expected literal bool `{expected}`, got {node}"
                ))),
            }
        }
        TypeKind::LiteralFloat => {
            let expected = f64::from_bits(unsafe { (*ty).literal_payload } as u64);
            match node.as_f64() {
                Some(f) if f == expected => Ok(Value::float(f)),
                _ => Err(DecodeErr::new(format!(
                    "expected literal float `{expected}`, got {node}"
                ))),
            }
        }
        TypeKind::LiteralString => {
            let lit_ptr = unsafe { (*ty).literal_payload as *const u8 };
            let lit_len = unsafe { (*ty).literal_tag };
            let expected = unsafe { raw_str(lit_ptr, lit_len) };
            match node.as_str() {
                Some(s) if s == expected => Ok(worker.alloc_string(s)),
                _ => Err(DecodeErr::new(format!(
                    "expected literal string \"{expected}\", got {node}"
                ))),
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
            unsafe { parse_serde_json_depth(worker, node, inner, depth + 1, false) }
        }
        TypeKind::Union => {
            let args_len = unsafe { (*ty).args_len };
            let args_ptr = unsafe { (*ty).args_ptr };
            if args_len == 0 || args_ptr.is_null() {
                return Err(DecodeErr::new("empty union type"));
            }
            let mut last_err = String::new();
            for i in 0..args_len {
                let member = unsafe { *args_ptr.add(i) };
                match unsafe { parse_serde_json_depth(worker, node, member, depth + 1, false) } {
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
        TypeKind::Array => {
            let serde_json::Value::Array(items) = node else {
                return Err(DecodeErr::new(format!("expected JSON array, got {node}")));
            };
            let elem_ty = if unsafe { (*ty).args_len > 0 && !(*ty).args_ptr.is_null() } {
                unsafe { *(*ty).args_ptr }
            } else {
                ptr::null()
            };

            let mark = worker.root_mark();
            let arr = worker.alloc_array(items.len(), elem_ty);
            let r_arr = worker.push_root(arr);

            for (i, item) in items.iter().enumerate() {
                let elem = match unsafe {
                    parse_serde_json_depth(worker, item, elem_ty, depth + 1, false)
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
        TypeKind::Map => {
            let serde_json::Value::Object(entries) = node else {
                return Err(DecodeErr::new(format!(
                    "expected JSON object for map, got {node}"
                )));
            };
            let (key_ty, val_ty) = if unsafe { (*ty).args_len >= 2 && !(*ty).args_ptr.is_null() } {
                unsafe { (*(*ty).args_ptr, *(*ty).args_ptr.add(1)) }
            } else {
                (ptr::null(), ptr::null())
            };

            let mark = worker.root_mark();
            let map = worker.alloc_map(entries.len(), key_ty, val_ty);
            let r_map = worker.push_root(map);

            for (k, v) in entries {
                let key_val = match unsafe { parse_json_map_key(worker, k, key_ty) } {
                    Ok(kv) => kv,
                    Err(e) => {
                        worker.pop_roots_to(mark);
                        return Err(DecodeErr::new(e).prepend_key(k));
                    }
                };
                let r_key = worker.push_root(key_val);

                let val_val =
                    match unsafe { parse_serde_json_depth(worker, v, val_ty, depth + 1, false) } {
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
        TypeKind::Tuple => {
            let serde_json::Value::Array(items) = node else {
                return Err(DecodeErr::new(format!(
                    "expected JSON array for tuple, got {node}"
                )));
            };
            let args_len = unsafe { (*ty).args_len };
            let args_ptr = unsafe { (*ty).args_ptr };
            if items.len() != args_len || (args_len > 0 && args_ptr.is_null()) {
                return Err(DecodeErr::new(format!(
                    "tuple length mismatch: expected {args_len}, got {}",
                    items.len()
                )));
            }
            let mark = worker.root_mark();
            for (i, item) in items.iter().enumerate() {
                let elem_ty = unsafe { *args_ptr.add(i) };
                let v = match unsafe {
                    parse_serde_json_depth(worker, item, elem_ty, depth + 1, false)
                } {
                    Ok(v) => v,
                    Err(e) => {
                        worker.pop_roots_to(mark);
                        return Err(e.prepend_index(i));
                    }
                };
                worker.push_root(v);
            }
            let elems: Vec<Value> = (0..args_len).map(|i| worker.get_root(mark + i)).collect();
            let tup = worker.alloc_tuple(&elems);
            worker.pop_roots_to(mark);
            Ok(tup)
        }
        TypeKind::Enum => {
            let serde_json::Value::String(s) = node else {
                return Err(DecodeErr::new(format!(
                    "expected JSON string for enum, got {node}"
                )));
            };
            let class = unsafe { (*ty).class };
            if class.is_null() {
                return Err(DecodeErr::new("enum type has null ClassObject"));
            }
            unsafe { parse_enum_variant_str(class, s) }.map_err(DecodeErr::new)
        }
        TypeKind::Class => {
            let class = unsafe { (*ty).class };
            if class.is_null() {
                return Err(DecodeErr::new("class type has null ClassObject"));
            }

            if !skip_top_custom_hook && let Some(from_json_fn) = unsafe { (*class).from_json_fn } {
                let mark = worker.root_mark();
                let json_val = json_node_to_dynamic_value(worker, node);
                let r_json = worker.push_root(json_val);
                let (jh, jp) = worker.get_root(r_json).to_parts();
                let mut out = Value::NULL;
                let w_ptr = ptr::from_mut(worker).cast::<c_void>();
                unsafe { from_json_fn(w_ptr, jh, jp, &raw mut out) };
                worker.pop_roots_to(mark);

                if let Some((exc, _ctx)) = worker.take_exception() {
                    if let Some(decoded) = unsafe { extract_decode_error_instance(worker, exc) } {
                        return Err(decoded);
                    }
                    let msg =
                        format_exception_clearing(worker, exc, "from_json threw an exception");
                    return Err(DecodeErr::new(msg));
                }
                return Ok(out);
            }

            let serde_json::Value::Object(obj_map) = node else {
                let cname = unsafe { raw_str((*class).name_ptr, (*class).name_len) };
                return Err(DecodeErr::new(format!(
                    "expected JSON object for class `{cname}`, got {node}"
                )));
            };

            let field_count = unsafe { (*class).field_count as usize };
            let generic_count = unsafe { (*class).generic_count as usize };
            let fields_ptr = unsafe { (*class).fields_ptr };
            if field_count > 0 && fields_ptr.is_null() {
                let cname = unsafe { raw_str((*class).name_ptr, (*class).name_len) };
                return Err(DecodeErr::new(format!(
                    "cannot decode JSON into native class `{cname}`"
                )));
            }

            let mark = worker.root_mark();
            let inst = unsafe { worker.alloc_instance(class) };
            let r_inst = worker.push_root(inst);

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
                        parse_serde_json_depth(worker, field_node, field_ty, depth + 1, false)
                    } {
                        Ok(v) => v,
                        Err(e) => {
                            worker.pop_roots_to(mark);
                            return Err(e.prepend_field(lookup_name));
                        }
                    }
                } else if flags & FIELD_FLAG_OPTIONAL != 0 || unsafe { type_accepts_null(field_ty) }
                {
                    Value::NULL
                } else {
                    let cname = unsafe { raw_str((*class).name_ptr, (*class).name_len) };
                    worker.pop_roots_to(mark);
                    return Err(DecodeErr::new(format!(
                        "missing required field `{lookup_name}` on class `{cname}`"
                    ))
                    .prepend_field(lookup_name));
                };

                let cur_inst = worker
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

            let out = worker.get_root(r_inst);
            worker.pop_roots_to(mark);
            Ok(out)
        }
        other => Err(DecodeErr::new(format!(
            "cannot parse JSON into type kind `{other:?}`"
        ))),
    }
}

unsafe fn parse_json_map_key(
    worker: &mut OSWorker,
    key: &str,
    key_ty: *const TypeObject,
) -> Result<Value, String> {
    if key_ty.is_null() {
        return Ok(worker.alloc_string(key));
    }
    match unsafe { (*key_ty).kind } {
        TypeKind::String | TypeKind::Unknown => Ok(worker.alloc_string(key)),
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
                Ok(worker.alloc_string(key))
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
                match unsafe { parse_json_map_key(worker, key, member) } {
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
    if exc.type_id() != tag::INSTANCE || exc.as_ptr_unchecked().is_null() {
        return None;
    }
    let decode_cls = worker.runtime.json_decode_error_class();
    if decode_cls.is_null() {
        return None;
    }
    let inst = exc.as_ptr_unchecked().cast::<InstanceObject>();
    let cls = unsafe { (*inst).class };
    if cls != decode_cls || unsafe { (*cls).field_count } < 2 {
        return None;
    }
    let generic_count = unsafe { (*cls).generic_count as usize };
    let slots = unsafe { InstanceObject::slots_ptr(inst).add(generic_count) };
    let msg_val = unsafe { atomic_load_value_relaxed(slots) };
    let path_val = unsafe { atomic_load_value_relaxed(slots.add(1)) };
    let message = unsafe { read_str(msg_val) }?.to_string();
    let path = unsafe { read_str(path_val) }.unwrap_or("").to_string();
    Some(DecodeErr { message, path })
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

/// Converts a `serde_json::Value` into a dynamic BAML `json` [`Value`].
pub fn json_node_to_dynamic_value(worker: &mut OSWorker, node: &serde_json::Value) -> Value {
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
        serde_json::Value::String(s) => worker.alloc_string(s),
        serde_json::Value::Array(items) => {
            let mark = worker.root_mark();
            let arr = worker.alloc_array(items.len(), ptr::null());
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
            let map = worker.alloc_map(entries.len(), ptr::null(), ptr::null());
            let r_map = worker.push_root(map);
            for (k, v) in entries {
                let key = worker.alloc_string(k);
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
    let node = unsafe { value_to_serde_json_depth(worker, val, ty, 0, skip_top_custom_hook)? };
    serde_json::to_string(&node)
        .map_err(|e| SerializeErr::new("unserializable", format!("JSON serialization error: {e}")))
}

/// Serializes a BAML [`Value`] into a JSON string, invoking custom
/// `ClassObject::to_json_fn` hooks when present.
pub unsafe fn stringify_json_value(
    worker: &mut OSWorker,
    val: Value,
    ty: *const TypeObject,
) -> Result<String, String> {
    unsafe { stringify_json_value_typed(worker, val, ty, false) }
        .map_err(SerializeErr::into_display_string)
}

/// Serializes a BAML [`Value`] structurally into a JSON string, bypassing only
/// the top-level custom `ClassObject::to_json_fn` hook on `val`.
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
    unsafe { value_to_serde_json_depth(worker, val, ty, 0, false) }
        .map_err(SerializeErr::into_display_string)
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
    worker: &mut OSWorker,
    val: Value,
    ty: *const TypeObject,
    depth: usize,
    skip_top_custom_hook: bool,
) -> Result<serde_json::Value, SerializeErr> {
    if depth >= MAX_RECURSION_DEPTH {
        return Err(SerializeErr::new(
            "cycle",
            "cycle or maximum JSON serialization depth exceeded",
        ));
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
                .ok_or_else(|| {
                    SerializeErr::new(
                        "non_finite",
                        format!("cannot serialize non-finite float `{f}` to JSON"),
                    )
                })
        }
        tag::STRING | tag::STRING_SLICE | tag::EXTERNAL_STRING => {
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
            let mark = worker.root_mark();
            let r_arr = worker.push_root(val);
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
                let cur_arr = worker
                    .get_root(r_arr)
                    .as_ptr_unchecked()
                    .cast::<ArrayObject>();
                let (cur_len, storage_addr) =
                    unsafe { atomic_load_u128_relaxed((&raw const (*cur_arr).len).cast::<u128>()) };
                fence(Ordering::Acquire);
                let storage = storage_addr as *mut ArrayStorageObject;
                if i >= cur_len || storage.is_null() {
                    break;
                }
                let elem = unsafe {
                    atomic_load_value_relaxed(ArrayStorageObject::data_ptr(storage).add(i))
                };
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
        tag::TUPLE => {
            let mark = worker.root_mark();
            let r_tup = worker.push_root(val);
            let tup = val.as_ptr_unchecked().cast::<TupleObject>();
            let len = unsafe { (*tup).len };
            let mut out = Vec::with_capacity(len);
            for i in 0..len {
                let cur_tup = worker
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
        tag::MAP => {
            let mark = worker.root_mark();
            let r_map = worker.push_root(val);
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
            let cur_map = worker
                .get_root(r_map)
                .as_ptr_unchecked()
                .cast::<MapObject>();
            let entries_addr = unsafe {
                (&*(&raw const (*cur_map).entries).cast::<AtomicUsize>()).load(Ordering::Acquire)
            };
            let used = unsafe {
                (&*(&raw const (*cur_map).used).cast::<AtomicUsize>()).load(Ordering::Acquire)
            };
            if entries_addr != 0 && used > 0 {
                let entries_obj = entries_addr as *mut MapEntriesObject;
                let limit = used.min(unsafe { (*entries_obj).cap });
                let r_entries =
                    worker.push_root(Value::ptr(tag::MAP_ENTRIES, entries_obj.cast::<u8>()));
                for i in 0..limit {
                    let cur_entries = worker
                        .get_root(r_entries)
                        .as_ptr_unchecked()
                        .cast::<MapEntriesObject>();
                    let entry_ptr = unsafe { MapEntriesObject::entries_ptr(cur_entries).add(i) };
                    let occupied = unsafe {
                        (&*(&raw const (*entry_ptr).occupied).cast::<AtomicU64>())
                            .load(Ordering::Acquire)
                    };
                    if occupied == 0 {
                        continue;
                    }
                    let entry_key =
                        unsafe { atomic_load_value_relaxed(&raw const (*entry_ptr).key) };
                    let entry_val =
                        unsafe { atomic_load_value_relaxed(&raw const (*entry_ptr).val) };
                    let r_val = worker.push_root(entry_val);
                    let k_str = if entry_key.type_id() == tag::ENUM_VARIANT {
                        let ev = entry_key.as_ptr_unchecked().cast::<EnumVariantObject>();
                        let jname = unsafe { raw_str((*ev).json_name_ptr, (*ev).json_name_len) };
                        let name = unsafe { raw_str((*ev).name_ptr, (*ev).name_len) };
                        (if jname.is_empty() { name } else { jname }).to_string()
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
        tag::INSTANCE => {
            let mark = worker.root_mark();
            let r_inst = worker.push_root(val);
            let inst = val.as_ptr_unchecked().cast::<InstanceObject>();
            let class = unsafe { (*inst).class };

            if !skip_top_custom_hook && let Some(to_json_fn) = unsafe { (*class).to_json_fn } {
                let (ih, ip) = worker.get_root(r_inst).to_parts();
                let mut out = Value::NULL;
                let w_ptr = ptr::from_mut(worker).cast::<c_void>();
                unsafe { to_json_fn(w_ptr, ih, ip, &raw mut out) };
                if let Some((exc, _ctx)) = worker.take_exception() {
                    let msg = format_exception_clearing(worker, exc, "to_json threw an exception");
                    worker.pop_roots_to(mark);
                    return Err(SerializeErr::new("unserializable", msg));
                }
                let res = unsafe {
                    value_to_serde_json_depth(worker, out, ptr::null(), depth + 1, false)
                };
                worker.pop_roots_to(mark);
                return res;
            }

            let generic_count = unsafe { (*class).generic_count as usize };
            let field_count = unsafe { (*class).field_count as usize };
            let fields_ptr = unsafe { (*class).fields_ptr };
            if field_count > 0 && fields_ptr.is_null() {
                let cname = unsafe { raw_str((*class).name_ptr, (*class).name_len) };
                worker.pop_roots_to(mark);
                return Err(SerializeErr::new(
                    "unserializable",
                    format!("cannot serialize native class `{cname}` to JSON"),
                ));
            }
            let omit_nulls = unsafe { (*class).json_omit_nulls != 0 };

            let mut obj = serde_json::Map::new();
            for i in 0..field_count {
                let fd = unsafe { fields_ptr.add(i) };
                let flags = unsafe { (*fd).flags };
                if flags & FIELD_FLAG_SKIP != 0 {
                    continue;
                }
                let cur_inst = worker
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
        tag::BYTES => Err(SerializeErr::new(
            "uint8array",
            "cannot serialize `uint8array` to JSON",
        )),
        tag::CLOSURE
        | tag::BOUND_METHOD
        | tag::RAW_FUNCTION
        | tag::REALIZED_FUNCTION
        | tag::HOST_CLOSURE => Err(SerializeErr::new(
            "function",
            "cannot serialize function to JSON",
        )),
        tag::FUTURE => Err(SerializeErr::new(
            "future",
            "cannot serialize `future` to JSON",
        )),
        other => Err(SerializeErr::new(
            "unserializable",
            format!("cannot serialize value with tag {other} to JSON"),
        )),
    }
}

// ============================================================================
// Typed JSON Error Class Registration & Construction
// ============================================================================

/// Registers the static `.rodata` [`ClassObject`] pointers for
/// `baml.json.{ParseError, DecodeError, SerializationError}` during `baml_program_init`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_register_json_error_classes(
    worker: *mut OSWorker,
    parse_cls: *const ClassObject,
    decode_cls: *const ClassObject,
    ser_cls: *const ClassObject,
) {
    if !worker.is_null() {
        unsafe {
            (*worker)
                .runtime
                .set_json_error_classes(parse_cls, decode_cls, ser_cls);
        }
    }
}

unsafe fn throw_json_parse_error(w: &mut OSWorker, message: &str) {
    let cls = w.runtime.json_parse_error_class();
    if cls.is_null() || unsafe { (*cls).field_count } < 1 {
        w.throw_message(&format!("JsonParseError: {message}"));
        return;
    }
    let mark = w.root_mark();
    let inst = unsafe { w.alloc_instance(cls) };
    let r_inst = w.push_root(inst);
    let msg_val = w.alloc_string(message);
    let live_inst = w.get_root(r_inst);
    let obj = live_inst.as_ptr_unchecked().cast::<InstanceObject>();
    let generic_count = unsafe { (*cls).generic_count as usize };
    unsafe {
        atomic_store_value_pub(InstanceObject::slots_ptr(obj).add(generic_count), msg_val);
    }
    w.set_exception(live_inst);
    w.pop_roots_to(mark);
}

unsafe fn throw_json_decode_error(w: &mut OSWorker, err: DecodeErr) {
    let cls = w.runtime.json_decode_error_class();
    if cls.is_null() || unsafe { (*cls).field_count } < 2 {
        w.throw_message(&format!("JsonParseError: {}", err.into_display_string()));
        return;
    }
    let mark = w.root_mark();
    let inst = unsafe { w.alloc_instance(cls) };
    let r_inst = w.push_root(inst);
    let msg_val = w.alloc_string(&err.message);
    let r_msg = w.push_root(msg_val);
    let path_val = w.alloc_string(&err.path);
    let live_inst = w.get_root(r_inst);
    let live_msg = w.get_root(r_msg);
    let obj = live_inst.as_ptr_unchecked().cast::<InstanceObject>();
    let generic_count = unsafe { (*cls).generic_count as usize };
    unsafe {
        let slots = InstanceObject::slots_ptr(obj).add(generic_count);
        atomic_store_value_pub(slots, live_msg);
        atomic_store_value_pub(slots.add(1), path_val);
    }
    w.set_exception(live_inst);
    w.pop_roots_to(mark);
}

unsafe fn throw_json_serialization_error(w: &mut OSWorker, err: SerializeErr) {
    let cls = w.runtime.json_serialization_error_class();
    if cls.is_null() || unsafe { (*cls).field_count } < 3 {
        w.throw_message(&format!(
            "JsonStringifyError: {}",
            err.into_display_string()
        ));
        return;
    }
    let mark = w.root_mark();
    let inst = unsafe { w.alloc_instance(cls) };
    let r_inst = w.push_root(inst);
    let msg_val = w.alloc_string(&err.message);
    let r_msg = w.push_root(msg_val);
    let path_val = w.alloc_string(&err.path);
    let r_path = w.push_root(path_val);
    let reason_val = w.alloc_string(err.reason);
    let live_inst = w.get_root(r_inst);
    let live_msg = w.get_root(r_msg);
    let live_path = w.get_root(r_path);
    let obj = live_inst.as_ptr_unchecked().cast::<InstanceObject>();
    let generic_count = unsafe { (*cls).generic_count as usize };
    unsafe {
        let slots = InstanceObject::slots_ptr(obj).add(generic_count);
        atomic_store_value_pub(slots, live_msg);
        atomic_store_value_pub(slots.add(1), live_path);
        atomic_store_value_pub(slots.add(2), reason_val);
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
    let json_str = Value::from_parts(json_hdr, json_pay);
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
/// top-level custom `from_json_fn` hook on `ty`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_json_parse_structural(
    worker: *mut OSWorker,
    json_hdr: usize,
    json_pay: usize,
    ty: *const TypeObject,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let json_str = Value::from_parts(json_hdr, json_pay);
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
        stringify_json_value_typed(w, Value::from_parts(val_hdr, val_pay), ty, false)
    } {
        Ok(s) => w.alloc_string(&s),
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
/// the top-level custom `to_json_fn` hook on `val`.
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
        stringify_json_value_typed(w, Value::from_parts(val_hdr, val_pay), ty, true)
    } {
        Ok(s) => w.alloc_string(&s),
        Err(err) => {
            unsafe { throw_json_serialization_error(w, err) };
            Value::NULL
        }
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}
