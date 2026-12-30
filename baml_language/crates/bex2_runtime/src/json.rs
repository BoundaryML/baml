//! JSON parsing, decoding, and serialization for BAML runtime values.
//!
//! Uses a single intermediate `JsonNode` representation across `json.decode`,
//! `json.to`, `json.from`, `json.stringify`, `to_json_default`, and
//! `from_json_structural_default` (zero stringify→reparse round-trips, preserves
//! `NaN`/`±Infinity` for in-memory `json` values per `NB-24`, insertion-ordered
//! objects, typed `json[]`/`map<string, json>` containers per `NB-41`).

use std::{collections::HashSet, ptr::NonNull};

use baml_type::{
    HeadDisplay, Literal, RealizedTy, RuntimeTy, TyTemplate,
    json_inhabit::{
        JsonClass, JsonDefs, JsonField, JsonInhabitance, JsonNaming, JsonStatus, JsonVariant,
    },
    json_tags::{TagTree, Untagged, tag_tree},
};
use bex2_abi::{
    OSWorker, RtError, TAG_OBJ_TYPE, WellKnownClass, array_storage_data_ptr, enum_variant_to_value,
    instance_slots_ptr, tuple_data_ptr, value_as_raw_ptr, value_layout,
};
use bex2_heap_types::{
    ArrayObject, ClassField, ClassKind, ClassObject, EnumObject, EnumVariantObject, InstanceObject,
    MapObject, Object, ObjectLayout, ThinPtr, TupleObject, TypeAliasObject, TypeHead, TypeObject,
    Value,
};
use num_bigint::BigInt;

use crate::{
    ops::{
        HookKind, MAX_RECURSION_DEPTH, alloc_num_bigint, array_push, bigint_to_num,
        has_custom_structural_hook, instance_class_ref, map_set, read_str,
        resolve_custom_enum_from_json_hook, resolve_custom_from_json_hook,
        sentinel_type_ptr_for_realized, snapshot_array_len_and_storage,
        snapshot_map_entries_rooted, substitute_template_ty, unwrap_cells,
    },
    reflect::type_context::{RuntimeTypeContext, as_class_ptr, as_enum_ptr, as_type_alias_ref},
    static_materialize::MaterializedProgram,
};

const MAX_INDENT: usize = 10;
const MAX_ALIAS_STEPS: usize = 64;

pub(crate) const CYCLIC_JSON_MSG: &str = "cyclic json value: the document contains itself";
pub(crate) const MAX_NESTING_MSG: &str = "value nests more than 128 levels deep";

/// Canonical `SerializationError` for non-finite floats (`NaN`, `inf`, `-inf`).
pub(crate) fn non_finite_float_err(f: f64) -> SerializeErr {
    let label = if f.is_nan() {
        "NaN"
    } else if f.is_sign_positive() {
        "inf"
    } else {
        "-inf"
    };
    SerializeErr::new(
        "non_finite",
        format!("{label} has no JSON form: a JSON number is finite"),
    )
}

/// Options controlling JSON serialization (`json.stringify`, `json.from`, `to_json_default`).
#[derive(Clone, Copy, Default)]
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct JsonWriteOpts {
    pub(crate) aliased: bool,
    pub(crate) omit_nulls: bool,
    pub(crate) skip_top_custom_hook: bool,
    pub(crate) reject_non_finite: bool,
}

/// Options controlling JSON decoding (`json.decode`, `json.to`, `from_json_structural_default`).
#[derive(Clone, Copy, Default)]
pub(crate) struct JsonReadOpts {
    pub(crate) aliased: bool,
    pub(crate) skip_top_custom_hook: bool,
    /// When `true`, decode strictly structurally without invoking custom `FromJson` hooks
    /// (used for structural union member selection).
    pub(crate) structural_only: bool,
}

/// Unified borrowed type view spanning both realized `TypeObject::ty`
/// (`RealizedTy<TypeHead>`) and class-field `ClassField::ty` (`TyTemplate<TypeHead>`).
#[derive(Clone, Copy)]
pub(crate) enum JsonTy<'a> {
    Realized(&'a RealizedTy<TypeHead>),
    Template(&'a TyTemplate<TypeHead>),
    Dynamic,
}

/// Relocation-safe O(1) active container cycle tracker backed by `OSWorker`
/// root slots. Rebuilds its address set automatically whenever `Heap::gc_epoch`
/// advances across a safepoint.
pub(crate) struct RootedActiveSet {
    roots: Vec<usize>,
    addrs: HashSet<usize>,
    gc_epoch: u64,
}

impl RootedActiveSet {
    pub(crate) fn new(w: &OSWorker, initial_roots: &[usize]) -> Self {
        let mut addrs = HashSet::with_capacity(initial_roots.len());
        for &r in initial_roots {
            addrs.insert(value_as_raw_ptr(w.get_root(r)) as usize);
        }
        Self {
            roots: initial_roots.to_vec(),
            addrs,
            gc_epoch: w.heap().gc_epoch(),
        }
    }

    #[inline]
    fn sync(&mut self, w: &OSWorker) {
        let cur = w.heap().gc_epoch();
        if cur != self.gc_epoch {
            self.addrs.clear();
            for &r in &self.roots {
                self.addrs.insert(value_as_raw_ptr(w.get_root(r)) as usize);
            }
            self.gc_epoch = cur;
        }
    }

    pub(crate) fn push(&mut self, w: &OSWorker, r_container: usize) -> bool {
        self.sync(w);
        let addr = value_as_raw_ptr(w.get_root(r_container)) as usize;
        if !self.addrs.insert(addr) {
            return false;
        }
        self.roots.push(r_container);
        true
    }

    pub(crate) fn pop(&mut self, w: &OSWorker) {
        self.sync(w);
        if let Some(r) = self.roots.pop() {
            let addr = value_as_raw_ptr(w.get_root(r)) as usize;
            self.addrs.remove(&addr);
        }
    }
}

/// Single intermediate JSON tree shared by decode, encode, `json.from`, and `json.to`.
///
/// Allows non-finite `f64` (`NaN`/`±Infinity`) for in-memory `json` values (`NB-24`)
/// and preserves insertion order for objects.
#[derive(Debug)]
pub(crate) enum JsonNode {
    Null,
    Bool(bool),
    Int(i64),
    BigInt(BigInt),
    Float(f64),
    String(String),
    Array(Vec<JsonNode>),
    Object(Vec<(String, JsonNode)>),
}

impl Clone for JsonNode {
    fn clone(&self) -> Self {
        enum CloneFrame<'a> {
            Array {
                items: &'a [JsonNode],
                idx: usize,
                out: Vec<JsonNode>,
            },
            Object {
                entries: &'a [(String, JsonNode)],
                idx: usize,
                out: Vec<(String, JsonNode)>,
            },
        }

        let mut frames: Vec<CloneFrame<'_>> = Vec::new();
        let mut cur_src: Option<&JsonNode> = Some(self);
        let mut cur_out: Option<JsonNode> = None;

        loop {
            if let Some(src) = cur_src.take() {
                match src {
                    Self::Null => cur_out = Some(Self::Null),
                    Self::Bool(b) => cur_out = Some(Self::Bool(*b)),
                    Self::Int(i) => cur_out = Some(Self::Int(*i)),
                    Self::BigInt(bi) => cur_out = Some(Self::BigInt(bi.clone())),
                    Self::Float(f) => cur_out = Some(Self::Float(*f)),
                    Self::String(s) => cur_out = Some(Self::String(s.clone())),
                    Self::Array(items) => {
                        frames.push(CloneFrame::Array {
                            items,
                            idx: 0,
                            out: Vec::with_capacity(items.len()),
                        });
                    }
                    Self::Object(entries) => {
                        frames.push(CloneFrame::Object {
                            entries,
                            idx: 0,
                            out: Vec::with_capacity(entries.len()),
                        });
                    }
                }
            }

            if let Some(node) = cur_out.take() {
                match frames.last_mut() {
                    None => return node,
                    Some(CloneFrame::Array { out, .. }) => out.push(node),
                    Some(CloneFrame::Object {
                        entries, idx, out, ..
                    }) => {
                        let key = entries[idx.saturating_sub(1)].0.clone();
                        out.push((key, node));
                    }
                }
            }

            let Some(top) = frames.last_mut() else {
                unreachable!("root clone returned above");
            };
            match top {
                CloneFrame::Array { items, idx, out } => {
                    if *idx < items.len() {
                        let next = &items[*idx];
                        *idx += 1;
                        cur_src = Some(next);
                    } else {
                        let completed = Self::Array(std::mem::take(out));
                        frames.pop();
                        cur_out = Some(completed);
                    }
                }
                CloneFrame::Object { entries, idx, out } => {
                    if *idx < entries.len() {
                        let next = &entries[*idx].1;
                        *idx += 1;
                        cur_src = Some(next);
                    } else {
                        let completed = Self::Object(std::mem::take(out));
                        frames.pop();
                        cur_out = Some(completed);
                    }
                }
            }
        }
    }
}

impl Drop for JsonNode {
    fn drop(&mut self) {
        let mut stack: Vec<JsonNode> = Vec::new();
        match self {
            Self::Array(items) => stack.append(items),
            Self::Object(entries) => {
                for (_, v) in entries.drain(..) {
                    stack.push(v);
                }
            }
            _ => return,
        }
        while let Some(mut node) = stack.pop() {
            match &mut node {
                Self::Array(items) => stack.append(items),
                Self::Object(entries) => {
                    for (_, v) in entries.drain(..) {
                        stack.push(v);
                    }
                }
                _ => {}
            }
        }
    }
}

impl JsonNode {
    pub(crate) fn into_array(mut self) -> Option<Vec<Self>> {
        match &mut self {
            Self::Array(items) => Some(std::mem::take(items)),
            _ => None,
        }
    }

    pub(crate) fn into_object(mut self) -> Option<Vec<(String, Self)>> {
        match &mut self {
            Self::Object(entries) => Some(std::mem::take(entries)),
            _ => None,
        }
    }

    /// Converts a parsed [`serde_json::Value`] into a [`JsonNode`], keeping exact
    /// `Int` vs `BigInt` vs `Float` classification without precision loss and
    /// rejecting overflowing integers or non-finite floats with an error.
    pub(crate) fn from_serde(val: serde_json::Value) -> Result<Self, String> {
        match val {
            serde_json::Value::Null => Ok(Self::Null),
            serde_json::Value::Bool(b) => Ok(Self::Bool(b)),
            serde_json::Value::Number(n) => {
                let raw = n.as_str();
                if !raw.contains('.') && !raw.contains('e') && !raw.contains('E') {
                    if let Some(i) = n.as_i64() {
                        return Ok(Self::Int(i));
                    }
                    if let Some(bi) = parse_decimal_bigint(raw) {
                        return Ok(Self::BigInt(bi));
                    }
                    return Err(format!("JSON integer `{raw}` exceeds bigint limit"));
                }
                n.as_f64()
                    .filter(|f| f.is_finite())
                    .map(Self::Float)
                    .ok_or_else(|| format!("JSON number `{raw}` overflows float"))
            }
            serde_json::Value::String(s) => Ok(Self::String(s)),
            serde_json::Value::Array(items) => items
                .into_iter()
                .map(Self::from_serde)
                .collect::<Result<Vec<_>, _>>()
                .map(Self::Array),
            serde_json::Value::Object(entries) => entries
                .into_iter()
                .map(|(k, v)| Ok((k, Self::from_serde(v)?)))
                .collect::<Result<Vec<_>, String>>()
                .map(Self::Object),
        }
    }

    /// Walks an in-memory BAML `json` [`Value`] iteratively into a [`JsonNode`],
    /// preserving `NaN`/`±Infinity` floats (`NB-24`) and using seqlock map snapshots (`NB-40`).
    ///
    /// Uses an explicit heap stack and O(1) active-set cycle detection so arbitrarily
    /// deep acyclic documents (e.g. 100k levels) succeed without stack overflow.
    pub(crate) unsafe fn from_baml_json(w: &mut OSWorker, val: Value) -> Result<Self, DecodeErr> {
        enum FromBamlFrame {
            Array {
                frame_mark: usize,
                r_arr: usize,
                idx: usize,
                out: Vec<JsonNode>,
            },
            Object {
                frame_mark: usize,
                entries: Vec<(String, usize)>,
                idx: usize,
                out: Vec<(String, JsonNode)>,
            },
        }

        fn unwind_path(frames: &[FromBamlFrame], mut err: DecodeErr) -> DecodeErr {
            for frame in frames.iter().rev() {
                match frame {
                    FromBamlFrame::Array { idx, .. } => {
                        err = err.prepend_index(idx.saturating_sub(1));
                    }
                    FromBamlFrame::Object { entries, idx, .. } => {
                        let key = &entries[idx.saturating_sub(1)].0;
                        err = err.prepend_key(key);
                    }
                }
            }
            err
        }

        let outer_mark = w.root_mark();
        let mut active = RootedActiveSet::new(w, &[]);
        let mut frames: Vec<FromBamlFrame> = Vec::new();
        let mut cur_val: Option<Value> = Some(val);
        let mut cur_node: Option<JsonNode> = None;

        let res = loop {
            if let Some(v) = cur_val.take() {
                let v = unwrap_cells(v).unwrap_or(v);
                if v.is_null() {
                    cur_node = Some(Self::Null);
                } else if let Some(b) = v.as_boolean() {
                    cur_node = Some(Self::Bool(b));
                } else if let Some(i) = v.as_int() {
                    cur_node = Some(Self::Int(i));
                } else if let Some(f) = v.as_float() {
                    cur_node = Some(Self::Float(f));
                } else {
                    let Some(layout) = (unsafe { value_layout(v) }) else {
                        break Err(unwind_path(
                            &frames,
                            DecodeErr::new("value is not a valid JSON value"),
                        ));
                    };
                    match layout {
                        ObjectLayout::BigInt => {
                            cur_node = Some(Self::BigInt(unsafe { bigint_to_num(v) }));
                        }
                        ObjectLayout::SmallString
                        | ObjectLayout::String
                        | ObjectLayout::StringSlice => {
                            cur_node = Some(Self::String(
                                unsafe { read_str(v).unwrap_or("") }.to_owned(),
                            ));
                        }
                        ObjectLayout::Array => {
                            let frame_mark = w.root_mark();
                            let r_arr = w.push_root(v);
                            if !active.push(w, r_arr) {
                                break Err(unwind_path(&frames, DecodeErr::fatal(CYCLIC_JSON_MSG)));
                            }
                            let raw_ptr = value_as_raw_ptr(w.get_root(r_arr));
                            let (len, _) = unsafe {
                                snapshot_array_len_and_storage(raw_ptr.cast::<ArrayObject>())
                            };
                            frames.push(FromBamlFrame::Array {
                                frame_mark,
                                r_arr,
                                idx: 0,
                                out: Vec::with_capacity(len),
                            });
                        }
                        ObjectLayout::Map => {
                            let frame_mark = w.root_mark();
                            let r_map = w.push_root(v);
                            if !active.push(w, r_map) {
                                break Err(unwind_path(&frames, DecodeErr::fatal(CYCLIC_JSON_MSG)));
                            }
                            let raw_ptr = value_as_raw_ptr(w.get_root(r_map));
                            if let Err(e) =
                                check_map_key_type_serializable(w, raw_ptr.cast::<MapObject>())
                            {
                                break Err(unwind_path(&frames, DecodeErr::new(e.message)));
                            }
                            let snapshot = unsafe { snapshot_map_entries_rooted(w, r_map) };
                            let mut seen_keys = HashSet::with_capacity(snapshot.len());
                            let mut entries = Vec::with_capacity(snapshot.len());
                            let mut key_err = None;
                            for (ek, ev, _) in snapshot {
                                let k_str = match unsafe { encode_map_key_str(ek, false) } {
                                    Ok(s) => s,
                                    Err(e) => {
                                        key_err = Some(DecodeErr::new(e.message));
                                        break;
                                    }
                                };
                                if !seen_keys.insert(k_str.clone()) {
                                    key_err = Some(DecodeErr::new(format!(
                                        "duplicate JSON object key `{k_str}` after key conversion"
                                    )));
                                    break;
                                }
                                let r_ev = w.push_root(ev);
                                entries.push((k_str, r_ev));
                            }
                            if let Some(err) = key_err {
                                break Err(unwind_path(&frames, err));
                            }
                            let cap = entries.len();
                            frames.push(FromBamlFrame::Object {
                                frame_mark,
                                entries,
                                idx: 0,
                                out: Vec::with_capacity(cap),
                            });
                        }
                        _ => {
                            break Err(unwind_path(
                                &frames,
                                DecodeErr::new(format!(
                                    "expected JSON value, got runtime layout {layout:?}"
                                )),
                            ));
                        }
                    }
                }
            }

            if let Some(node) = cur_node.take() {
                match frames.last_mut() {
                    None => break Ok(node),
                    Some(FromBamlFrame::Array { out, .. }) => out.push(node),
                    Some(FromBamlFrame::Object {
                        entries, idx, out, ..
                    }) => {
                        let key = std::mem::take(&mut entries[idx.saturating_sub(1)].0);
                        out.push((key, node));
                    }
                }
            }

            let Some(top) = frames.last_mut() else {
                unreachable!("root node returned above");
            };
            match top {
                FromBamlFrame::Array {
                    frame_mark,
                    r_arr,
                    idx,
                    out,
                } => {
                    let arr_ptr = value_as_raw_ptr(w.get_root(*r_arr)).cast::<ArrayObject>();
                    let (len, st) = unsafe { snapshot_array_len_and_storage(arr_ptr) };
                    if *idx < len {
                        let data =
                            unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                        let next = unsafe { (*data.add(*idx)).get_relaxed() };
                        *idx += 1;
                        cur_val = Some(next);
                    } else {
                        let pop_mark = *frame_mark;
                        let completed = Self::Array(std::mem::take(out));
                        frames.pop();
                        active.pop(w);
                        w.pop_roots_to(pop_mark);
                        cur_node = Some(completed);
                    }
                }
                FromBamlFrame::Object {
                    frame_mark,
                    entries,
                    idx,
                    out,
                } => {
                    if *idx < entries.len() {
                        let next = w.get_root(entries[*idx].1);
                        *idx += 1;
                        cur_val = Some(next);
                    } else {
                        let pop_mark = *frame_mark;
                        let completed = Self::Object(std::mem::take(out));
                        frames.pop();
                        active.pop(w);
                        w.pop_roots_to(pop_mark);
                        cur_node = Some(completed);
                    }
                }
            }
        };
        w.pop_roots_to(outer_mark);
        res
    }

