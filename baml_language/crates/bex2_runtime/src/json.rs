use std::{collections::HashSet, ptr::NonNull};

use baml_type::RealizedTy;
use bex2_abi::{
    OSWorker, RtError, WellKnownClass, array_storage_data_ptr, instance_slots_ptr, tuple_data_ptr,
    value_as_raw_ptr, value_layout, value_raw_payload,
};
use bex2_heap_types::{
    ArrayObject, ClassField, ClassObject, EnumVariantObject, InstanceObject, MapObject,
    ObjectHeader, ObjectLayout, ThinPtr, TupleObject, TypeHead, TypeObject, Value,
};

pub use crate::json_encode::stringify_json_value;
use crate::{
    json_decode::{DecodeErr, Step, decode_node, decode_text, ty_at, typed_path},
    json_decode_extras::DECODE_EXTRAS,
    json_encode::{check_map_key_type_serializable, encode_map_key_str, write_escaped_str},
    json_text::parse_json,
    ops::{
        array_push, bigint_limbs, map_set_decoded, read_str, sentinel_type_ptr_for_realized,
        snapshot_array_len_and_storage, snapshot_map_entries_rooted, unwrap_cells,
    },
    owned_value::{OwnedValue, worker_drop_sink},
    static_materialize::MaterializedProgram,
};

pub(crate) const CYCLIC_JSON_MSG: &str = "cyclic json value: the document contains itself";
pub(crate) const MAX_NESTING_MSG: &str = "value nests more than 128 levels deep";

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

#[inline]
fn program_of(w: &OSWorker) -> Option<&MaterializedProgram> {
    let ptr = w.runtime().static_program().cast::<MaterializedProgram>();
    unsafe { ptr.as_ref() }
}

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

#[inline]
pub(crate) fn field_json_key(field: &ClassField, aliased: bool) -> &str {
    field
        .attrs
        .json_rename
        .as_deref()
        .or_else(|| aliased.then_some(field.attrs.alias.as_deref()).flatten())
        .unwrap_or(&field.name)
}

#[inline]
pub(crate) fn enum_variant_json_key(ev: &EnumVariantObject, aliased: bool) -> &str {
    ev.attrs
        .json_rename
        .as_deref()
        .or_else(|| aliased.then_some(ev.attrs.alias.as_deref()).flatten())
        .unwrap_or(&ev.name)
}

/// Queues all already-populated droppable field values of a partially-constructed
/// class instance onto `worker_drop_sink` WITHOUT dropping `inst` itself (so the
/// class's own `baml.Drop` hook never runs on a half-initialized object).
pub(crate) unsafe fn drop_partial_class_fields(
    worker: &mut OSWorker,
    class: ThinPtr<ClassObject>,
    inst: Value,
) {
    let cls_ref = unsafe { class.as_ref() };
    let ta_count = usize::from(*cls_ref.type_args());
    let field_count = cls_ref.fields().len();
    let raw = value_as_raw_ptr(inst);
    // Disarm the half-constructed instance's own `baml.Drop` hook / drop-sanitizer
    // tracking so GC never runs `drop(last self)` on uninitialized fields or flags
    // an aborted allocation as a missed drop.
    let header = unsafe { &*raw.cast::<ObjectHeader>() };
    let _ = header.try_dispatch_drop_hook();
    header.mark_dropped();
    let mut sink = worker_drop_sink(worker);
    for i in (0..field_count).rev() {
        let fv =
            unsafe { (*instance_slots_ptr(raw).add(ta_count + i)).swap_unbarriered(Value::NULL) };
        OwnedValue::new(fv).drop_with(&mut sink);
    }
}

/// Queues all already-populated droppable elements of a partially-constructed array
/// onto `worker_drop_sink`.
pub(crate) unsafe fn drop_partial_array_elems(worker: &mut OSWorker, arr: Value) {
    if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
        return;
    }
    let obj = value_as_raw_ptr(arr).cast::<ArrayObject>();
    let (len, st) = unsafe { snapshot_array_len_and_storage(obj) };
    if len == 0 {
        return;
    }
    let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
    let mut sink = worker_drop_sink(worker);
    for i in (0..len).rev() {
        let elem = unsafe { (*data.add(i)).get_relaxed() };
        OwnedValue::new(elem).drop_with(&mut sink);
    }
}

