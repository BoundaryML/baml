//! JSON parsing, decoding, and serialization for BAML runtime values.
//!
//! Uses a single intermediate `JsonNode` representation across `json.decode`,
//! `json.to`, `json.from`, `json.stringify`, `to_json_default`, and
//! `from_json_structural_default` (zero stringify→reparse round-trips, preserves
//! `NaN`/`±Infinity` for in-memory `json` values per `NB-24`, insertion-ordered
//! objects, typed `json[]`/`map<string, json>` containers per `NB-41`).

use std::{collections::HashSet, ptr::NonNull};

use baml_type::{Literal, RealizedTy};
use bex2_abi::{
    OSWorker, RtError, WellKnownClass, array_storage_data_ptr, instance_slots_ptr, tuple_data_ptr,
    value_as_raw_ptr, value_layout,
};
use bex2_heap_types::{
    ArrayObject, ClassField, ClassKind, EnumVariantObject, InstanceObject, MapObject, ObjectLayout,
    ThinPtr, TupleObject, TypeAliasObject, TypeHead, TypeObject, Value,
};
use num_bigint::BigInt;

use crate::{
    json_decode::{DecodeErr, Step, decode_node, decode_text, ty_at, typed_path},
    json_decode_extras::DECODE_EXTRAS,
    json_text::{parse_json, write_escaped_str},
    ops::{
        HookKind, array_push, bigint_limbs, bigint_to_num, has_custom_structural_hook,
        instance_class_ref, map_set_decoded, read_str, sentinel_type_ptr_for_realized,
        snapshot_array_len_and_storage, snapshot_map_entries_rooted, unwrap_cells,
    },
    static_materialize::MaterializedProgram,
};