    /// Materializes this [`JsonNode`] iteratively into a dynamic BAML `json` [`Value`]
    /// with typed `json[]` and `map<string, json>` containers (`NB-41`, `NB-24`).
    pub(crate) fn to_baml_json(&self, w: &mut OSWorker) -> Value {
        enum ToBamlFrame<'a> {
            Array {
                r_arr: usize,
                items: &'a [JsonNode],
                idx: usize,
            },
            Object {
                r_map: usize,
                r_cur_key: usize,
                entries: &'a [(String, JsonNode)],
                idx: usize,
            },
        }

        let json_ty = dynamic_json_elem_type(w);
        let str_ty = w.sentinels().string_type;
        let mark = w.root_mark();
        let mut frames: Vec<ToBamlFrame<'_>> = Vec::new();
        let mut cur_node: Option<&JsonNode> = Some(self);
        let mut cur_val: Option<Value> = None;

        let result = loop {
            if let Some(node) = cur_node.take() {
                match node {
                    Self::Null => cur_val = Some(Value::NULL),
                    Self::Bool(b) => cur_val = Some(Value::boolean(*b)),
                    Self::Int(i) => cur_val = Some(Value::int(*i)),
                    Self::BigInt(bi) => {
                        cur_val = Some(match i64::try_from(bi) {
                            Ok(i) => Value::int(i),
                            Err(_) => alloc_num_bigint(w, bi),
                        });
                    }
                    Self::Float(f) => cur_val = Some(Value::float(*f)),
                    Self::String(s) => cur_val = Some(w.alloc_string_val(s)),
                    Self::Array(items) => {
                        let arr = w.alloc_array_val(items.len(), json_ty);
                        let r_arr = w.push_root(arr);
                        frames.push(ToBamlFrame::Array {
                            r_arr,
                            items: items.as_slice(),
                            idx: 0,
                        });
                    }
                    Self::Object(entries) => {
                        let map = w.alloc_map_val(entries.len(), str_ty, json_ty);
                        let r_map = w.push_root(map);
                        let r_cur_key = w.push_root(Value::NULL);
                        frames.push(ToBamlFrame::Object {
                            r_map,
                            r_cur_key,
                            entries: entries.as_slice(),
                            idx: 0,
                        });
                    }
                }
            }

            if let Some(val) = cur_val.take() {
                match frames.last_mut() {
                    None => break val,
                    Some(ToBamlFrame::Array { r_arr, .. }) => {
                        let cur_arr = w.get_root(*r_arr);
                        unsafe { array_push(w, cur_arr, val) };
                    }
                    Some(ToBamlFrame::Object {
                        r_map, r_cur_key, ..
                    }) => {
                        let cur_map = w.get_root(*r_map);
                        let cur_key = w.get_root(*r_cur_key);
                        unsafe { map_set(w, cur_map, cur_key, val) };
                    }
                }
            }

            let Some(top) = frames.last_mut() else {
                unreachable!("root value returned above");
            };
            match top {
                ToBamlFrame::Array { r_arr, items, idx } => {
                    if *idx < items.len() {
                        let next = &items[*idx];
                        *idx += 1;
                        cur_node = Some(next);
                    } else {
                        let out = w.get_root(*r_arr);
                        let pop_to = *r_arr;
                        frames.pop();
                        w.pop_roots_to(pop_to);
                        cur_val = Some(out);
                    }
                }
                ToBamlFrame::Object {
                    r_map,
                    r_cur_key,
                    entries,
                    idx,
                } => {
                    if *idx < entries.len() {
                        let (k, v) = &entries[*idx];
                        *idx += 1;
                        let key_val = w.alloc_string_val(k);
                        w.set_root(*r_cur_key, key_val);
                        cur_node = Some(v);
                    } else {
                        let out = w.get_root(*r_map);
                        let pop_to = *r_map;
                        frames.pop();
                        w.pop_roots_to(pop_to);
                        cur_val = Some(out);
                    }
                }
            }
        };

        w.pop_roots_to(mark);
        result
    }

    /// Formats this [`JsonNode`] iteratively as JSON text with optional `indent`
    /// (`""` for compact), rejecting non-finite floats with `reason = "non_finite"`.
    pub(crate) fn write_json_text(&self, indent: &str) -> Result<String, SerializeErr> {
        enum WriteFrame<'a> {
            Array {
                items: &'a [JsonNode],
                idx: usize,
            },
            Object {
                entries: &'a [(String, JsonNode)],
                idx: usize,
            },
        }

        fn unwind_write_path(frames: &[WriteFrame<'_>], mut err: SerializeErr) -> SerializeErr {
            for frame in frames.iter().rev() {
                match frame {
                    WriteFrame::Array { idx, .. } => {
                        err = err.prepend_index(idx.saturating_sub(1));
                    }
                    WriteFrame::Object { entries, idx } => {
                        err = err.prepend_key(&entries[idx.saturating_sub(1)].0);
                    }
                }
            }
            err
        }

        let indent_bytes = indent.as_bytes();
        let mut out = Vec::new();
        let mut frames: Vec<WriteFrame<'_>> = Vec::new();
        let mut cur: Option<&JsonNode> = Some(self);

        loop {
            if let Some(node) = cur.take() {
                match node {
                    Self::Null => out.extend_from_slice(b"null"),
                    Self::Bool(true) => out.extend_from_slice(b"true"),
                    Self::Bool(false) => out.extend_from_slice(b"false"),
                    Self::Int(i) => out.extend_from_slice(i.to_string().as_bytes()),
                    Self::BigInt(bi) => out.extend_from_slice(bi.to_string().as_bytes()),
                    Self::Float(f) => {
                        let Some(num) = serde_json::Number::from_f64(*f) else {
                            return Err(unwind_write_path(&frames, non_finite_float_err(*f)));
                        };
                        out.extend_from_slice(num.to_string().as_bytes());
                    }
                    Self::String(s) => write_json_escaped(&mut out, s),
                    Self::Array(items) => {
                        out.push(b'[');
                        if items.is_empty() {
                            out.push(b']');
                        } else {
                            frames.push(WriteFrame::Array {
                                items: items.as_slice(),
                                idx: 0,
                            });
                        }
                    }
                    Self::Object(entries) => {
                        out.push(b'{');
                        if entries.is_empty() {
                            out.push(b'}');
                        } else {
                            frames.push(WriteFrame::Object {
                                entries: entries.as_slice(),
                                idx: 0,
                            });
                        }
                    }
                }
            }

            let level = frames.len();
            let Some(top) = frames.last_mut() else {
                break;
            };
            match top {
                WriteFrame::Array { items, idx } => {
                    if *idx < items.len() {
                        if *idx > 0 {
                            out.push(b',');
                        }
                        if !indent_bytes.is_empty() {
                            write_json_newline(&mut out, indent_bytes, level);
                        }
                        let next = &items[*idx];
                        *idx += 1;
                        cur = Some(next);
                    } else {
                        if !indent_bytes.is_empty() {
                            write_json_newline(&mut out, indent_bytes, level - 1);
                        }
                        out.push(b']');
                        frames.pop();
                    }
                }
                WriteFrame::Object { entries, idx } => {
                    if *idx < entries.len() {
                        if *idx > 0 {
                            out.push(b',');
                        }
                        if !indent_bytes.is_empty() {
                            write_json_newline(&mut out, indent_bytes, level);
                        }
                        let (k, v) = &entries[*idx];
                        write_json_escaped(&mut out, k);
                        out.extend_from_slice(if indent_bytes.is_empty() { b":" } else { b": " });
                        *idx += 1;
                        cur = Some(v);
                    } else {
                        if !indent_bytes.is_empty() {
                            write_json_newline(&mut out, indent_bytes, level - 1);
                        }
                        out.push(b'}');
                        frames.pop();
                    }
                }
            }
        }

        Ok(String::from_utf8(out).expect("JSON text is valid UTF-8"))
    }

    pub(crate) const fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub(crate) const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub(crate) fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(i) => Some(*i),
            Self::BigInt(bi) => i64::try_from(bi).ok(),
            _ => None,
        }
    }

    pub(crate) fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(f) => Some(*f),
            #[allow(clippy::cast_precision_loss)]
            Self::Int(i) => Some(*i as f64),
            Self::BigInt(bi) => bi.to_string().parse::<f64>().ok(),
            _ => None,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub(crate) fn object_get<'a>(entries: &'a [(String, JsonNode)], key: &str) -> Option<&'a Self> {
        entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub(crate) fn object_take(entries: &mut Vec<(String, JsonNode)>, key: &str) -> Option<Self> {
        let pos = entries.iter().rposition(|(k, _)| k == key)?;
        Some(entries.remove(pos).1)
    }

    pub(crate) fn summary(&self) -> String {
        match self {
            Self::Null => "null".to_owned(),
            Self::Bool(b) => b.to_string(),
            Self::Int(i) => i.to_string(),
            Self::BigInt(bi) => bi.to_string(),
            Self::Float(f) => f.to_string(),
            Self::String(s) => format!("{s:?}"),
            Self::Array(_) => "array".to_owned(),
            Self::Object(_) => "object".to_owned(),
        }
    }
}

fn write_json_newline(out: &mut Vec<u8>, indent: &[u8], level: usize) {
    out.push(b'\n');
    for _ in 0..level {
        out.extend_from_slice(indent);
    }
}

fn write_json_escaped(out: &mut Vec<u8>, text: &str) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push(b'"');
    let bytes = text.as_bytes();
    let mut start = 0;
    for (i, &byte) in bytes.iter().enumerate() {
        let short = match byte {
            b'"' => b'"',
            b'\\' => b'\\',
            0x08 => b'b',
            0x0c => b'f',
            b'\n' => b'n',
            b'\r' => b'r',
            b'\t' => b't',
            0x00..=0x1f => b'u',
            _ => continue,
        };
        out.extend_from_slice(&bytes[start..i]);
        out.push(b'\\');
        out.push(short);
        if short == b'u' {
            out.extend_from_slice(&[
                b'0',
                b'0',
                HEX[(byte >> 4) as usize],
                HEX[(byte & 0x0f) as usize],
            ]);
        }
        start = i + 1;
    }
    out.extend_from_slice(&bytes[start..]);
    out.push(b'"');
}

/// Validates `baml.json.stringify`'s `indent: int | string` argument identically to `bex_vm`.
pub(crate) unsafe fn validate_indent(indent: Value) -> Result<String, SerializeErr> {
    if let Some(count) = indent.as_int() {
        return match usize::try_from(count) {
            Ok(n) if n <= MAX_INDENT => Ok(" ".repeat(n)),
            Ok(_) => Err(SerializeErr::new(
                "indent",
                format!("indent must be at most {MAX_INDENT} spaces, got {count}"),
            )),
            Err(_) => Err(SerializeErr::new(
                "indent",
                format!("indent must not be negative, got {count}"),
            )),
        };
    }
    if let Some(text) = unsafe { read_str(indent) } {
        let width = text.chars().count();
        if width > MAX_INDENT {
            return Err(SerializeErr::new(
                "indent",
                format!("indent must be at most {MAX_INDENT} characters, got {width}"),
            ));
        }
        if text.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r')) {
            return Ok(text.to_owned());
        }
        return Err(SerializeErr::new(
            "indent",
            format!("indent must hold only spaces, tabs, and line breaks, got {text:?}"),
        ));
    }
    Err(SerializeErr::new(
        "indent",
        "indent must be an int or string",
    ))
}

#[inline]
fn program_of(w: &OSWorker) -> Option<&MaterializedProgram> {
    let ptr = w.runtime().static_program().cast::<MaterializedProgram>();
    unsafe { ptr.as_ref() }
}

/// Returns the cached `baml.json.json` `TypeObject` pointer (or `unknown_type` if unavailable).
#[inline]
pub(crate) fn dynamic_json_elem_type(w: &OSWorker) -> ThinPtr<TypeObject> {
    program_of(w)
        .and_then(|p| p.well_known().json_alias_type)
        .unwrap_or_else(|| w.sentinels().unknown_type)
}

#[inline]
pub(crate) fn json_alias_head(w: &OSWorker) -> Option<TypeHead> {
    let ptr = program_of(w)?.well_known().json_alias_type?;
    let ty_ref = unsafe { ptr.as_ref() };
    match &ty_ref.ty {
        RealizedTy::TypeAlias(head) => Some(*head),
        _ => None,
    }
}

/// Realizes a [`JsonTy`] (substituting `TypeArgRef` via `type_args`) into a [`RealizedTy<TypeHead>`].
pub(crate) fn realize_json_ty(
    w: &OSWorker,
    ty: JsonTy<'_>,
    type_args: &[RealizedTy<TypeHead>],
) -> RealizedTy<TypeHead> {
    match ty {
        JsonTy::Dynamic => RealizedTy::Unknown,
        JsonTy::Realized(r) => r.clone(),
        JsonTy::Template(tt) => substitute_template_ty(w, tt, type_args),
    }
}

/// Realizes a [`JsonTy`] into a [`ThinPtr<TypeObject>`] (using sentinel fast paths).
pub(crate) fn realize_json_ty_to_type_ptr(
    w: &mut OSWorker,
    ty: JsonTy<'_>,
    type_args: &[RealizedTy<TypeHead>],
) -> ThinPtr<TypeObject> {
    let realized = realize_json_ty(w, ty, type_args);
    realized_ty_to_type_ptr(w, &realized)
}

pub(crate) fn realized_ty_to_type_ptr(
    w: &mut OSWorker,
    ty: &RealizedTy<TypeHead>,
) -> ThinPtr<TypeObject> {
    if let Some(sp) = sentinel_type_ptr_for_realized(w.sentinels(), ty) {
        return sp;
    }
    w.alloc_type(None, ty.clone())
}

/// Allocates a typed map with `key_ty`/`val_ty` properly rooted across `TypeObject` allocations.
pub(crate) fn alloc_typed_map(
    w: &mut OSWorker,
    cap: usize,
    key_ty: JsonTy<'_>,
    val_ty: JsonTy<'_>,
    type_args: &[RealizedTy<TypeHead>],
) -> Value {
    let mark = w.root_mark();
    let k_ptr = realize_json_ty_to_type_ptr(w, key_ty, type_args);
    let r_k = w.push_root(unsafe { Value::object(TAG_OBJ_TYPE, k_ptr.cast::<Object>()) });
    let v_ptr = realize_json_ty_to_type_ptr(w, val_ty, type_args);
    let k_raw = value_as_raw_ptr(w.get_root(r_k));
    let k_ptr_live =
        unsafe { ThinPtr::<TypeObject>::from_addr(NonNull::new_unchecked(k_raw.cast())) };
    let map = w.alloc_map_val(cap, k_ptr_live, v_ptr);
    w.pop_roots_to(mark);
    map
}