/// Queues all already-inserted droppable entries (values and keys) of a partially-constructed
/// map rooted at `r_map` onto `worker_drop_sink`.
pub(crate) unsafe fn drop_partial_map_entries(worker: &mut OSWorker, r_map: usize) {
    let entries = unsafe { snapshot_map_entries_rooted(worker, r_map) };
    let mut sink = worker_drop_sink(worker);
    for (k, v, _) in entries.into_iter().rev() {
        OwnedValue::new(v).drop_with(&mut sink);
        OwnedValue::new(k).drop_with(&mut sink);
    }
}

unsafe fn contains_unfilled_instance(
    worker: &mut OSWorker,
    val: Value,
    unfilled_instances: &HashSet<u64>,
) -> bool {
    if unfilled_instances.is_empty() || val.is_borrowed() || !val.is_object() {
        return false;
    }
    if unfilled_instances.contains(&value_raw_payload(val)) {
        return true;
    }
    match unsafe { value_layout(val) } {
        Some(ObjectLayout::Instance) => {
            let raw = value_as_raw_ptr(val);
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let cls = unsafe { *inst.as_ref().class() };
            let cls_ref = unsafe { cls.as_ref() };
            let ta_count = usize::from(*cls_ref.type_args());
            let field_count = cls_ref.fields().len();
            for i in 0..field_count {
                let fv = unsafe { (*instance_slots_ptr(raw).add(ta_count + i)).get_relaxed() };
                if unsafe { contains_unfilled_instance(worker, fv, unfilled_instances) } {
                    return true;
                }
            }
            false
        }
        Some(ObjectLayout::Array) => {
            let obj = value_as_raw_ptr(val).cast::<ArrayObject>();
            let (len, st) = unsafe { snapshot_array_len_and_storage(obj) };
            let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
            for i in 0..len {
                let elem = unsafe { (*data.add(i)).get_relaxed() };
                if unsafe { contains_unfilled_instance(worker, elem, unfilled_instances) } {
                    return true;
                }
            }
            false
        }
        Some(ObjectLayout::Tuple) => {
            let raw = value_as_raw_ptr(val);
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            for i in 0..len {
                let elem = unsafe { (*tuple_data_ptr(raw).add(i)).value };
                if unsafe { contains_unfilled_instance(worker, elem, unfilled_instances) } {
                    return true;
                }
            }
            false
        }
        Some(ObjectLayout::Map) => {
            let mark = worker.root_mark();
            let r_map = worker.push_root(val);
            let entries = unsafe { snapshot_map_entries_rooted(worker, r_map) };
            worker.pop_roots_to(mark);
            for (k, v, _) in entries {
                if unsafe { contains_unfilled_instance(worker, k, unfilled_instances) }
                    || unsafe { contains_unfilled_instance(worker, v, unfilled_instances) }
                {
                    return true;
                }
            }
            false
        }
        _ => false,
    }
}