const MAX_INDENT: usize = 10;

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
    /// Up to this many containers are compared one by one, and `addrs` is not
    /// kept up to date.
    const FEW: usize = 16;

    pub(crate) fn new(w: &OSWorker, initial_roots: &[usize]) -> Self {
        Self {
            roots: initial_roots.to_vec(),
            addrs: HashSet::new(),
            gc_epoch: w.heap().gc_epoch(),
        }
    }

    fn sync(&mut self, w: &OSWorker) {
        let cur = w.heap().gc_epoch();
        if self.addrs.len() != self.roots.len() || cur != self.gc_epoch {
            self.addrs.clear();
            for &r in &self.roots {
                self.addrs.insert(value_as_raw_ptr(w.get_root(r)) as usize);
            }
            self.gc_epoch = cur;
        }
    }

    pub(crate) fn push(&mut self, w: &OSWorker, r_container: usize) -> bool {
        let raw = value_as_raw_ptr(w.get_root(r_container));
        let is_new = if self.roots.len() < Self::FEW {
            self.addrs.clear();
            !self
                .roots
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
        } else {
            self.sync(w);
            self.addrs.insert(raw as usize)
        };
        if is_new {
            self.roots.push(r_container);
        }
        is_new
    }

    pub(crate) fn pop(&mut self, w: &OSWorker) {
        if self.roots.len() > Self::FEW {
            self.sync(w);
        }
        if let Some(r) = self.roots.pop()
            && self.roots.len() >= Self::FEW
        {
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
pub enum JsonNode {
    Null,
    Bool(bool),
    Int(i64),
    /// An integer outside `i64` (or a small `bigint`), as canonical
    /// little-endian two's-complement limbs.
    BigInt(Vec<u64>),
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
    /// Walks an in-memory BAML `json` [`Value`] iteratively into a [`JsonNode`],
    /// preserving `NaN`/`±Infinity` floats (`NB-24`) and using seqlock map snapshots (`NB-40`).
    ///
    /// Uses an explicit heap stack and O(1) active-set cycle detection so arbitrarily
    /// deep acyclic documents (e.g. 100k levels) succeed without stack overflow.
    /// `ty` and `aliased` say what the value is for, which a path in an error shows.
    pub(crate) unsafe fn from_baml_json(
        w: &mut OSWorker,
        val: Value,
        ty: &RealizedTy<TypeHead>,
        aliased: bool,
    ) -> Result<Self, DecodeErr> {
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

        let at = |w: &OSWorker, frames: &[FromBamlFrame], mut err: DecodeErr| {
            let steps: Vec<_> = frames
                .iter()
                .map(|frame| match frame {
                    FromBamlFrame::Array { idx, .. } => Step::Index(idx.saturating_sub(1)),
                    FromBamlFrame::Object { entries, idx, .. } => {
                        Step::Key(&entries[idx.saturating_sub(1)].0)
                    }
                })
                .collect();
            err.path = typed_path(w, ty, &steps, aliased);
            err
        };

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
                        break Err(at(
                            w,
                            &frames,
                            DecodeErr::new("value is not a valid JSON value"),
                        ));
                    };
                    match layout {
                        ObjectLayout::BigInt => {
                            cur_node = Some(Self::BigInt(unsafe { bigint_limbs(v) }));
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
                                break Err(at(w, &frames, DecodeErr::fatal(CYCLIC_JSON_MSG)));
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
                                break Err(at(w, &frames, DecodeErr::fatal(CYCLIC_JSON_MSG)));
                            }
                            let raw_ptr = value_as_raw_ptr(w.get_root(r_map));
                            if let Err(e) =
                                check_map_key_type_serializable(w, raw_ptr.cast::<MapObject>())
                            {
                                break Err(at(w, &frames, DecodeErr::new(e.message)));
                            }
                            let snapshot = unsafe { snapshot_map_entries_rooted(w, r_map) };
                            // The strings among a map's keys already differ.
                            let mut seen_keys = snapshot
                                .iter()
                                .any(|(key, ..)| unsafe { read_str(*key) }.is_none())
                                .then(HashSet::new);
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
                                if let Some(seen_keys) = &mut seen_keys
                                    && !seen_keys.insert(k_str.clone())
                                {
                                    key_err = Some(DecodeErr::new(format!(
                                        "duplicate JSON object key `{k_str}` after key conversion"
                                    )));
                                    break;
                                }
                                let r_ev = w.push_root(ev);
                                entries.push((k_str, r_ev));
                            }
                            if let Some(err) = key_err {
                                break Err(at(w, &frames, err));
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
                            break Err(at(
                                w,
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
                    Self::BigInt(limbs) => {
                        cur_val = Some(match limbs.as_slice() {
                            [limb] => Value::int(limb.cast_signed()),
                            limbs => w.alloc_bigint_val(limbs),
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
                        let cur_key = w.get_root(*r_cur_key);
                        unsafe { map_set_decoded(w, *r_map, cur_key, val) };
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
                    Self::BigInt(limbs) => {
                        let bytes: Vec<u8> =
                            limbs.iter().flat_map(|limb| limb.to_le_bytes()).collect();
                        let n = BigInt::from_signed_bytes_le(&bytes);
                        out.extend_from_slice(n.to_string().as_bytes());
                    }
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

    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Int(i) => u64::try_from(*i).ok(),
            Self::BigInt(limbs) => match limbs.as_slice() {
                [low, 0] => Some(*low),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Self]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&[(String, Self)]> {
        match self {
            Self::Object(entries) => Some(entries),
            _ => None,
        }
    }

    pub(crate) fn object_get<'a>(entries: &'a [(String, JsonNode)], key: &str) -> Option<&'a Self> {
        entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
    }
}

/// The in-memory `json` object with these entries.
pub(crate) fn object_to_baml_json<'n>(
    w: &mut OSWorker,
    entries: impl Iterator<Item = &'n (String, JsonNode)>,
) -> Value {
    let mark = w.root_mark();
    let (string, json) = (w.sentinels().string_type, dynamic_json_elem_type(w));
    let map = w.alloc_map_val(0, string, json);
    let root = w.push_root(map);
    for (key, value) in entries {
        let key = w.alloc_string_val(key);
        let r_key = w.push_root(key);
        let value = value.to_baml_json(w);
        unsafe { map_set_decoded(w, root, w.get_root(r_key), value) };
        w.pop_roots_to(r_key);
    }
    let map = w.get_root(root);
    w.pop_roots_to(mark);
    map
}

/// Appends the path step of a map entry: `["key"]`.
pub(crate) fn write_json_key(out: &mut String, key: &str) {
    out.push('[');
    write_escaped_str(out, key);
    out.push(']');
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

pub(crate) fn realized_ty_to_type_ptr(
    w: &mut OSWorker,
    ty: &RealizedTy<TypeHead>,
) -> ThinPtr<TypeObject> {
    if let Some(sp) = sentinel_type_ptr_for_realized(w.sentinels(), ty) {
        return sp;
    }
    w.alloc_type(None, ty.clone())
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
        let mut path = String::new();
        write_json_key(&mut path, key);
        self.path = path + &self.path;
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

/// Decodes JSON text as `ty`, for tests of the runtime: an override it reaches
/// is an error.
///
/// # Safety
/// `ty` is null or points to a live `TypeObject`.
pub unsafe fn parse_json_value(
    worker: &mut OSWorker,
    raw: &str,
    ty: *const TypeObject,
) -> Result<Value, String> {
    let ty = unsafe { ty_at(ty) }.clone();
    let opts = JsonReadOpts::default();
    if let Some(value) = decode_text(worker, raw, &ty, opts, &DECODE_EXTRAS) {
        return Ok(value);
    }
    let node = parse_json(raw)?;
    let (result, deferred) = decode_node(worker, &node, &ty, opts, Some(&DECODE_EXTRAS));
    worker.pop_roots_to(deferred.r_pool);
    if !deferred.calls.is_empty() {
        return Err("custom FromJson hook requires resumable dispatch".to_string());
    }
    result.map_err(DecodeErr::into_display_string)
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
                        cur_node = Some(JsonNode::BigInt(unsafe { bigint_limbs(v) }));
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