/// Allocates a typed tuple from already-rooted element handles, rooting every
/// realized per-slot `TypeObject` before building the `(ty, val)` pairs.
pub(crate) fn alloc_typed_tuple_from_roots(
    w: &mut OSWorker,
    elem_roots: &[usize],
    elem_tys: &[JsonTy<'_>],
    type_args: &[RealizedTy<TypeHead>],
    get_elem: impl Fn(&OSWorker, usize) -> Value,
) -> Value {
    let mark = w.root_mark();
    for &elem_ty in elem_tys {
        let tp = realize_json_ty_to_type_ptr(w, elem_ty, type_args);
        w.push_root(unsafe { Value::object(TAG_OBJ_TYPE, tp.cast::<Object>()) });
    }
    let mut pairs = Vec::with_capacity(elem_roots.len());
    for (i, &r_v) in elem_roots.iter().enumerate() {
        let ty_raw = value_as_raw_ptr(w.get_root(mark + i));
        let tp = unsafe { ThinPtr::<TypeObject>::from_addr(NonNull::new_unchecked(ty_raw.cast())) };
        pairs.push((tp, get_elem(w, r_v)));
    }
    let tup = w.alloc_tuple_val(&pairs);
    w.pop_roots_to(mark);
    tup
}

/// JSON field key under `aliased` naming (`NB-23`):
/// `@json.rename` always wins; `@alias` applies only when `aliased == true`.
#[inline]
pub(crate) fn field_json_key(field: &ClassField, aliased: bool) -> &str {
    field
        .attrs
        .json_rename
        .as_deref()
        .or_else(|| aliased.then_some(field.attrs.alias.as_deref()).flatten())
        .unwrap_or(&field.name)
}

/// Whether a class decode reads `field` from the JSON key `key`.
pub(crate) fn field_reads_json_key(field: &ClassField, key: &str, aliased: bool) -> bool {
    !(field.attrs.json_flatten || (aliased && field.attrs.skip))
        && field_json_key(field, aliased) == key
}

/// JSON enum variant key under `aliased` naming (`NB-23`):
/// `@json.rename` always wins; `@alias` applies only when `aliased == true`.
#[inline]
pub(crate) fn enum_variant_json_key(ev: &EnumVariantObject, aliased: bool) -> &str {
    ev.attrs
        .json_rename
        .as_deref()
        .or_else(|| aliased.then_some(ev.attrs.alias.as_deref()).flatten())
        .unwrap_or(&ev.name)
}

/// Structured JSON decode error carrying a message and jq-style path
/// (`.field`, `[0]`, `["key"]`; `""` for root).
pub(crate) struct DecodeErr {
    pub(crate) message: String,
    pub(crate) path: String,
    /// Fatal errors (cycles, nesting depth overflow) propagate immediately out of
    /// union member attempts instead of falling through to the next member.
    pub(crate) fatal: bool,
}

impl DecodeErr {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            path: String::new(),
            fatal: false,
        }
    }

    pub(crate) fn fatal(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            path: String::new(),
            fatal: true,
        }
    }

    pub(crate) fn prepend_field(mut self, name: &str) -> Self {
        self.path = format!(".{name}{}", self.path);
        self
    }

    pub(crate) fn prepend_index(mut self, idx: usize) -> Self {
        self.path = format!("[{idx}]{}", self.path);
        self
    }

    pub(crate) fn prepend_key(mut self, key: &str) -> Self {
        let escaped = serde_json::to_string(key).unwrap_or_else(|_| format!("\"{key}\""));
        self.path = format!("[{escaped}]{}", self.path);
        self
    }

    pub(crate) fn into_display_string(self) -> String {
        if self.path.is_empty() {
            self.message
        } else {
            format!("{}: {}", self.path, self.message)
        }
    }
}

/// Fast-path decode error signaling either a real decode error or bailout to
/// `JsonDecodeDriver` when a custom `FromJson` hook is encountered.
pub(crate) enum FastDecodeErr {
    Decode(DecodeErr),
    NeedsResumable,
}

impl From<DecodeErr> for FastDecodeErr {
    fn from(e: DecodeErr) -> Self {
        Self::Decode(e)
    }
}

/// Structured JSON serialization error matching `baml.json.SerializationError`.
pub(crate) struct SerializeErr {
    pub(crate) message: String,
    pub(crate) path: String,
    pub(crate) reason: &'static str,
}

impl SerializeErr {
    pub(crate) fn new(reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            path: String::new(),
            reason,
        }
    }

    pub(crate) fn prepend_field(mut self, name: &str) -> Self {
        self.path = format!(".{name}{}", self.path);
        self
    }

    pub(crate) fn prepend_index(mut self, idx: usize) -> Self {
        self.path = format!("[{idx}]{}", self.path);
        self
    }

    pub(crate) fn prepend_key(mut self, key: &str) -> Self {
        let escaped = serde_json::to_string(key).unwrap_or_else(|_| format!("\"{key}\""));
        self.path = format!("[{escaped}]{}", self.path);
        self
    }

    pub(crate) fn into_display_string(self) -> String {
        if self.path.is_empty() {
            self.message
        } else {
            format!("{}: {}", self.path, self.message)
        }
    }
}

/// Fast-path serialization error signaling either a real error or bailout to
/// `JsonEncodeDriver` when a custom `ToJson` hook is hit.
pub(crate) enum FastSerializeErr {
    Serialize(SerializeErr),
    NeedsResumable,
}

impl From<SerializeErr> for FastSerializeErr {
    fn from(e: SerializeErr) -> Self {
        Self::Serialize(e)
    }
}

#[inline]
pub(crate) unsafe fn ty_from_ptr<'a>(ty: *const TypeObject) -> JsonTy<'a> {
    if ty.is_null() {
        JsonTy::Dynamic
    } else {
        JsonTy::Realized(unsafe { &(*ty).ty })
    }
}

// ============================================================================
// Non-Nullable `@skip` Empty Values (mirrors `bex_vm/src/package_baml/sap.rs:1624`)
// ============================================================================

/// Constructs the canonical empty value for a `@skip` field decoded under `Naming.Aliased`.
pub(crate) fn empty_value_for_ty(
    w: &mut OSWorker,
    ty: &RealizedTy<TypeHead>,
    within: &mut Vec<usize>,
) -> Option<Value> {
    match ty {
        RealizedTy::Null | RealizedTy::Unknown => Some(Value::NULL),
        RealizedTy::Int => Some(Value::int(0)),
        RealizedTy::Bigint => Some(alloc_num_bigint(w, &BigInt::default())),
        RealizedTy::Float => Some(Value::float(0.0)),
        RealizedTy::Bool => Some(Value::boolean(false)),
        RealizedTy::String => Some(w.alloc_string_val("")),
        RealizedTy::Uint8Array => Some(w.alloc_bytes_val(&[])),
        RealizedTy::Literal(lit, _) => match lit {
            Literal::Int(n) => Some(Value::int(*n)),
            Literal::Bigint(n) => Some(alloc_num_bigint(w, n)),
            Literal::Float(text) => text.parse::<f64>().ok().map(Value::float),
            Literal::String(s) => Some(w.alloc_string_val(s)),
            Literal::Bool(b) => Some(Value::boolean(*b)),
        },
        RealizedTy::List(elem) => {
            let elem_ptr = realized_ty_to_type_ptr(w, elem);
            Some(w.alloc_array_val(0, elem_ptr))
        }
        RealizedTy::Map { key, value } => Some(alloc_typed_map(
            w,
            0,
            JsonTy::Realized(key),
            JsonTy::Realized(value),
            &[],
        )),
        RealizedTy::Tuple(elems) => {
            let mark = w.root_mark();
            let mut elem_roots = Vec::with_capacity(elems.len());
            for elem in elems {
                let Some(v) = empty_value_for_ty(w, elem, within) else {
                    w.pop_roots_to(mark);
                    return None;
                };
                elem_roots.push(w.push_root(v));
            }
            let elem_tys: Vec<JsonTy<'_>> = elems.iter().map(JsonTy::Realized).collect();
            let tup =
                alloc_typed_tuple_from_roots(w, &elem_roots, &elem_tys, &[], |w, r| w.get_root(r));
            w.pop_roots_to(mark);
            Some(tup)
        }
        RealizedTy::Enum(head) => {
            let en = unsafe { head.declaration().cast::<EnumObject>() };
            let en_ref = unsafe { en.as_ref() };
            let vptr = en_ref
                .variants()
                .iter()
                .copied()
                .find(|&vp| !unsafe { vp.as_ref().attrs.skip })?;
            Some(unsafe { enum_variant_to_value(vptr) })
        }
        RealizedTy::EnumVariant(head, name) => {
            let en = unsafe { head.declaration().cast::<EnumObject>() };
            let en_ref = unsafe { en.as_ref() };
            let vptr = en_ref
                .variants()
                .iter()
                .copied()
                .find(|&vp| unsafe { &*vp.as_ref().name == name.as_str() })?;
            Some(unsafe { enum_variant_to_value(vptr) })
        }
        RealizedTy::Union(members) => {
            if members.iter().any(RealizedTy::is_null) {
                return Some(Value::NULL);
            }
            for m in members {
                if let Some(v) = empty_value_for_ty(w, m, within) {
                    return Some(v);
                }
            }
            None
        }
        RealizedTy::TypeAlias(head) => {
            let addr = head.declaration().addr().as_ptr() as usize;
            if within.contains(&addr) {
                return None;
            }
            let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
            within.push(addr);
            let res = empty_value_for_ty(w, &alias.definition, within);
            within.pop();
            res
        }
        RealizedTy::Class(head, type_args) => {
            let class = unsafe { head.declaration().cast::<ClassObject>() };
            let cls_addr = class.addr().as_ptr() as usize;
            if within.contains(&cls_addr) {
                return None;
            }
            let cls_ref = unsafe { class.as_ref() };
            if cls_ref.kind().contains(ClassKind::RUST)
                || crate::ops::is_concrete_media_class(cls_ref)
            {
                return None;
            }
            within.push(cls_addr);
            let mark = w.root_mark();
            let inst = unsafe { w.alloc_instance_val(class) };
            let r_inst = w.push_root(inst);
            let ta_count = usize::from(*cls_ref.type_args());
            store_class_type_args(w, r_inst, ta_count, type_args);
            let fields = cls_ref.fields();
            for (i, field) in fields.iter().enumerate() {
                let fty = realize_json_ty(w, JsonTy::Template(&field.ty), type_args);
                let Some(fval) = empty_value_for_ty(w, &fty, within) else {
                    w.pop_roots_to(mark);
                    within.pop();
                    return None;
                };
                let cur_raw = value_as_raw_ptr(w.get_root(r_inst));
                w.heap().store_slot(
                    w.no_gc(),
                    unsafe { &*instance_slots_ptr(cur_raw).add(ta_count + i) },
                    fval,
                );
            }
            let out = w.get_root(r_inst);
            w.pop_roots_to(mark);
            within.pop();
            Some(out)
        }
        RealizedTy::Interface(..)
        | RealizedTy::Function { .. }
        | RealizedTy::Future(..)
        | RealizedTy::Resource
        | RealizedTy::PromptAst
        | RealizedTy::Type
        | RealizedTy::Never => None,
    }
}

/// Populates generic instance `0..ta_count` type-argument slots on a rooted instance.
pub(crate) fn store_class_type_args(
    w: &mut OSWorker,
    r_inst: usize,
    ta_count: usize,
    type_args: &[RealizedTy<TypeHead>],
) {
    for gi in 0..ta_count {
        let ta_ptr = match type_args.get(gi) {
            Some(t) => realized_ty_to_type_ptr(w, t),
            None => w.sentinels().unknown_type,
        };
        let ta_val = unsafe { Value::object(TAG_OBJ_TYPE, ta_ptr.cast::<Object>()) };
        let cur_raw = value_as_raw_ptr(w.get_root(r_inst));
        w.heap().store_slot(
            w.no_gc(),
            unsafe { &*instance_slots_ptr(cur_raw).add(gi) },
            ta_val,
        );
    }
}

// ============================================================================
// Union Candidate Ranking (mirrors `bex_vm/src/package_baml/json/union.rs`)
// ============================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
enum JsonKind {
    Null,
    Bool,
    Number,
    String,
    Array,
    Object,
}

impl JsonKind {
    const fn of(node: &JsonNode) -> Self {
        match node {
            JsonNode::Null => Self::Null,
            JsonNode::Bool(_) => Self::Bool,
            JsonNode::Int(_) | JsonNode::BigInt(_) | JsonNode::Float(_) => Self::Number,
            JsonNode::String(_) => Self::String,
            JsonNode::Array(_) => Self::Array,
            JsonNode::Object(_) => Self::Object,
        }
    }
}

#[derive(Clone, Copy)]
enum UnionFit {
    Any,
    Rank(u8),
    Keys,
}

fn is_any_member(w: &OSWorker, ty: &RealizedTy<TypeHead>) -> bool {
    let jhead = json_alias_head(w);
    let is_any = |t: &RealizedTy<TypeHead>| match t {
        RealizedTy::Unknown => true,
        RealizedTy::TypeAlias(h) => jhead.is_some_and(|jh| jh == *h),
        _ => false,
    };
    match ty {
        RealizedTy::Map { value, .. } => is_any(value),
        _ => is_any(ty),
    }
}

fn member_fit(
    w: &OSWorker,
    ty: &RealizedTy<TypeHead>,
    kind: JsonKind,
    within: &mut Vec<usize>,
) -> Option<UnionFit> {
    if is_any_member(w, ty) {
        return Some(UnionFit::Any);
    }
    let rank = |ok: bool, r: u8| ok.then_some(UnionFit::Rank(r));
    match ty {
        RealizedTy::Null => rank(kind == JsonKind::Null, 0),
        RealizedTy::Bool => rank(kind == JsonKind::Bool, 0),
        RealizedTy::Literal(Literal::Bool(_), _) => rank(kind == JsonKind::Bool, 1),
        RealizedTy::Float => rank(kind == JsonKind::Number, 0),
        RealizedTy::Bigint => match kind {
            JsonKind::Number => Some(UnionFit::Rank(1)),
            JsonKind::String => Some(UnionFit::Rank(0)),
            _ => None,
        },
        RealizedTy::Int => rank(kind == JsonKind::Number, 2),
        RealizedTy::Literal(Literal::Int(_) | Literal::Float(_), _) => {
            rank(kind == JsonKind::Number, 3)
        }
        RealizedTy::Literal(Literal::Bigint(_), _) => {
            rank(matches!(kind, JsonKind::Number | JsonKind::String), 3)
        }
        RealizedTy::String => rank(kind == JsonKind::String, 0),
        RealizedTy::Enum(_) => rank(kind == JsonKind::String, 1),
        RealizedTy::Literal(Literal::String(_), _) | RealizedTy::EnumVariant(..) => {
            rank(kind == JsonKind::String, 2)
        }
        RealizedTy::List(_) => rank(kind == JsonKind::Array, 0),
        RealizedTy::Tuple(_) => rank(kind == JsonKind::Array, 1),
        RealizedTy::Class(..) | RealizedTy::Map { .. } | RealizedTy::Interface(..) => {
            (kind == JsonKind::Object).then_some(UnionFit::Keys)
        }
        RealizedTy::Union(members) => members
            .iter()
            .filter_map(|m| member_fit(w, m, kind, within))
            .reduce(best_fit),
        RealizedTy::TypeAlias(head) => {
            let addr = head.declaration().addr().as_ptr() as usize;
            if within.contains(&addr) {
                return None;
            }
            let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
            within.push(addr);
            let res = member_fit(w, &alias.definition, kind, within);
            within.pop();
            res
        }
        RealizedTy::Uint8Array
        | RealizedTy::Function { .. }
        | RealizedTy::Future(..)
        | RealizedTy::Resource
        | RealizedTy::PromptAst
        | RealizedTy::Type
        | RealizedTy::Never => None,
        RealizedTy::Unknown => Some(UnionFit::Any),
    }
}

const fn best_fit(a: UnionFit, b: UnionFit) -> UnionFit {
    match (a, b) {
        (UnionFit::Keys, _) | (_, UnionFit::Keys) => UnionFit::Keys,
        (UnionFit::Any, other) | (other, UnionFit::Any) => other,
        (UnionFit::Rank(x), UnionFit::Rank(y)) => {
            if x >= y {
                UnionFit::Rank(x)
            } else {
                UnionFit::Rank(y)
            }
        }
    }
}