/// Disarms half-constructed class instances whose `value_raw_payload` is in
/// `unfilled_instances` (or that transitively contain one) and queues all
/// fully-constructed owned values onto `worker_drop_sink` without running
/// `baml.Drop` hooks on any object containing an unfilled hole.
pub(crate) unsafe fn drop_partial_decoded_value(
    worker: &mut OSWorker,
    val: Value,
    unfilled_instances: &HashSet<u64>,
) {
    if val.is_borrowed() || !val.is_object() {
        return;
    }
    if !unsafe { contains_unfilled_instance(worker, val, unfilled_instances) } {
        OwnedValue::new(val).drop_with(&mut worker_drop_sink(worker));
        return;
    }
    let mark = worker.root_mark();
    let r_val = worker.push_root(val);
    match unsafe { value_layout(val) } {
        Some(ObjectLayout::Instance) => {
            let raw = value_as_raw_ptr(worker.get_root(r_val));
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let cls = unsafe { *inst.as_ref().class() };
            let cls_ref = unsafe { cls.as_ref() };
            let ta_count = usize::from(*cls_ref.type_args());
            let field_count = cls_ref.fields().len();
            let header = unsafe { &*raw.cast::<ObjectHeader>() };
            let _ = header.try_dispatch_drop_hook();
            header.mark_dropped();
            for i in (0..field_count).rev() {
                let cur_raw = value_as_raw_ptr(worker.get_root(r_val));
                let fv = unsafe {
                    (*instance_slots_ptr(cur_raw).add(ta_count + i)).swap_unbarriered(Value::NULL)
                };
                unsafe { drop_partial_decoded_value(worker, fv, unfilled_instances) };
            }
        }
        Some(ObjectLayout::Array) => {
            let obj = value_as_raw_ptr(worker.get_root(r_val)).cast::<ArrayObject>();
            let (len, _) = unsafe { snapshot_array_len_and_storage(obj) };
            for i in (0..len).rev() {
                let cur_obj = value_as_raw_ptr(worker.get_root(r_val)).cast::<ArrayObject>();
                let (_, st) = unsafe { snapshot_array_len_and_storage(cur_obj) };
                let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                let elem = unsafe { (*data.add(i)).swap_unbarriered(Value::NULL) };
                unsafe { drop_partial_decoded_value(worker, elem, unfilled_instances) };
            }
        }
        Some(ObjectLayout::Tuple) => {
            let tup = unsafe {
                ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(worker.get_root(r_val)).cast(),
                ))
            };
            let len = unsafe { *tup.as_ref().len() } as usize;
            for i in (0..len).rev() {
                let cur_raw = value_as_raw_ptr(worker.get_root(r_val));
                let elem = unsafe { (*tuple_data_ptr(cur_raw).add(i)).value };
                unsafe { drop_partial_decoded_value(worker, elem, unfilled_instances) };
            }
        }
        Some(ObjectLayout::Map) => {
            let entries = unsafe { snapshot_map_entries_rooted(worker, r_val) };
            let rooted: Vec<(usize, usize)> = entries
                .into_iter()
                .map(|(k, v, _)| (worker.push_root(k), worker.push_root(v)))
                .collect();
            for &(rk, rv) in rooted.iter().rev() {
                let v = worker.get_root(rv);
                unsafe { drop_partial_decoded_value(worker, v, unfilled_instances) };
                let k = worker.get_root(rk);
                unsafe { drop_partial_decoded_value(worker, k, unfilled_instances) };
            }
        }
        _ => {
            let v = worker.get_root(r_val);
            OwnedValue::new(v).drop_with(&mut worker_drop_sink(worker));
        }
    }
    worker.pop_roots_to(mark);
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
    if !deferred.calls.is_empty() {
        if let Ok(val) = result {
            let mut unfilled = HashSet::new();
            let pool_val = worker.get_root(deferred.r_pool);
            if unsafe { value_layout(pool_val) } == Some(ObjectLayout::Array) {
                let pool_obj = value_as_raw_ptr(pool_val).cast::<ArrayObject>();
                let (_, st) = unsafe { snapshot_array_len_and_storage(pool_obj) };
                let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                for call in &deferred.calls {
                    if let Some((r_container, crate::json_decode::PooledHole::Slot(_))) = &call.hole
                    {
                        let container = unsafe { (*data.add(*r_container)).get_relaxed() };
                        unfilled.insert(value_raw_payload(container));
                    }
                }
            }
            unsafe { drop_partial_decoded_value(worker, val, &unfilled) };
        }
        worker.pop_roots_to(deferred.r_pool);
        return Err("custom FromJson hook requires resumable dispatch".to_string());
    }
    worker.pop_roots_to(deferred.r_pool);
    result.map_err(DecodeErr::into_display_string)
}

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

pub(crate) fn throw_json_parse_error(w: &mut OSWorker, message: &str) {
    w.throw_error(RtError::JsonParseError(message));
}

pub(crate) fn throw_json_decode_error(w: &mut OSWorker, err: &DecodeErr) {
    w.throw_error(RtError::JsonDecodeError {
        message: &err.message,
        path: &err.path,
    });
}