fn matched_object_keys(
    w: &OSWorker,
    ty: &RealizedTy<TypeHead>,
    entries: &[(String, JsonNode)],
    aliased: bool,
    within: &mut Vec<usize>,
) -> usize {
    if is_any_member(w, ty) {
        return 0;
    }
    match ty {
        RealizedTy::Map { .. } => entries.len(),
        RealizedTy::Class(head, _) => {
            let cls_ref = unsafe { head.declaration().cast::<ClassObject>().as_ref() };
            let fields = cls_ref.fields();
            if fields.iter().any(|f| f.attrs.json_fallback) {
                return 0;
            }
            let mut count = 0usize;
            for (idx, field) in fields.iter().enumerate() {
                if (aliased && field.attrs.skip) || field.attrs.json_flatten {
                    continue;
                }
                let key = field_json_key(field, aliased);
                let repeated = fields[..idx].iter().any(|other| {
                    !(other.attrs.json_flatten || (aliased && other.attrs.skip))
                        && field_json_key(other, aliased) == key
                });
                if !repeated && JsonNode::object_get(entries, key).is_some() {
                    count += 1;
                }
            }
            count
        }
        RealizedTy::Union(members) => members
            .iter()
            .map(|m| matched_object_keys(w, m, entries, aliased, within))
            .max()
            .unwrap_or(0),
        RealizedTy::TypeAlias(head) => {
            let addr = head.declaration().addr().as_ptr() as usize;
            if within.contains(&addr) {
                return 0;
            }
            let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
            within.push(addr);
            let n = matched_object_keys(w, &alias.definition, entries, aliased, within);
            within.pop();
            n
        }
        _ => 0,
    }
}

/// Filters and ranks union member indices best-first (stable descending, preserving
/// declaration order on ties), mirroring `bex_vm/src/package_baml/json/union.rs`.
pub(crate) fn rank_union_candidates(
    w: &OSWorker,
    node: &JsonNode,
    members: &[JsonTy<'_>],
    type_args: &[RealizedTy<TypeHead>],
    aliased: bool,
) -> Vec<usize> {
    let kind = JsonKind::of(node);
    let obj_entries = match node {
        JsonNode::Object(e) => Some(e.as_slice()),
        _ => None,
    };
    let mut ranked: Vec<(usize, u64)> = Vec::with_capacity(members.len());
    let mut within = Vec::new();
    for (idx, &m) in members.iter().enumerate() {
        let realized = realize_json_ty(w, m, type_args);
        within.clear();
        let Some(fit) = member_fit(w, &realized, kind, &mut within) else {
            continue;
        };
        let score = match fit {
            UnionFit::Any => 0,
            UnionFit::Rank(r) => 1 + u64::from(r),
            UnionFit::Keys => {
                within.clear();
                1 + obj_entries.map_or(0, |e| {
                    matched_object_keys(w, &realized, e, aliased, &mut within) as u64
                })
            }
        };
        ranked.push((idx, score));
    }
    ranked.sort_by(|(_, a), (_, b)| b.cmp(a));
    ranked.into_iter().map(|(idx, _)| idx).collect()
}

/// [`JsonDefs`] adapter for `baml.json` decoding inhabitance diagnostics
/// (mirrors `bex_vm::json_defs::HeapDefs::decoding`).
struct DecodingJsonDefs<'a>(&'a RuntimeTypeContext<'a>);

impl JsonDefs<TypeHead> for DecodingJsonDefs<'_> {
    type Error = String;

    fn class(
        &self,
        head: &TypeHead,
        args: &[RuntimeTy<TypeHead>],
    ) -> Result<JsonClass<TypeHead>, Self::Error> {
        let Some(cls_ptr) = as_class_ptr(*head) else {
            return Err(format!("unknown class `{}`", head.head_display_name()));
        };
        let cls = unsafe { cls_ptr.as_ref() };
        if cls.kind().contains(ClassKind::RUST) {
            return Ok(JsonClass::RuntimeOwned);
        }
        let realized_args: Vec<RealizedTy<TypeHead>> = args
            .iter()
            .map(|a| RealizedTy::try_from(a).unwrap_or(RealizedTy::Unknown))
            .collect();
        let mut fields = Vec::with_capacity(cls.fields().len());
        for f in cls.fields() {
            let fty =
                f.ty.substitute(&realized_args, self.0)
                    .map_err(|_| format!("failed to realize field `{}`", &*f.name))?;
            fields.push(JsonField {
                name: (*f.name).to_owned(),
                alias: f.attrs.alias.as_deref().map(str::to_owned),
                skip: f.attrs.skip,
                ty: fty.as_runtime_ty().clone(),
            });
        }
        Ok(JsonClass::Fields(fields))
    }

    fn variants(&self, head: &TypeHead) -> Result<Vec<JsonVariant>, Self::Error> {
        let Some(en_ptr) = as_enum_ptr(*head) else {
            return Err(format!("unknown enum `{}`", head.head_display_name()));
        };
        let en = unsafe { en_ptr.as_ref() };
        Ok(en
            .variants()
            .iter()
            .map(|v| {
                let vr = unsafe { v.as_ref() };
                JsonVariant {
                    name: (*vr.name).to_owned(),
                    skip: vr.attrs.skip,
                }
            })
            .collect())
    }

    fn alias_target(&self, head: &TypeHead) -> Result<RuntimeTy<TypeHead>, Self::Error> {
        let Some(alias) = as_type_alias_ref(*head) else {
            return Err(format!("unknown type alias `{}`", head.head_display_name()));
        };
        Ok(alias.definition.as_runtime_ty().clone())
    }

    fn opaque(&self, _ty: &RuntimeTy<TypeHead>) -> Result<JsonStatus, Self::Error> {
        Ok(JsonStatus::Json)
    }
}

/// Returns `true` if `ty` (or any transitively reachable class/enum inside it)
/// implements a custom `baml.FromJson` override.
///
/// Uses a single visited set over nominal declarations + type args so cyclic
/// type graphs (e.g. `ReachX <-> ReachY -> ReachZ`, or a 30-class chain) visit
/// each declaration at most once.
pub(crate) fn type_reaches_from_json_hook(
    w: &OSWorker,
    ty: JsonTy<'_>,
    type_args: &[RealizedTy<TypeHead>],
) -> bool {
    const MAX_HOOK_SCAN_STEPS: usize = 512;

    let root = realize_json_ty(w, ty, type_args);
    let mut stack: Vec<RealizedTy<TypeHead>> = vec![root];
    let mut visited_classes: HashSet<(usize, Box<[RealizedTy<TypeHead>]>)> = HashSet::new();
    let mut visited_enums: HashSet<usize> = HashSet::new();
    let mut visited_aliases: HashSet<usize> = HashSet::new();
    let mut steps: usize = 0;

    while let Some(cur) = stack.pop() {
        steps += 1;
        if steps > MAX_HOOK_SCAN_STEPS {
            // Bound polymorphic recursion (e.g. `class Nest<T> { inner: Nest<T[]>? }`)
            // by conservatively delegating to the hook-aware resumable decoder.
            return true;
        }
        match cur {
            RealizedTy::Class(head, args) => {
                let cls = unsafe { head.declaration().cast::<ClassObject>() };
                let addr = cls.addr().as_ptr() as usize;
                if !visited_classes.insert((addr, args.clone())) {
                    continue;
                }
                if unsafe { resolve_custom_from_json_hook(w, cls, &args) }.is_some() {
                    return true;
                }
                let cls_ref = unsafe { cls.as_ref() };
                if cls_ref.kind().contains(ClassKind::RUST) {
                    continue;
                }
                for field in cls_ref.fields() {
                    stack.push(realize_json_ty(w, JsonTy::Template(&field.ty), &args));
                }
            }
            RealizedTy::Enum(head) => {
                let en = unsafe { head.declaration().cast::<EnumObject>() };
                let addr = en.addr().as_ptr() as usize;
                if !visited_enums.insert(addr) {
                    continue;
                }
                if unsafe { resolve_custom_enum_from_json_hook(w, en) }.is_some() {
                    return true;
                }
            }
            RealizedTy::TypeAlias(head) => {
                if json_alias_head(w).is_some_and(|jh| jh == head) {
                    continue;
                }
                let addr = head.declaration().addr().as_ptr() as usize;
                if !visited_aliases.insert(addr) {
                    continue;
                }
                let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
                stack.push(alias.definition.clone());
            }
            RealizedTy::List(elem) => stack.push(*elem),
            RealizedTy::Map { value, .. } => stack.push(*value),
            RealizedTy::Tuple(members_or_elems) | RealizedTy::Union(members_or_elems) => {
                for m in members_or_elems {
                    stack.push(m);
                }
            }
            _ => {}
        }
    }
    false
}

/// Builds the VM-parity `DecodeError` when no union member matched `node`:
/// reports members with no JSON form via [`JsonInhabitance`] and each remaining
/// member's structural misfit reason.
pub(crate) unsafe fn format_union_mismatch_err(
    worker: &mut OSWorker,
    node: &JsonNode,
    members: &[JsonTy<'_>],
    type_args: &[RealizedTy<TypeHead>],
    depth: usize,
    aliased: bool,
) -> DecodeErr {
    let realized_members: Vec<RealizedTy<TypeHead>> = members
        .iter()
        .map(|&m| realize_json_ty(worker, m, type_args))
        .collect();
    let naming = JsonNaming::new(aliased);
    let ctx = RuntimeTypeContext::from_worker(worker);
    let defs = DecodingJsonDefs(&ctx);
    let impossible: Vec<(usize, String)> = match JsonInhabitance::of_all(
        realized_members.iter().map(RealizedTy::as_runtime_ty),
        &defs,
        naming,
    ) {
        Ok(analysis) => realized_members
            .iter()
            .enumerate()
            .filter(|(_, m)| analysis.status(m.as_runtime_ty()) != JsonStatus::Json)
            .map(|(index, m)| {
                let named = format!("`{m}`");
                let reason = analysis.witness(m.as_runtime_ty()).reason();
                let reason = match reason.strip_prefix(&named) {
                    Some(rest) => format!("it{rest}"),
                    None => reason,
                };
                (index, format!("{named} is not possible here: {reason}"))
            })
            .collect(),
        Err(_) => Vec::new(),
    };

    let probe_opts = JsonReadOpts {
        aliased,
        skip_top_custom_hook: false,
        structural_only: true,
    };
    let mut misfits: Vec<(&RealizedTy<TypeHead>, DecodeErr)> = Vec::new();
    for (index, member) in realized_members.iter().enumerate() {
        if impossible.iter().any(|(i, _)| *i == index) {
            continue;
        }
        match unsafe {
            parse_json_node_depth_fast_inner(
                worker,
                node,
                JsonTy::Realized(member),
                &[],
                depth,
                0,
                probe_opts,
            )
        } {
            Err(FastDecodeErr::Decode(e)) => {
                let _ = worker.take_exception();
                if e.fatal {
                    return e;
                }
                misfits.push((member, e));
            }
            Err(FastDecodeErr::NeedsResumable) | Ok(_) => {}
        }
    }

    let note = if impossible.is_empty() {
        String::new()
    } else {
        let reasons: Vec<&str> = impossible.iter().map(|(_, r)| r.as_str()).collect();
        format!(" ({})", reasons.join("; "))
    };

    match misfits.as_slice() {
        [] => DecodeErr::new(format!("no union member can come from JSON{note}")),
        [(_, only)] => DecodeErr {
            message: format!("{}{note}", only.message),
            path: only.path.clone(),
            fatal: only.fatal,
        },
        misfits => {
            let named: Vec<String> = misfits
                .iter()
                .map(|(ty, err)| {
                    if err.path.is_empty() {
                        format!("`{ty}`: {}", err.message)
                    } else {
                        format!("`{ty}`: {} at `{}`", err.message, err.path)
                    }
                })
                .collect();
            DecodeErr::new(format!(
                "no union member matched: {}{note}",
                named.join("; ")
            ))
        }
    }
}

/// Flattens nested unions and non-`json` type aliases into leaf member types,
/// cycle-guarded by alias address.
fn flatten_union_members(
    w: &OSWorker,
    ty: &RealizedTy<TypeHead>,
    within: &mut Vec<usize>,
    out: &mut Vec<RealizedTy<TypeHead>>,
) {
    match ty {
        RealizedTy::Union(members) => {
            for m in members {
                flatten_union_members(w, m, within, out);
            }
        }
        RealizedTy::TypeAlias(head) => {
            if json_alias_head(w).is_some_and(|jh| jh == *head) {
                out.push(ty.clone());
                return;
            }
            let addr = head.declaration().addr().as_ptr() as usize;
            if within.contains(&addr) {
                return;
            }
            let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
            within.push(addr);
            flatten_union_members(w, &alias.definition, within, out);
            within.pop();
        }
        _ => out.push(ty.clone()),
    }
}

fn class_literal_tags(
    w: &OSWorker,
    cls_ref: bex2_heap_types::Ref<'_, ClassObject>,
    type_args: &[RealizedTy<TypeHead>],
    aliased: bool,
    shown_only: bool,
) -> Vec<(String, Literal)> {
    cls_ref
        .fields()
        .iter()
        .filter(|f| !shown_only || !(f.attrs.json_flatten || (aliased && f.attrs.skip)))
        .filter_map(|f| {
            let fty = realize_json_ty(w, JsonTy::Template(&f.ty), type_args);
            match fty {
                RealizedTy::Literal(lit, _) => Some((field_json_key(f, aliased).to_owned(), lit)),
                _ => None,
            }
        })
        .collect()
}

fn literal_matches_node(node: &JsonNode, lit: &Literal) -> bool {
    match lit {
        Literal::Int(expected) => node.as_i64() == Some(*expected),
        Literal::Bool(expected) => node.as_bool() == Some(*expected),
        Literal::Float(expected_str) =>
        {
            #[allow(clippy::float_cmp)]
            expected_str
                .parse::<f64>()
                .ok()
                .zip(node.as_f64())
                .is_some_and(|(e, a)| a == e)
        }
        Literal::String(expected) => node.as_str() == Some(expected.as_str()),
        Literal::Bigint(expected) => decode_bigint_node(node).as_ref() == Some(expected),
    }
}

fn node_fits_literal_kind(node: &JsonNode, lit: &Literal) -> (bool, &'static str) {
    match lit {
        Literal::String(_) => (matches!(node, JsonNode::String(_)), "string"),
        Literal::Bool(_) => (matches!(node, JsonNode::Bool(_)), "boolean"),
        Literal::Int(_) => (node.as_i64().is_some(), "integer"),
        Literal::Float(_) => (node.as_f64().is_some(), "number"),
        Literal::Bigint(_) => (decode_bigint_node(node).is_some(), "bigint"),
    }
}

/// If the union contains a `@baml.json.Fallback` class and `node` is a JSON object,
/// resolves the single member selected by its [`TagTree`] (mirroring
/// `bex_vm/src/package_baml/json/union.rs::tagged_member`).
///
/// Returns `None` when the union has no `@baml.json.Fallback` member or `node` is
/// not a JSON object.
pub(crate) fn select_tagged_union_member(
    w: &OSWorker,
    node: &JsonNode,
    members: &[JsonTy<'_>],
    type_args: &[RealizedTy<TypeHead>],
    aliased: bool,
) -> Option<Result<RealizedTy<TypeHead>, DecodeErr>> {
    let JsonNode::Object(obj_entries) = node else {
        return None;
    };
    let mut flat = Vec::new();
    let mut within = Vec::new();
    for &m in members {
        let realized = realize_json_ty(w, m, type_args);
        within.clear();
        flatten_union_members(w, &realized, &mut within, &mut flat);
    }

    let (fallback, fallback_literals) = flat.iter().find_map(|member| {
        let RealizedTy::Class(head, args) = member else {
            return None;
        };
        let cls_ref = unsafe { head.declaration().cast::<ClassObject>().as_ref() };
        if cls_ref.kind().contains(ClassKind::RUST)
            || !cls_ref.fields().iter().any(|f| f.attrs.json_fallback)
        {
            return None;
        }
        Some((
            member.clone(),
            class_literal_tags(w, cls_ref, args, aliased, false),
        ))
    })?;

    let mut tagged = Vec::new();
    let mut tags = Vec::new();
    let mut untagged = None;
    for member in &flat {
        if *member == fallback {
            continue;
        }
        within.clear();
        if member_fit(w, member, JsonKind::Object, &mut within).is_none() {
            continue;
        }
        match member {
            RealizedTy::Class(head, args) => {
                let cls_ref = unsafe { head.declaration().cast::<ClassObject>().as_ref() };
                if !cls_ref.kind().contains(ClassKind::RUST)
                    && !cls_ref.fields().iter().any(|f| f.attrs.json_fallback)
                {
                    tags.push(class_literal_tags(w, cls_ref, args, aliased, true));
                    tagged.push(member.clone());
                } else {
                    untagged = Some(member.clone());
                }
            }
            _ => untagged = Some(member.clone()),
        }
    }

    let tree = match untagged {
        Some(member) => Err(format!(
            "`{member}` has no literal field to tell it from the union's `@json.fallback` member"
        )),
        None => tag_tree(&tags, &fallback_literals).map_err(|untold| match untold {
            Untagged::NoTag => "the union's `@json.fallback` class has no literal field".into(),
            Untagged::Member(member) => format!(
                "`{}` lacks the tag of the union's `@json.fallback` class",
                tagged[member]
            ),
            Untagged::Overlap(first, second) => format!(
                "no literal field tells `{}` from `{}`",
                tagged[first], tagged[second]
            ),
        }),
    };

    let mut cursor = match &tree {
        Ok(t) => t,
        Err(msg) => return Some(Err(DecodeErr::new(msg.clone()))),
    };

    loop {
        let (key, arms) = match cursor {
            TagTree::Member(m_idx) => return Some(Ok(tagged[*m_idx].clone())),
            TagTree::Read { key, arms } => (key, arms),
        };
        let Some(value) = JsonNode::object_get(obj_entries, key) else {
            return Some(Err(DecodeErr::new(format!(
                "missing required field `{key}`"
            ))));
        };
        let mut next = None;
        for (lit, subtree) in arms {
            if literal_matches_node(value, lit) {
                next = Some(subtree);
                break;
            }
        }
        match next {
            Some(subtree) => cursor = subtree,
            None => {
                let mut kind = "";
                let mut fits = false;
                for lit in arms.iter().map(|(l, _)| l).chain(
                    fallback_literals
                        .iter()
                        .filter(|(k, _)| k == key)
                        .map(|(_, l)| l),
                ) {
                    let (lit_fits, lit_kind) = node_fits_literal_kind(value, lit);
                    fits |= lit_fits;
                    kind = lit_kind;
                }
                return Some(if fits {
                    Ok(fallback)
                } else {
                    Err(DecodeErr::new(format!("expected {kind}")).prepend_field(key))
                });
            }
        }
    }
}

/// Structurally picks the winning member index of a union (without running any
/// `FromJson` hooks), returning `Ok(idx)` on match or `Err(DecodeErr)` on failure.
pub(crate) unsafe fn select_union_member_structurally(
    worker: &mut OSWorker,
    node: &JsonNode,
    members: &[JsonTy<'_>],
    type_args: &[RealizedTy<TypeHead>],
    depth: usize,
    aliased: bool,
) -> Result<(usize, Value), DecodeErr> {
    if members.is_empty() {
        return Err(DecodeErr::new("empty union type"));
    }
    let order = rank_union_candidates(worker, node, members, type_args, aliased);
    let probe_opts = JsonReadOpts {
        aliased,
        skip_top_custom_hook: false,
        structural_only: true,
    };
    for idx in order {
        match unsafe {
            parse_json_node_depth_fast_inner(
                worker,
                node,
                members[idx],
                type_args,
                depth,
                0,
                probe_opts,
            )
        } {
            Ok(v) => return Ok((idx, v)),
            Err(FastDecodeErr::Decode(e)) => {
                let _ = worker.take_exception();
                if e.fatal {
                    return Err(e);
                }
            }
            Err(FastDecodeErr::NeedsResumable) => {
                unreachable!("structural_only probe never requests resumable dispatch")
            }
        }
    }
    Err(unsafe { format_union_mismatch_err(worker, node, members, type_args, depth, aliased) })
}

// ============================================================================
// Fast-Path Decode (`JsonNode` -> BAML `Value`)
// ============================================================================

/// Fast-path typed decode of a [`JsonNode`]; bails with [`FastDecodeErr::NeedsResumable`]
/// on the first encountered custom `FromJson` hook.
pub(crate) unsafe fn parse_json_node_fast(
    worker: &mut OSWorker,
    node: &JsonNode,
    ty: JsonTy<'_>,
    opts: JsonReadOpts,
) -> Result<Value, FastDecodeErr> {
    unsafe { parse_json_node_depth_fast(worker, node, ty, &[], 0, opts) }
}

/// Parses a JSON text string into a BAML [`Value`] conforming to `ty` (non-hooked fast path).
pub unsafe fn parse_json_value(
    worker: &mut OSWorker,
    raw: &str,
    ty: *const TypeObject,
) -> Result<Value, String> {
    let jty = unsafe { ty_from_ptr(ty) };
    match unsafe {
        crate::json_stream::parse_json_str_direct(worker, raw, jty, JsonReadOpts::default())
    } {
        Ok(v) => return Ok(v),
        Err(crate::json_stream::DirectParseErr::Parse(msg)) => return Err(msg),
        Err(crate::json_stream::DirectParseErr::Fallback) => {}
    }
    let node = crate::json_stream::parse_json_str_to_node(raw)?;
    match unsafe { parse_json_node_fast(worker, &node, jty, JsonReadOpts::default()) } {
        Ok(v) => Ok(v),
        Err(FastDecodeErr::Decode(e)) => Err(e.into_display_string()),
        Err(FastDecodeErr::NeedsResumable) => {
            Err("custom FromJson hook requires resumable dispatch".to_string())
        }
    }
}

/// Parses a JSON text string structurally into `ty` (non-hooked fast path).
pub unsafe fn parse_json_value_structural(
    worker: &mut OSWorker,
    raw: &str,
    ty: *const TypeObject,
) -> Result<Value, String> {
    let jty = unsafe { ty_from_ptr(ty) };
    let opts = JsonReadOpts {
        aliased: false,
        skip_top_custom_hook: true,
        structural_only: false,
    };
    match unsafe { crate::json_stream::parse_json_str_direct(worker, raw, jty, opts) } {
        Ok(v) => return Ok(v),
        Err(crate::json_stream::DirectParseErr::Parse(msg)) => return Err(msg),
        Err(crate::json_stream::DirectParseErr::Fallback) => {}
    }
    let node = crate::json_stream::parse_json_str_to_node(raw)?;
    match unsafe { parse_json_node_fast(worker, &node, jty, opts) } {
        Ok(v) => Ok(v),
        Err(FastDecodeErr::Decode(e)) => Err(e.into_display_string()),
        Err(FastDecodeErr::NeedsResumable) => {
            Err("custom FromJson hook requires resumable dispatch".to_string())
        }
    }
}

/// Parses a signed decimal integer string into a `BigInt`, enforcing
/// `baml_type::MAX_BIGINT_DECIMAL_DIGITS` and `baml_type::MAX_BIGINT_BITS`.
pub(crate) fn parse_decimal_bigint(text: &str) -> Option<BigInt> {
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
    let magnitude = BigInt::parse_bytes(digits.as_bytes(), 10)?;
    let value = if negative { -magnitude } else { magnitude };
    (value.bits() <= baml_type::MAX_BIGINT_BITS).then_some(value)
}

pub(crate) fn decode_bigint_node(node: &JsonNode) -> Option<BigInt> {
    match node {
        JsonNode::Int(i) => Some(BigInt::from(*i)),
        JsonNode::BigInt(bi) => Some(bi.clone()),
        JsonNode::String(s) => parse_decimal_bigint(s),
        _ => None,
    }
}

pub(crate) fn decode_literal_value(
    worker: &mut OSWorker,
    node: &JsonNode,
    lit: &Literal,
) -> Result<Value, DecodeErr> {
    match lit {
        Literal::Int(expected) => match node.as_i64() {
            Some(i) if i == *expected => Ok(Value::int(i)),
            _ => Err(DecodeErr::new(format!(
                "expected literal int `{expected}`, got {}",
                node.summary()
            ))),
        },
        Literal::Bool(expected) => match node.as_bool() {
            Some(b) if b == *expected => Ok(Value::boolean(b)),
            _ => Err(DecodeErr::new(format!(
                "expected literal bool `{expected}`, got {}",
                node.summary()
            ))),
        },
        Literal::Float(expected_str) => {
            let Ok(expected) = expected_str.parse::<f64>() else {
                return Err(DecodeErr::new(format!(
                    "invalid literal float `{expected_str}`"
                )));
            };
            match node.as_f64() {
                Some(f) if f == expected => Ok(Value::float(f)),
                _ => Err(DecodeErr::new(format!(
                    "expected literal float `{expected_str}`, got {}",
                    node.summary()
                ))),
            }
        }
        Literal::String(expected) => match node.as_str() {
            Some(s) if s == expected => Ok(worker.alloc_string_val(s)),
            _ => Err(DecodeErr::new(format!(
                "expected literal string \"{expected}\", got {}",
                node.summary()
            ))),
        },
        Literal::Bigint(expected) => match decode_bigint_node(node) {
            Some(actual) if actual == *expected => Ok(alloc_num_bigint(worker, &actual)),
            _ => Err(DecodeErr::new(format!(
                "expected literal bigint `{expected}`, got {}",
                node.summary()
            ))),
        },
    }
}

unsafe fn decode_class_fast(
    worker: &mut OSWorker,
    node: &JsonNode,
    class: ThinPtr<ClassObject>,
    child_type_args: &[RealizedTy<TypeHead>],
    depth: usize,
    opts: JsonReadOpts,
) -> Result<Value, FastDecodeErr> {
    let cls_ref = unsafe { class.as_ref() };

    if !opts.skip_top_custom_hook
        && !opts.structural_only
        && unsafe { resolve_custom_from_json_hook(worker, class, child_type_args) }.is_some()
    {
        return Err(FastDecodeErr::NeedsResumable);
    }

    if cls_ref.kind().contains(ClassKind::RUST) {
        return Err(DecodeErr::new(format!(
            "cannot decode JSON into native class `{}`",
            &**cls_ref.name()
        ))
        .into());
    }

    let JsonNode::Object(obj_entries) = node else {
        return Err(DecodeErr::new(format!(
            "expected JSON object for class `{}`, got {}",
            &**cls_ref.name(),
            node.summary()
        ))
        .into());
    };

    let ta_count = usize::from(*cls_ref.type_args());
    let fields = cls_ref.fields();
    let is_fallback_cls = fields.iter().any(|f| f.attrs.json_fallback);
    let has_flatten_field = fields.iter().any(|f| f.attrs.json_flatten);

    let mark = worker.root_mark();
    let inst = unsafe { worker.alloc_instance_val(class) };
    let r_inst = worker.push_root(inst);
    store_class_type_args(worker, r_inst, ta_count, child_type_args);

    let child_opts = JsonReadOpts {
        aliased: opts.aliased,
        skip_top_custom_hook: false,
        structural_only: opts.structural_only,
    };

    if is_fallback_cls {
        for (i, field) in fields.iter().enumerate() {
            let field_val = if field.attrs.json_fallback {
                node.to_baml_json(worker)
            } else {
                let realized_fty =
                    realize_json_ty(worker, JsonTy::Template(&field.ty), child_type_args);
                let mut within = Vec::new();
                let Some(empty_val) = empty_value_for_ty(worker, &realized_fty, &mut within) else {
                    worker.pop_roots_to(mark);
                    return Err(DecodeErr::new(format!(
                        "fallback class `{}` field `{}` has no default value",
                        &**cls_ref.name(),
                        &*field.name
                    ))
                    .into());
                };
                empty_val
            };
            let cur_raw = value_as_raw_ptr(worker.get_root(r_inst));
            worker.heap().store_slot(
                worker.no_gc(),
                unsafe { &*instance_slots_ptr(cur_raw).add(ta_count + i) },
                field_val,
            );
        }
        let out = worker.get_root(r_inst);
        worker.pop_roots_to(mark);
        return Ok(out);
    }

    let claimed_keys: Vec<&str> = if has_flatten_field {
        fields
            .iter()
            .filter(|f| !(f.attrs.json_flatten || (opts.aliased && f.attrs.skip)))
            .map(|f| field_json_key(f, opts.aliased))
            .collect()
    } else {
        Vec::new()
    };

    for (i, field) in fields.iter().enumerate() {
        let field_ty = JsonTy::Template(&field.ty);
        if field.attrs.json_flatten {
            let unclaimed: Vec<(String, JsonNode)> = obj_entries
                .iter()
                .filter(|(k, _)| !claimed_keys.contains(&k.as_str()))
                .cloned()
                .collect();
            let flat_map = JsonNode::Object(unclaimed).to_baml_json(worker);
            let cur_raw = value_as_raw_ptr(worker.get_root(r_inst));
            worker.heap().store_slot(
                worker.no_gc(),
                unsafe { &*instance_slots_ptr(cur_raw).add(ta_count + i) },
                flat_map,
            );
            continue;
        }
        if opts.aliased && field.attrs.skip {
            let realized_fty = realize_json_ty(worker, field_ty, child_type_args);
            let mut within = Vec::new();
            let Some(empty_val) = empty_value_for_ty(worker, &realized_fty, &mut within) else {
                let cls_head =
                    unsafe { TypeHead::new(*cls_ref.type_tag(), class.cast::<Object>()) };
                worker.pop_roots_to(mark);
                return Err(DecodeErr::new(format!(
                    "field `{}.{}` is `@sap.Skip`, so JSON leaves it out, and its type has no empty value to hold",
                    cls_head.head_display_name(),
                    &*field.name
                ))
                .prepend_field(&field.name)
                .into());
            };
            let cur_raw = value_as_raw_ptr(worker.get_root(r_inst));
            worker.heap().store_slot(
                worker.no_gc(),
                unsafe { &*instance_slots_ptr(cur_raw).add(ta_count + i) },
                empty_val,
            );
            continue;
        }

        let lookup_name = field_json_key(field, opts.aliased);
        let field_val = if let Some(field_node) = JsonNode::object_get(obj_entries, lookup_name) {
            match unsafe {
                parse_json_node_depth_fast_inner(
                    worker,
                    field_node,
                    field_ty,
                    child_type_args,
                    depth + 1,
                    0,
                    child_opts,
                )
            } {
                Ok(v) => v,
                Err(FastDecodeErr::Decode(e)) => {
                    worker.pop_roots_to(mark);
                    return Err(FastDecodeErr::Decode(e.prepend_field(lookup_name)));
                }
                Err(FastDecodeErr::NeedsResumable) => {
                    worker.pop_roots_to(mark);
                    return Err(FastDecodeErr::NeedsResumable);
                }
            }
        } else if ty_accepts_null(worker, field_ty, child_type_args) {
            Value::NULL
        } else {
            worker.pop_roots_to(mark);
            return Err(DecodeErr::new(format!("missing required field `{lookup_name}`")).into());
        };

        let cur_raw = value_as_raw_ptr(worker.get_root(r_inst));
        worker.heap().store_slot(
            worker.no_gc(),
            unsafe { &*instance_slots_ptr(cur_raw).add(ta_count + i) },
            field_val,
        );
    }

    let out = worker.get_root(r_inst);
    worker.pop_roots_to(mark);
    Ok(out)
}

unsafe fn decode_array_fast(
    worker: &mut OSWorker,
    node: &JsonNode,
    elem_ty: JsonTy<'_>,
    type_args: &[RealizedTy<TypeHead>],
    depth: usize,
    opts: JsonReadOpts,
) -> Result<Value, FastDecodeErr> {
    let JsonNode::Array(items) = node else {
        return Err(DecodeErr::new(format!("expected JSON array, got {}", node.summary())).into());
    };

    let mark = worker.root_mark();
    let elem_ty_ptr = realize_json_ty_to_type_ptr(worker, elem_ty, type_args);
    let arr = worker.alloc_array_val(items.len(), elem_ty_ptr);
    let r_arr = worker.push_root(arr);
    let child_opts = JsonReadOpts {
        aliased: opts.aliased,
        skip_top_custom_hook: false,
        structural_only: opts.structural_only,
    };

    for (i, item) in items.iter().enumerate() {
        let elem = match unsafe {
            parse_json_node_depth_fast_inner(
                worker,
                item,
                elem_ty,
                type_args,
                depth + 1,
                0,
                child_opts,
            )
        } {
            Ok(v) => v,
            Err(FastDecodeErr::Decode(e)) => {
                worker.pop_roots_to(mark);
                return Err(FastDecodeErr::Decode(e.prepend_index(i)));
            }
            Err(FastDecodeErr::NeedsResumable) => {
                worker.pop_roots_to(mark);
                return Err(FastDecodeErr::NeedsResumable);
            }
        };
        let cur_arr = worker.get_root(r_arr);
        unsafe { array_push(worker, cur_arr, elem) };
    }

    let out = worker.get_root(r_arr);
    worker.pop_roots_to(mark);
    Ok(out)
}

unsafe fn decode_map_fast(
    worker: &mut OSWorker,
    node: &JsonNode,
    key_ty: JsonTy<'_>,
    val_ty: JsonTy<'_>,
    type_args: &[RealizedTy<TypeHead>],
    depth: usize,
    opts: JsonReadOpts,
) -> Result<Value, FastDecodeErr> {
    check_map_key_type_decodable(worker, key_ty, type_args)?;
    let JsonNode::Object(entries) = node else {
        return Err(DecodeErr::new(format!(
            "expected JSON object for map, got {}",
            node.summary()
        ))
        .into());
    };

    let mark = worker.root_mark();
    let map = alloc_typed_map(worker, entries.len(), key_ty, val_ty, type_args);
    let r_map = worker.push_root(map);
    let child_opts = JsonReadOpts {
        aliased: opts.aliased,
        skip_top_custom_hook: false,
        structural_only: opts.structural_only,
    };

    for (k, v) in entries {
        let key_val =
            match unsafe { parse_json_map_key(worker, k, key_ty, type_args, opts.aliased) } {
                Ok(kv) => kv,
                Err(e) => {
                    worker.pop_roots_to(mark);
                    return Err(DecodeErr::new(e).prepend_key(k).into());
                }
            };
        let r_key = worker.push_root(key_val);

        let val_val = match unsafe {
            parse_json_node_depth_fast_inner(worker, v, val_ty, type_args, depth + 1, 0, child_opts)
        } {
            Ok(vv) => vv,
            Err(FastDecodeErr::Decode(e)) => {
                worker.pop_roots_to(mark);
                return Err(FastDecodeErr::Decode(e.prepend_key(k)));
            }
            Err(FastDecodeErr::NeedsResumable) => {
                worker.pop_roots_to(mark);
                return Err(FastDecodeErr::NeedsResumable);
            }
        };
        let cur_map = worker.get_root(r_map);
        let cur_key = worker.get_root(r_key);
        unsafe { map_set(worker, cur_map, cur_key, val_val) };
        if let Some((exc, _)) = worker.take_exception() {
            let msg = unsafe { crate::ops::format_value_fast(worker, exc, false) }
                .unwrap_or_else(|_| "map key insertion failed".to_string());
            worker.pop_roots_to(mark);
            return Err(DecodeErr::new(msg).prepend_key(k).into());
        }
        worker.pop_roots_to(r_map + 1);
    }

    let out = worker.get_root(r_map);
    worker.pop_roots_to(mark);
    Ok(out)
}

unsafe fn decode_tuple_fast(
    worker: &mut OSWorker,
    node: &JsonNode,
    elem_tys: &[JsonTy<'_>],
    type_args: &[RealizedTy<TypeHead>],
    depth: usize,
    opts: JsonReadOpts,
) -> Result<Value, FastDecodeErr> {
    let JsonNode::Array(items) = node else {
        return Err(DecodeErr::new(format!(
            "expected JSON array for tuple, got {}",
            node.summary()
        ))
        .into());
    };
    if items.len() != elem_tys.len() {
        return Err(DecodeErr::new(format!(
            "tuple length mismatch: expected {}, got {}",
            elem_tys.len(),
            items.len()
        ))
        .into());
    }
    let mark = worker.root_mark();
    let child_opts = JsonReadOpts {
        aliased: opts.aliased,
        skip_top_custom_hook: false,
        structural_only: opts.structural_only,
    };
    let mut elem_roots = Vec::with_capacity(elem_tys.len());
    for (i, (item, &elem_ty)) in items.iter().zip(elem_tys.iter()).enumerate() {
        let v = match unsafe {
            parse_json_node_depth_fast_inner(
                worker,
                item,
                elem_ty,
                type_args,
                depth + 1,
                0,
                child_opts,
            )
        } {
            Ok(v) => v,
            Err(FastDecodeErr::Decode(e)) => {
                worker.pop_roots_to(mark);
                return Err(FastDecodeErr::Decode(e.prepend_index(i)));
            }
            Err(FastDecodeErr::NeedsResumable) => {
                worker.pop_roots_to(mark);
                return Err(FastDecodeErr::NeedsResumable);
            }
        };
        elem_roots.push(worker.push_root(v));
    }
    let tup = alloc_typed_tuple_from_roots(worker, &elem_roots, elem_tys, type_args, |w, r| {
        w.get_root(r)
    });
    worker.pop_roots_to(mark);
    Ok(tup)
}

unsafe fn decode_union_fast(
    worker: &mut OSWorker,
    node: &JsonNode,
    members: &[JsonTy<'_>],
    type_args: &[RealizedTy<TypeHead>],
    depth: usize,
    alias_steps: usize,
    opts: JsonReadOpts,
) -> Result<Value, FastDecodeErr> {
    if members.is_empty() {
        return Err(DecodeErr::new("empty union type").into());
    }
    if node.is_null()
        && members
            .iter()
            .any(|&m| ty_accepts_null(worker, m, type_args))
    {
        return Ok(Value::NULL);
    }
    let child_opts = JsonReadOpts {
        aliased: opts.aliased,
        skip_top_custom_hook: false,
        structural_only: opts.structural_only,
    };
    let non_null: Vec<JsonTy<'_>> = members
        .iter()
        .copied()
        .filter(|&m| !ty_is_null(m, type_args))
        .collect();
    if non_null.len() == 1 && non_null.len() < members.len() {
        return unsafe {
            parse_json_node_depth_fast_inner(
                worker,
                node,
                non_null[0],
                type_args,
                depth,
                alias_steps,
                child_opts,
            )
        };
    }

    if let Some(tagged_res) =
        select_tagged_union_member(worker, node, members, type_args, opts.aliased)
    {
        let chosen_ty = tagged_res?;
        return unsafe {
            parse_json_node_depth_fast_inner(
                worker,
                node,
                JsonTy::Realized(&chosen_ty),
                &[],
                depth,
                alias_steps,
                child_opts,
            )
        };
    }

    let (chosen_idx, structural_val) = unsafe {
        select_union_member_structurally(worker, node, members, type_args, depth, opts.aliased)
    }?;
    if !opts.structural_only && type_reaches_from_json_hook(worker, members[chosen_idx], type_args)
    {
        return unsafe {
            parse_json_node_depth_fast_inner(
                worker,
                node,
                members[chosen_idx],
                type_args,
                depth,
                alias_steps,
                JsonReadOpts {
                    aliased: opts.aliased,
                    skip_top_custom_hook: false,
                    structural_only: false,
                },
            )
        };
    }
    Ok(structural_val)
}

pub(crate) unsafe fn parse_json_node_depth_fast(
    worker: &mut OSWorker,
    node: &JsonNode,
    ty: JsonTy<'_>,
    type_args: &[RealizedTy<TypeHead>],
    depth: usize,
    opts: JsonReadOpts,
) -> Result<Value, FastDecodeErr> {
    unsafe { parse_json_node_depth_fast_inner(worker, node, ty, type_args, depth, 0, opts) }
}

unsafe fn parse_json_node_depth_fast_inner(
    worker: &mut OSWorker,
    node: &JsonNode,
    ty: JsonTy<'_>,
    type_args: &[RealizedTy<TypeHead>],
    depth: usize,
    alias_steps: usize,
    opts: JsonReadOpts,
) -> Result<Value, FastDecodeErr> {
    if depth > MAX_RECURSION_DEPTH {
        return Err(DecodeErr::fatal(MAX_NESTING_MSG).into());
    }
    if alias_steps >= MAX_ALIAS_STEPS {
        return Err(DecodeErr::fatal(MAX_NESTING_MSG).into());
    }

    match ty {
        JsonTy::Dynamic => Ok(node.to_baml_json(worker)),
        JsonTy::Realized(rty) => match rty {
            RealizedTy::Unknown => Ok(node.to_baml_json(worker)),
            RealizedTy::Never => Err(DecodeErr::new("cannot parse value of type `never`").into()),
            RealizedTy::Null => match node {
                JsonNode::Null => Ok(Value::NULL),
                _ => Err(DecodeErr::new("expected null").into()),
            },
            RealizedTy::Bool => match node.as_bool() {
                Some(b) => Ok(Value::boolean(b)),
                None => Err(DecodeErr::new("expected boolean").into()),
            },
            RealizedTy::Int => match node {
                JsonNode::Int(i) => Ok(Value::int(*i)),
                JsonNode::BigInt(bi) => i64::try_from(bi)
                    .map(Value::int)
                    .map_err(|_| DecodeErr::new("expected integer").into()),
                _ => Err(DecodeErr::new("expected integer").into()),
            },
            RealizedTy::Bigint => decode_bigint_node(node)
                .map(|bi| alloc_num_bigint(worker, &bi))
                .ok_or_else(|| DecodeErr::new("expected bigint").into()),
            RealizedTy::Float => node
                .as_f64()
                .map(Value::float)
                .ok_or_else(|| DecodeErr::new("expected number").into()),
            RealizedTy::String => match node.as_str() {
                Some(s) => Ok(worker.alloc_string_val(s)),
                None => Err(DecodeErr::new("expected string").into()),
            },
            RealizedTy::Literal(lit, _) => Ok(decode_literal_value(worker, node, lit)?),
            RealizedTy::Union(members) => {
                let m: Vec<JsonTy<'_>> = members.iter().map(JsonTy::Realized).collect();
                unsafe { decode_union_fast(worker, node, &m, type_args, depth, alias_steps, opts) }
            }
            RealizedTy::List(elem) => unsafe {
                decode_array_fast(worker, node, JsonTy::Realized(elem), type_args, depth, opts)
            },
            RealizedTy::Map { key, value } => unsafe {
                decode_map_fast(
                    worker,
                    node,
                    JsonTy::Realized(key),
                    JsonTy::Realized(value),
                    type_args,
                    depth,
                    opts,
                )
            },
            RealizedTy::Tuple(elems) => {
                let et: Vec<JsonTy<'_>> = elems.iter().map(JsonTy::Realized).collect();
                unsafe { decode_tuple_fast(worker, node, &et, type_args, depth, opts) }
            }
            RealizedTy::Enum(head) => {
                let en = unsafe { head.declaration().cast::<EnumObject>() };
                if !opts.skip_top_custom_hook
                    && !opts.structural_only
                    && unsafe { resolve_custom_enum_from_json_hook(worker, en) }.is_some()
                {
                    return Err(FastDecodeErr::NeedsResumable);
                }
                let Some(s) = node.as_str() else {
                    return Err(DecodeErr::new("expected string").into());
                };
                Ok(unsafe { parse_enum_variant_str(en, s, opts.aliased) }
                    .map_err(DecodeErr::new)?)
            }
            RealizedTy::EnumVariant(head, variant_name) => {
                let Some(s) = node.as_str() else {
                    return Err(DecodeErr::new("expected string").into());
                };
                let en = unsafe { head.declaration().cast::<EnumObject>() };
                let val = unsafe { parse_enum_variant_str(en, s, opts.aliased) }
                    .map_err(DecodeErr::new)?;
                let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
                if unsafe { &*(*ev).name } == variant_name.as_str() {
                    Ok(val)
                } else {
                    Err(DecodeErr::new(format!(
                        "expected enum variant `{variant_name}`, got {}",
                        node.summary()
                    ))
                    .into())
                }
            }
            RealizedTy::Class(head, args) => {
                let class = unsafe { head.declaration().cast::<ClassObject>() };
                unsafe { decode_class_fast(worker, node, class, args, depth, opts) }
            }
            RealizedTy::TypeAlias(head) => {
                if json_alias_head(worker).is_some_and(|jh| jh == *head) {
                    return Ok(node.to_baml_json(worker));
                }
                let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
                unsafe {
                    parse_json_node_depth_fast_inner(
                        worker,
                        node,
                        JsonTy::Realized(&alias.definition),
                        &[],
                        depth,
                        alias_steps + 1,
                        opts,
                    )
                }
            }
            other => Err(DecodeErr::new(format!("cannot parse JSON into type `{other:?}`")).into()),
        },
        JsonTy::Template(tt) => match tt {
            TyTemplate::Unknown => Ok(node.to_baml_json(worker)),
            TyTemplate::Never => Err(DecodeErr::new("cannot parse value of type `never`").into()),
            TyTemplate::Null => match node {
                JsonNode::Null => Ok(Value::NULL),
                _ => Err(DecodeErr::new("expected null").into()),
            },
            TyTemplate::Bool => match node.as_bool() {
                Some(b) => Ok(Value::boolean(b)),
                None => Err(DecodeErr::new("expected boolean").into()),
            },
            TyTemplate::Int => match node {
                JsonNode::Int(i) => Ok(Value::int(*i)),
                JsonNode::BigInt(bi) => i64::try_from(bi)
                    .map(Value::int)
                    .map_err(|_| DecodeErr::new("expected integer").into()),
                _ => Err(DecodeErr::new("expected integer").into()),
            },
            TyTemplate::Bigint => decode_bigint_node(node)
                .map(|bi| alloc_num_bigint(worker, &bi))
                .ok_or_else(|| DecodeErr::new("expected bigint").into()),
            TyTemplate::Float => node
                .as_f64()
                .map(Value::float)
                .ok_or_else(|| DecodeErr::new("expected number").into()),
            TyTemplate::String => match node.as_str() {
                Some(s) => Ok(worker.alloc_string_val(s)),
                None => Err(DecodeErr::new("expected string").into()),
            },
            TyTemplate::Literal(lit, _) => Ok(decode_literal_value(worker, node, lit)?),
            TyTemplate::TypeArgRef(idx) => {
                let resolved = type_args
                    .get(*idx as usize)
                    .map_or(JsonTy::Dynamic, JsonTy::Realized);
                unsafe {
                    parse_json_node_depth_fast_inner(
                        worker,
                        node,
                        resolved,
                        &[],
                        depth,
                        alias_steps + 1,
                        opts,
                    )
                }
            }
            TyTemplate::Union(members) => {
                let m: Vec<JsonTy<'_>> = members.iter().map(JsonTy::Template).collect();
                unsafe { decode_union_fast(worker, node, &m, type_args, depth, alias_steps, opts) }
            }
            TyTemplate::List(elem) => unsafe {
                decode_array_fast(worker, node, JsonTy::Template(elem), type_args, depth, opts)
            },
            TyTemplate::Map { key, value } => unsafe {
                decode_map_fast(
                    worker,
                    node,
                    JsonTy::Template(key),
                    JsonTy::Template(value),
                    type_args,
                    depth,
                    opts,
                )
            },
            TyTemplate::Tuple(elems) => {
                let et: Vec<JsonTy<'_>> = elems.iter().map(JsonTy::Template).collect();
                unsafe { decode_tuple_fast(worker, node, &et, type_args, depth, opts) }
            }
            TyTemplate::Enum(head) => {
                let en = unsafe { head.declaration().cast::<EnumObject>() };
                if !opts.skip_top_custom_hook
                    && !opts.structural_only
                    && unsafe { resolve_custom_enum_from_json_hook(worker, en) }.is_some()
                {
                    return Err(FastDecodeErr::NeedsResumable);
                }
                let Some(s) = node.as_str() else {
                    return Err(DecodeErr::new("expected string").into());
                };
                Ok(unsafe { parse_enum_variant_str(en, s, opts.aliased) }
                    .map_err(DecodeErr::new)?)
            }
            TyTemplate::EnumVariant(head, variant_name) => {
                let Some(s) = node.as_str() else {
                    return Err(DecodeErr::new("expected string").into());
                };
                let en = unsafe { head.declaration().cast::<EnumObject>() };
                let val = unsafe { parse_enum_variant_str(en, s, opts.aliased) }
                    .map_err(DecodeErr::new)?;
                let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
                if unsafe { &*(*ev).name } == variant_name.as_str() {
                    Ok(val)
                } else {
                    Err(DecodeErr::new(format!(
                        "expected enum variant `{variant_name}`, got {}",
                        node.summary()
                    ))
                    .into())
                }
            }
            TyTemplate::Class(head, args) => {
                let class = unsafe { head.declaration().cast::<ClassObject>() };
                let child_args: Vec<RealizedTy<TypeHead>> = args
                    .iter()
                    .map(|a| realize_json_ty(worker, JsonTy::Template(a), type_args))
                    .collect();
                unsafe { decode_class_fast(worker, node, class, &child_args, depth, opts) }
            }
            TyTemplate::TypeAlias(head) => {
                if json_alias_head(worker).is_some_and(|jh| jh == *head) {
                    return Ok(node.to_baml_json(worker));
                }
                let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
                unsafe {
                    parse_json_node_depth_fast_inner(
                        worker,
                        node,
                        JsonTy::Realized(&alias.definition),
                        &[],
                        depth,
                        alias_steps + 1,
                        opts,
                    )
                }
            }
            other => Err(DecodeErr::new(format!("cannot parse JSON into type `{other:?}`")).into()),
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
                    "map key does not match declared key type: expected literal string key \"{expected}\", got \"{key}\""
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

pub(crate) unsafe fn parse_json_map_key(
    worker: &mut OSWorker,
    key: &str,
    key_ty: JsonTy<'_>,
    type_args: &[RealizedTy<TypeHead>],
    aliased: bool,
) -> Result<Value, String> {
    let realized = realize_json_ty(worker, key_ty, type_args);
    let mut within = Vec::new();
    parse_json_map_key_realized(worker, key, &realized, aliased, &mut within)
}

fn parse_json_map_key_realized(
    worker: &mut OSWorker,
    key: &str,
    key_ty: &RealizedTy<TypeHead>,
    aliased: bool,
    within: &mut Vec<usize>,
) -> Result<Value, String> {
    match key_ty {
        RealizedTy::String | RealizedTy::Unknown => Ok(worker.alloc_string_val(key)),
        RealizedTy::Enum(head) => {
            let en = unsafe { head.declaration().cast::<EnumObject>() };
            unsafe { parse_enum_variant_str(en, key, aliased) }
        }
        RealizedTy::EnumVariant(head, expected_variant) => {
            let en = unsafe { head.declaration().cast::<EnumObject>() };
            let val = unsafe { parse_enum_variant_str(en, key, aliased) }?;
            let ev = unsafe { &*value_as_raw_ptr(val).cast::<EnumVariantObject>() };
            if &*ev.name == expected_variant.as_str() {
                Ok(val)
            } else {
                Err(format!(
                    "expected enum variant `{expected_variant}`, got `{key}`"
                ))
            }
        }
        RealizedTy::Int => key
            .parse::<i64>()
            .map(Value::int)
            .map_err(|e| format!("expected integer map key: {e}")),
        RealizedTy::Bigint => parse_decimal_bigint(key)
            .map(|bi| alloc_num_bigint(worker, &bi))
            .ok_or_else(|| format!("expected bigint map key, got `{key}`")),
        RealizedTy::Bool => match key {
            "true" => Ok(Value::boolean(true)),
            "false" => Ok(Value::boolean(false)),
            _ => Err(format!(
                "expected boolean map key (`true`/`false`), got `{key}`"
            )),
        },
        RealizedTy::Literal(lit, _) => parse_literal_map_key(worker, key, lit),
        RealizedTy::TypeAlias(head) => {
            let addr = head.declaration().addr().as_ptr() as usize;
            if within.contains(&addr) {
                return Err("cyclic type alias in JSON map key".to_string());
            }
            let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
            within.push(addr);
            let res = parse_json_map_key_realized(worker, key, &alias.definition, aliased, within);
            within.pop();
            res
        }
        RealizedTy::Union(members) => {
            if members.is_empty() {
                return Err("empty union map key type".to_string());
            }
            let mut last_err = String::new();
            for m in members {
                match parse_json_map_key_realized(worker, key, m, aliased, within) {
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

/// If `exc` is already an instance of `baml.json.DecodeError`, extracts its `(message, path)`.
pub(crate) unsafe fn extract_decode_error_instance(
    worker: &OSWorker,
    exc: Value,
) -> Option<DecodeErr> {
    if unsafe { value_layout(exc) } != Some(ObjectLayout::Instance) {
        return None;
    }
    let decode_cls = worker
        .runtime()
        .well_known_class(WellKnownClass::JsonDecodeError)?;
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
    Some(DecodeErr {
        message,
        path,
        fatal: false,
    })
}

/// Resolves an enum variant by its JSON key under `aliased` naming (`NB-23`).
pub unsafe fn parse_enum_variant_str(
    en: ThinPtr<EnumObject>,
    text: &str,
    aliased: bool,
) -> Result<Value, String> {
    let en_ref = unsafe { en.as_ref() };
    for &vptr in en_ref.variants() {
        let v = unsafe { &*vptr.as_ref() };
        if aliased && v.attrs.skip {
            continue;
        }
        if enum_variant_json_key(v, aliased) == text {
            return Ok(unsafe { enum_variant_to_value(vptr) });
        }
    }
    Err(format!(
        "unknown variant `{text}` for enum `{}`",
        &**en_ref.name()
    ))
}

pub(crate) fn ty_is_null(ty: JsonTy<'_>, type_args: &[RealizedTy<TypeHead>]) -> bool {
    match ty {
        JsonTy::Realized(RealizedTy::Null) | JsonTy::Template(TyTemplate::Null) => true,
        JsonTy::Template(TyTemplate::TypeArgRef(idx)) => type_args
            .get(*idx as usize)
            .is_some_and(RealizedTy::is_null),
        _ => false,
    }
}

pub(crate) fn ty_accepts_null(
    w: &OSWorker,
    ty: JsonTy<'_>,
    type_args: &[RealizedTy<TypeHead>],
) -> bool {
    let mut within = Vec::new();
    ty_accepts_null_inner(w, ty, type_args, &mut within)
}

fn ty_accepts_null_inner(
    w: &OSWorker,
    ty: JsonTy<'_>,
    type_args: &[RealizedTy<TypeHead>],
    within: &mut Vec<usize>,
) -> bool {
    match ty {
        JsonTy::Dynamic => true,
        JsonTy::Realized(rty) => match rty {
            RealizedTy::Null | RealizedTy::Unknown => true,
            RealizedTy::TypeAlias(head) => {
                if json_alias_head(w).is_some_and(|jh| jh == *head) {
                    return true;
                }
                let addr = head.declaration().addr().as_ptr() as usize;
                if within.contains(&addr) {
                    return false;
                }
                let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
                within.push(addr);
                let ok = ty_accepts_null_inner(w, JsonTy::Realized(&alias.definition), &[], within);
                within.pop();
                ok
            }
            RealizedTy::Union(members) => members
                .iter()
                .any(|m| ty_accepts_null_inner(w, JsonTy::Realized(m), type_args, within)),
            _ => false,
        },
        JsonTy::Template(tt) => match tt {
            TyTemplate::Null | TyTemplate::Unknown => true,
            TyTemplate::TypeArgRef(idx) => type_args
                .get(*idx as usize)
                .is_none_or(|t| ty_accepts_null_inner(w, JsonTy::Realized(t), &[], within)),
            TyTemplate::TypeAlias(head) => {
                if json_alias_head(w).is_some_and(|jh| jh == *head) {
                    return true;
                }
                let addr = head.declaration().addr().as_ptr() as usize;
                if within.contains(&addr) {
                    return false;
                }
                let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
                within.push(addr);
                let ok = ty_accepts_null_inner(w, JsonTy::Realized(&alias.definition), &[], within);
                within.pop();
                ok
            }
            TyTemplate::Union(members) => members
                .iter()
                .any(|m| ty_accepts_null_inner(w, JsonTy::Template(m), type_args, within)),
            _ => false,
        },
    }
}

// ============================================================================
// Fast-Path Encode (BAML `Value` -> `JsonNode`)
// ============================================================================

/// Fast-path BAML [`Value`] -> [`JsonNode`] conversion; bails with
/// [`FastSerializeErr::NeedsResumable`] on the first custom `ToJson` hook.
pub(crate) unsafe fn value_to_json_node_fast(
    worker: &mut OSWorker,
    val: Value,
    opts: JsonWriteOpts,
) -> Result<JsonNode, FastSerializeErr> {
    unsafe { value_to_json_node_with_active_fast(worker, val, &[], opts) }
}

/// Serializes a BAML [`Value`] into a compact JSON string (non-hooked fast path).
pub unsafe fn stringify_json_value(
    worker: &mut OSWorker,
    val: Value,
    _ty: *const TypeObject,
) -> Result<String, String> {
    let opts = JsonWriteOpts {
        reject_non_finite: true,
        ..JsonWriteOpts::default()
    };
    match unsafe { value_to_json_node_fast(worker, val, opts) } {
        Ok(node) => node
            .write_json_text("")
            .map_err(SerializeErr::into_display_string),
        Err(FastSerializeErr::Serialize(e)) => Err(e.into_display_string()),
        Err(FastSerializeErr::NeedsResumable) => {
            Err("custom ToJson hook requires resumable dispatch".to_string())
        }
    }
}

/// Serializes a BAML [`Value`] structurally into a compact JSON string (non-hooked fast path).
pub unsafe fn stringify_json_value_structural(
    worker: &mut OSWorker,
    val: Value,
    _ty: *const TypeObject,
) -> Result<String, String> {
    let opts = JsonWriteOpts {
        aliased: false,
        omit_nulls: false,
        skip_top_custom_hook: true,
        reject_non_finite: true,
    };
    match unsafe { value_to_json_node_fast(worker, val, opts) } {
        Ok(node) => node
            .write_json_text("")
            .map_err(SerializeErr::into_display_string),
        Err(FastSerializeErr::Serialize(e)) => Err(e.into_display_string()),
        Err(FastSerializeErr::NeedsResumable) => {
            Err("custom ToJson hook requires resumable dispatch".to_string())
        }
    }
}

fn key_ty_is_decodable(ty: &RealizedTy<TypeHead>, within: &mut Vec<usize>) -> bool {
    match ty {
        RealizedTy::String
        | RealizedTy::Unknown
        | RealizedTy::Never
        | RealizedTy::Int
        | RealizedTy::Bigint
        | RealizedTy::Bool
        | RealizedTy::Enum(_)
        | RealizedTy::EnumVariant(..)
        | RealizedTy::Literal(
            Literal::String(_) | Literal::Int(_) | Literal::Bigint(_) | Literal::Bool(_),
            _,
        ) => true,
        RealizedTy::TypeAlias(head) => {
            let addr = head.declaration().addr().as_ptr() as usize;
            if within.contains(&addr) {
                return false;
            }
            let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
            within.push(addr);
            let ok = key_ty_is_decodable(&alias.definition, within);
            within.pop();
            ok
        }
        RealizedTy::Union(members) => {
            !members.is_empty() && members.iter().all(|m| key_ty_is_decodable(m, within))
        }
        _ => false,
    }
}

/// Returns `Err(DecodeErr)` if a map target's key type cannot hold JSON object keys
/// (`string`, `int`, `bigint`, `bool`, `enum`, or literals thereof), even when decoding `{}`.
pub(crate) fn check_map_key_type_decodable(
    worker: &OSWorker,
    key_ty: JsonTy<'_>,
    type_args: &[RealizedTy<TypeHead>],
) -> Result<(), DecodeErr> {
    let realized = realize_json_ty(worker, key_ty, type_args);
    let mut within = Vec::new();
    if !key_ty_is_decodable(&realized, &mut within) {
        return Err(DecodeErr::new(
            "JSON object keys must be string, int, bigint, bool, or enum",
        ));
    }
    Ok(())
}

fn key_ty_is_serializable(ty: &RealizedTy<TypeHead>, within: &mut Vec<usize>) -> bool {
    match ty {
        RealizedTy::String
        | RealizedTy::Unknown
        | RealizedTy::Never
        | RealizedTy::Int
        | RealizedTy::Bigint
        | RealizedTy::Bool
        | RealizedTy::Enum(_)
        | RealizedTy::EnumVariant(..)
        | RealizedTy::Literal(
            Literal::String(_) | Literal::Int(_) | Literal::Bigint(_) | Literal::Bool(_),
            _,
        ) => true,
        RealizedTy::TypeAlias(head) => {
            let addr = head.declaration().addr().as_ptr() as usize;
            if within.contains(&addr) {
                return false;
            }
            let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
            within.push(addr);
            let ok = key_ty_is_serializable(&alias.definition, within);
            within.pop();
            ok
        }
        RealizedTy::Union(members) => members.iter().any(|m| key_ty_is_serializable(m, within)),
        _ => false,
    }
}

/// Returns `Err(SerializeErr)` if a map's static key type cannot hold JSON object keys
/// (e.g. `map<float, string>`, `map<KeyClass, string>`, `map<int[], string>`),
/// even when the map is empty.
pub(crate) fn check_map_key_type_serializable(
    w: &OSWorker,
    map_ptr: *const MapObject,
) -> Result<(), SerializeErr> {
    let key_ty = unsafe { (*map_ptr).key_ty };
    let sentinels = w.sentinels();
    if key_ty == sentinels.string_type
        || key_ty == sentinels.unknown_type
        || key_ty == sentinels.int_type
        || key_ty == sentinels.bigint_type
        || key_ty == sentinels.bool_type
    {
        return Ok(());
    }
    let key_ty_ref = unsafe { key_ty.as_ref() };
    let mut within = Vec::new();
    if !key_ty_is_serializable(&key_ty_ref.ty, &mut within) {
        return Err(SerializeErr::new(
            "map_key",
            "JSON object keys must be string, int, bigint, bool, or enum",
        ));
    }
    Ok(())
}

/// Encodes a single map key `Value` into a JSON object key string (`string`, `int`,
/// `bigint`, `bool`, or `enum`), respecting enum variant naming and rejecting
/// `@sap.Skip` variants under `Naming.Aliased`.
pub(crate) unsafe fn encode_map_key_str(key: Value, aliased: bool) -> Result<String, SerializeErr> {
    let key = unwrap_cells(key).unwrap_or(key);
    if let Some(s) = unsafe { read_str(key) } {
        return Ok(s.to_owned());
    }
    if let Some(i) = key.as_int() {
        return Ok(i.to_string());
    }
    if let Some(b) = key.as_boolean() {
        return Ok(if b { "true" } else { "false" }.to_owned());
    }
    match unsafe { value_layout(key) } {
        Some(ObjectLayout::BigInt) => Ok(unsafe { bigint_to_num(key) }.to_string()),
        Some(ObjectLayout::EnumVariant) => {
            let ev = unsafe { &*value_as_raw_ptr(key).cast::<EnumVariantObject>() };
            if aliased && ev.attrs.skip {
                return Err(SerializeErr::new(
                    "enum",
                    format!(
                        "enum variant `{}` is `@sap.Skip`, so JSON has no name for it",
                        &*ev.name
                    ),
                ));
            }
            Ok(enum_variant_json_key(ev, aliased).to_owned())
        }
        _ => Err(SerializeErr::new(
            "map_key",
            "JSON object keys must be string, int, bigint, bool, or enum",
        )),
    }
}

/// Collects `(json_key, value_root, is_flatten_key)` entries for encoding a
/// GC-rooted class instance, honoring `@sap.Skip`, `@baml.json.Rename`,
/// `@baml.json.OmitNulls`, shared keys, and `@baml.json.Flatten` inline
/// splicing where any non-omitted declared field wins over a colliding
/// flattened map key.
///
/// Every returned `usize` is a live `OSWorker` root slot pushed onto `worker`
/// BEFORE any safepoint-capable `snapshot_map_entries_rooted` call, so moving
/// GC cannot invalidate pending entries. The caller is responsible for popping
/// `worker`'s root stack back to its pre-call mark once the entries are consumed.
pub(crate) unsafe fn collect_instance_encode_fields_rooted(
    worker: &mut OSWorker,
    r_inst: usize,
    cur_opts: JsonWriteOpts,
) -> Result<Vec<(String, usize, bool)>, SerializeErr> {
    enum RootedSlot {
        Declared(String, usize),
        Flatten(usize),
    }

    let raw_ptr = value_as_raw_ptr(worker.get_root(r_inst));
    let inst =
        unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw_ptr.cast())) };
    let class = unsafe { *inst.as_ref().class() };
    let cls_ref = unsafe { class.as_ref() };
    let type_args = usize::from(*cls_ref.type_args());
    let fields_meta = cls_ref.fields();

    let mut rooted_slots: Vec<RootedSlot> = Vec::with_capacity(fields_meta.len());
    for (i, field) in fields_meta.iter().enumerate() {
        if cur_opts.aliased && field.attrs.skip {
            continue;
        }
        let raw_fv = unsafe { (*instance_slots_ptr(raw_ptr).add(type_args + i)).get_relaxed() };
        let field_val = unwrap_cells(raw_fv).unwrap_or(raw_fv);
        if field.attrs.json_flatten {
            let r_flat = worker.push_root(field_val);
            rooted_slots.push(RootedSlot::Flatten(r_flat));
            continue;
        }
        if (cur_opts.omit_nulls || field.attrs.json_omit_null) && field_val.is_null() {
            continue;
        }
        let key = field_json_key(field, cur_opts.aliased).to_owned();
        let r_val = worker.push_root(field_val);
        if let Some(existing) = rooted_slots.iter_mut().find_map(|s| match s {
            RootedSlot::Declared(k, rv) if *k == key => Some(rv),
            _ => None,
        }) {
            *existing = r_val;
        } else {
            rooted_slots.push(RootedSlot::Declared(key, r_val));
        }
    }

    let declared_keys: HashSet<String> = rooted_slots
        .iter()
        .filter_map(|s| match s {
            RootedSlot::Declared(k, _) => Some(k.clone()),
            RootedSlot::Flatten(_) => None,
        })
        .collect();

    let mut out = Vec::with_capacity(rooted_slots.len());
    for slot in rooted_slots {
        match slot {
            RootedSlot::Declared(k, rv) => out.push((k, rv, false)),
            RootedSlot::Flatten(r_map) => {
                let map_val = worker.get_root(r_map);
                if unsafe { value_layout(map_val) } == Some(ObjectLayout::Map) {
                    let snapshot = unsafe { snapshot_map_entries_rooted(worker, r_map) };
                    let mut seen_flat_keys = HashSet::with_capacity(snapshot.len());
                    for (ek, ev, _) in snapshot {
                        let k_str = unsafe { encode_map_key_str(ek, cur_opts.aliased) }?;
                        if !seen_flat_keys.insert(k_str.clone()) {
                            return Err(SerializeErr::new(
                                "map_key",
                                format!("duplicate JSON object key `{k_str}` after key conversion"),
                            ));
                        }
                        if !declared_keys.contains(&k_str) {
                            let r_ev = worker.push_root(ev);
                            out.push((k_str, r_ev, true));
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

/// Iterative heap-stack BAML [`Value`] -> [`JsonNode`] fast-path serializer
/// with relocation-safe O(1) active-set cycle detection (handles arbitrarily
/// deep acyclic values such as 100k-deep lists without stack overflow) and
/// immediate non-finite float rejection when `opts.reject_non_finite` is set.
#[allow(clippy::too_many_lines)]
pub(crate) unsafe fn value_to_json_node_with_active_fast(
    worker: &mut OSWorker,
    val: Value,
    initial_active_roots: &[usize],
    opts: JsonWriteOpts,
) -> Result<JsonNode, FastSerializeErr> {
    enum FastEncodeFrame {
        Array {
            frame_mark: usize,
            r_arr: usize,
            idx: usize,
            child_opts: JsonWriteOpts,
            out: Vec<JsonNode>,
        },
        Tuple {
            frame_mark: usize,
            r_tup: usize,
            len: usize,
            idx: usize,
            child_opts: JsonWriteOpts,
            out: Vec<JsonNode>,
        },
        Map {
            frame_mark: usize,
            entries: Vec<(String, usize)>,
            idx: usize,
            child_opts: JsonWriteOpts,
            out: Vec<(String, JsonNode)>,
        },
        Instance {
            frame_mark: usize,
            fields: Vec<(String, usize, bool)>,
            idx: usize,
            child_opts: JsonWriteOpts,
            out: Vec<(String, JsonNode)>,
        },
    }

    fn unwind_encode_path(frames: &[FastEncodeFrame], mut err: SerializeErr) -> SerializeErr {
        for frame in frames.iter().rev() {
            match frame {
                FastEncodeFrame::Array { idx, .. } | FastEncodeFrame::Tuple { idx, .. } => {
                    err = err.prepend_index(idx.saturating_sub(1));
                }
                FastEncodeFrame::Map { entries, idx, .. } => {
                    err = err.prepend_key(&entries[idx.saturating_sub(1)].0);
                }
                FastEncodeFrame::Instance { fields, idx, .. } => {
                    let (ref k, _, is_flat) = fields[idx.saturating_sub(1)];
                    err = if is_flat {
                        err.prepend_key(k)
                    } else {
                        err.prepend_field(k)
                    };
                }
            }
        }
        err
    }

    let outer_mark = worker.root_mark();
    let mut active = RootedActiveSet::new(worker, initial_active_roots);
    let mut frames: Vec<FastEncodeFrame> = Vec::new();
    let mut cur_val: Option<(Value, JsonWriteOpts)> = Some((val, opts));
    let mut cur_node: Option<JsonNode> = None;

    let res = loop {
        if let Some((v, cur_opts)) = cur_val.take() {
            let v = unwrap_cells(v).unwrap_or(v);
            if v.is_null() {
                cur_node = Some(JsonNode::Null);
            } else if let Some(b) = v.as_boolean() {
                cur_node = Some(JsonNode::Bool(b));
            } else if let Some(i) = v.as_int() {
                cur_node = Some(JsonNode::Int(i));
            } else if let Some(f) = v.as_float() {
                if cur_opts.reject_non_finite && !f.is_finite() {
                    break Err(unwind_encode_path(&frames, non_finite_float_err(f)).into());
                }
                cur_node = Some(JsonNode::Float(f));
            } else {
                let Some(layout) = (unsafe { value_layout(v) }) else {
                    break Err(unwind_encode_path(
                        &frames,
                        SerializeErr::new(
                            "unserializable",
                            format!(
                                "cannot serialize immediate value {:?} to JSON",
                                v.header().type_tag()
                            ),
                        ),
                    )
                    .into());
                };
                let child_opts = JsonWriteOpts {
                    aliased: cur_opts.aliased,
                    omit_nulls: cur_opts.omit_nulls,
                    skip_top_custom_hook: false,
                    reject_non_finite: cur_opts.reject_non_finite,
                };
                match layout {
                    ObjectLayout::BigInt => {
                        cur_node = Some(JsonNode::BigInt(unsafe { bigint_to_num(v) }));
                    }
                    ObjectLayout::SmallString
                    | ObjectLayout::String
                    | ObjectLayout::StringSlice => {
                        cur_node = Some(JsonNode::String(
                            unsafe { read_str(v).unwrap_or("") }.to_owned(),
                        ));
                    }
                    ObjectLayout::EnumVariant => {
                        let ev = unsafe { &*value_as_raw_ptr(v).cast::<EnumVariantObject>() };
                        if cur_opts.aliased && ev.attrs.skip {
                            break Err(unwind_encode_path(
                                &frames,
                                SerializeErr::new(
                                    "enum",
                                    format!(
                                        "enum variant `{}` is `@sap.Skip`, so JSON has no name for it",
                                        &*ev.name
                                    ),
                                ),
                            )
                            .into());
                        }
                        cur_node = Some(JsonNode::String(
                            enum_variant_json_key(ev, cur_opts.aliased).to_owned(),
                        ));
                    }
                    ObjectLayout::Array => {
                        let frame_mark = worker.root_mark();
                        let r_arr = worker.push_root(v);
                        if !active.push(worker, r_arr) {
                            break Err(unwind_encode_path(
                                &frames,
                                SerializeErr::new("cycle", "cyclic array in JSON serialization"),
                            )
                            .into());
                        }
                        let raw_ptr = value_as_raw_ptr(worker.get_root(r_arr));
                        let (len, _) = unsafe {
                            snapshot_array_len_and_storage(raw_ptr.cast::<ArrayObject>())
                        };
                        frames.push(FastEncodeFrame::Array {
                            frame_mark,
                            r_arr,
                            idx: 0,
                            child_opts,
                            out: Vec::with_capacity(len),
                        });
                    }
                    ObjectLayout::Tuple => {
                        let frame_mark = worker.root_mark();
                        let r_tup = worker.push_root(v);
                        if !active.push(worker, r_tup) {
                            break Err(unwind_encode_path(
                                &frames,
                                SerializeErr::new("cycle", "cyclic tuple in JSON serialization"),
                            )
                            .into());
                        }
                        let raw_ptr = value_as_raw_ptr(worker.get_root(r_tup));
                        let tup = unsafe {
                            ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(
                                raw_ptr.cast(),
                            ))
                        };
                        let len = unsafe { *tup.as_ref().len() } as usize;
                        frames.push(FastEncodeFrame::Tuple {
                            frame_mark,
                            r_tup,
                            len,
                            idx: 0,
                            child_opts,
                            out: Vec::with_capacity(len),
                        });
                    }
                    ObjectLayout::Map => {
                        let frame_mark = worker.root_mark();
                        let r_map = worker.push_root(v);
                        if !active.push(worker, r_map) {
                            break Err(unwind_encode_path(
                                &frames,
                                SerializeErr::new("cycle", "cyclic map in JSON serialization"),
                            )
                            .into());
                        }
                        let raw_ptr = value_as_raw_ptr(worker.get_root(r_map));
                        if let Err(e) =
                            check_map_key_type_serializable(worker, raw_ptr.cast::<MapObject>())
                        {
                            break Err(unwind_encode_path(&frames, e).into());
                        }
                        let snapshot = unsafe { snapshot_map_entries_rooted(worker, r_map) };
                        let mut seen_keys = HashSet::with_capacity(snapshot.len());
                        let mut entries = Vec::with_capacity(snapshot.len());
                        let mut key_err = None;
                        for (ek, ev, _) in snapshot {
                            let k_str = match unsafe { encode_map_key_str(ek, cur_opts.aliased) } {
                                Ok(s) => s,
                                Err(e) => {
                                    key_err = Some(e);
                                    break;
                                }
                            };
                            if !seen_keys.insert(k_str.clone()) {
                                key_err = Some(SerializeErr::new(
                                    "map_key",
                                    format!(
                                        "duplicate JSON object key `{k_str}` after key conversion"
                                    ),
                                ));
                                break;
                            }
                            let r_ev = worker.push_root(ev);
                            entries.push((k_str, r_ev));
                        }
                        if let Some(e) = key_err {
                            break Err(unwind_encode_path(&frames, e).into());
                        }
                        let cap = entries.len();
                        frames.push(FastEncodeFrame::Map {
                            frame_mark,
                            entries,
                            idx: 0,
                            child_opts,
                            out: Vec::with_capacity(cap),
                        });
                    }
                    ObjectLayout::RustInstance => {
                        let cls_ref = unsafe { instance_class_ref(v).unwrap_unchecked() };
                        if !cur_opts.skip_top_custom_hook
                            && unsafe {
                                has_custom_structural_hook(worker, cls_ref, v, HookKind::ToJson)
                            }
                        {
                            break Err(FastSerializeErr::NeedsResumable);
                        }
                        let cname = cls_ref.name().to_string();
                        break Err(unwind_encode_path(
                            &frames,
                            SerializeErr::new(
                                "unserializable",
                                format!("cannot serialize native class `{cname}` to JSON"),
                            ),
                        )
                        .into());
                    }
                    ObjectLayout::Instance => {
                        let frame_mark = worker.root_mark();
                        let r_inst = worker.push_root(v);
                        if !active.push(worker, r_inst) {
                            break Err(unwind_encode_path(
                                &frames,
                                SerializeErr::new(
                                    "cycle",
                                    "cyclic class instance in JSON serialization",
                                ),
                            )
                            .into());
                        }
                        let inst_val = worker.get_root(r_inst);
                        let raw_ptr = value_as_raw_ptr(inst_val);
                        let inst = unsafe {
                            ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(
                                raw_ptr.cast(),
                            ))
                        };
                        let class = unsafe { *inst.as_ref().class() };
                        let cls_ref = unsafe { class.as_ref() };
                        if !cur_opts.skip_top_custom_hook
                            && unsafe {
                                has_custom_structural_hook(
                                    worker,
                                    cls_ref,
                                    inst_val,
                                    HookKind::ToJson,
                                )
                            }
                        {
                            break Err(FastSerializeErr::NeedsResumable);
                        }
                        if cls_ref.kind().contains(ClassKind::RUST) {
                            break Err(unwind_encode_path(
                                &frames,
                                SerializeErr::new(
                                    "unserializable",
                                    format!(
                                        "cannot serialize native class `{}` to JSON",
                                        &**cls_ref.name()
                                    ),
                                ),
                            )
                            .into());
                        }
                        let type_args = usize::from(*cls_ref.type_args());
                        let fields_meta = cls_ref.fields();
                        // A `@baml.json.Fallback` class encodes directly as its raw map.
                        if let Some(fb_idx) = fields_meta.iter().position(|f| f.attrs.json_fallback)
                        {
                            let raw_fv = unsafe {
                                (*instance_slots_ptr(raw_ptr).add(type_args + fb_idx)).get_relaxed()
                            };
                            let fb_val = unwrap_cells(raw_fv).unwrap_or(raw_fv);
                            active.pop(worker);
                            worker.pop_roots_to(frame_mark);
                            cur_val = Some((fb_val, child_opts));
                            continue;
                        }
                        let field_entries = match unsafe {
                            collect_instance_encode_fields_rooted(worker, r_inst, cur_opts)
                        } {
                            Ok(entries) => entries,
                            Err(e) => break Err(unwind_encode_path(&frames, e).into()),
                        };
                        let cap = field_entries.len();
                        frames.push(FastEncodeFrame::Instance {
                            frame_mark,
                            fields: field_entries,
                            idx: 0,
                            child_opts,
                            out: Vec::with_capacity(cap),
                        });
                    }
                    ObjectLayout::Bytes => {
                        break Err(unwind_encode_path(
                            &frames,
                            SerializeErr::new(
                                "uint8array",
                                "uint8array requires explicit encoding (use to_base64() or to_hex())",
                            ),
                        )
                        .into());
                    }
                    ObjectLayout::Closure
                    | ObjectLayout::BoundMethod
                    | ObjectLayout::RawFunction
                    | ObjectLayout::RealizedFunction
                    | ObjectLayout::HostClosure => {
                        break Err(unwind_encode_path(
                            &frames,
                            SerializeErr::new("function", "cannot serialize function to JSON"),
                        )
                        .into());
                    }
                    ObjectLayout::Future => {
                        break Err(unwind_encode_path(
                            &frames,
                            SerializeErr::new("future", "cannot serialize `future` to JSON"),
                        )
                        .into());
                    }
                    other => {
                        break Err(unwind_encode_path(
                            &frames,
                            SerializeErr::new(
                                "unserializable",
                                format!("cannot serialize value with layout {other:?} to JSON"),
                            ),
                        )
                        .into());
                    }
                }
            }
        }

        if let Some(node) = cur_node.take() {
            match frames.last_mut() {
                None => break Ok(node),
                Some(FastEncodeFrame::Array { out, .. } | FastEncodeFrame::Tuple { out, .. }) => {
                    out.push(node);
                }
                Some(FastEncodeFrame::Map {
                    entries, idx, out, ..
                }) => {
                    let key = std::mem::take(&mut entries[idx.saturating_sub(1)].0);
                    out.push((key, node));
                }
                Some(FastEncodeFrame::Instance {
                    fields, idx, out, ..
                }) => {
                    let key = std::mem::take(&mut fields[idx.saturating_sub(1)].0);
                    out.push((key, node));
                }
            }
        }

        let Some(top) = frames.last_mut() else {
            unreachable!("root node returned above");
        };
        match top {
            FastEncodeFrame::Array {
                frame_mark,
                r_arr,
                idx,
                child_opts,
                out,
            } => {
                let arr_ptr = value_as_raw_ptr(worker.get_root(*r_arr)).cast::<ArrayObject>();
                let (len, st) = unsafe { snapshot_array_len_and_storage(arr_ptr) };
                if *idx < len {
                    let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                    let next = unsafe { (*data.add(*idx)).get_relaxed() };
                    *idx += 1;
                    cur_val = Some((next, *child_opts));
                } else {
                    let pop_mark = *frame_mark;
                    let completed = JsonNode::Array(std::mem::take(out));
                    frames.pop();
                    active.pop(worker);
                    worker.pop_roots_to(pop_mark);
                    cur_node = Some(completed);
                }
            }
            FastEncodeFrame::Tuple {
                frame_mark,
                r_tup,
                len,
                idx,
                child_opts,
                out,
            } => {
                if *idx < *len {
                    let raw_ptr = value_as_raw_ptr(worker.get_root(*r_tup));
                    let next = unsafe { (*tuple_data_ptr(raw_ptr).add(*idx)).value };
                    *idx += 1;
                    cur_val = Some((next, *child_opts));
                } else {
                    let pop_mark = *frame_mark;
                    let completed = JsonNode::Array(std::mem::take(out));
                    frames.pop();
                    active.pop(worker);
                    worker.pop_roots_to(pop_mark);
                    cur_node = Some(completed);
                }
            }
            FastEncodeFrame::Map {
                frame_mark,
                entries,
                idx,
                child_opts,
                out,
            } => {
                if *idx < entries.len() {
                    let next = worker.get_root(entries[*idx].1);
                    *idx += 1;
                    cur_val = Some((next, *child_opts));
                } else {
                    let pop_mark = *frame_mark;
                    let completed = JsonNode::Object(std::mem::take(out));
                    frames.pop();
                    active.pop(worker);
                    worker.pop_roots_to(pop_mark);
                    cur_node = Some(completed);
                }
            }
            FastEncodeFrame::Instance {
                frame_mark,
                fields,
                idx,
                child_opts,
                out,
            } => {
                if *idx < fields.len() {
                    let next = worker.get_root(fields[*idx].1);
                    *idx += 1;
                    cur_val = Some((next, *child_opts));
                } else {
                    let pop_mark = *frame_mark;
                    let completed = JsonNode::Object(std::mem::take(out));
                    frames.pop();
                    active.pop(worker);
                    worker.pop_roots_to(pop_mark);
                    cur_node = Some(completed);
                }
            }
        }
    };
    worker.pop_roots_to(outer_mark);
    res
}

// ============================================================================
// Typed JSON Error Construction
// ============================================================================

pub(crate) fn throw_json_parse_error(w: &mut OSWorker, message: &str) {
    w.throw_error(RtError::JsonParseError(message));
}

pub(crate) fn throw_json_decode_error(w: &mut OSWorker, err: &DecodeErr) {
    w.throw_error(RtError::JsonDecodeError {
        message: &err.message,
        path: &err.path,
    });
}

pub(crate) fn throw_json_serialization_error(w: &mut OSWorker, err: &SerializeErr) {
    w.throw_error(RtError::JsonSerializationError {
        message: &err.message,
        path: &err.path,
        reason: err.reason,
    });
}
