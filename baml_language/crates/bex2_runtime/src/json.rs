//! JSON parsing, decoding, and serialization for BAML runtime values.
//!
//! Uses a single intermediate `JsonNode` representation across `json.decode`,
//! `json.to`, `json.from`, `json.stringify`, `to_json_default`, and
//! `from_json_structural_default` (zero stringify→reparse round-trips, preserves
//! `NaN`/`±Infinity` for in-memory `json` values per `NB-24`, insertion-ordered
//! objects, typed `json[]`/`map<string, json>` containers per `NB-41`).

use std::ptr::NonNull;

use baml_type::{Literal, RealizedTy, TyTemplate};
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
    json_text::{Tape, TapeNode},
    ops::{
        HookKind, MAX_RECURSION_DEPTH, alloc_num_bigint, array_push, bigint_to_num,
        instance_class_ref, lookup_class_hook, map_set, read_str, sentinel_type_ptr_for_realized,
        snapshot_array_len_and_storage, snapshot_map_entries_rooted, unwrap_cells,
    },
    reflect::type_context::RuntimeTypeContext,
    static_materialize::MaterializedProgram,
};

const MAX_INDENT: usize = 10;

/// Options controlling JSON serialization (`json.stringify`, `json.from`, `to_json_default`).
#[derive(Clone, Copy, Default)]
pub(crate) struct JsonWriteOpts {
    pub(crate) aliased: bool,
    pub(crate) omit_nulls: bool,
    pub(crate) skip_top_custom_hook: bool,
}

/// Options controlling JSON decoding (`json.decode`, `json.to`, `from_json_structural_default`).
#[derive(Clone, Copy, Default)]
pub(crate) struct JsonReadOpts {
    pub(crate) aliased: bool,
    pub(crate) skip_top_custom_hook: bool,
}

/// Unified borrowed type view spanning both realized `TypeObject::ty`
/// (`RealizedTy<TypeHead>`) and class-field `ClassField::ty` (`TyTemplate<TypeHead>`).
#[derive(Clone, Copy)]
pub(crate) enum JsonTy<'a> {
    Realized(&'a RealizedTy<TypeHead>),
    Template(&'a TyTemplate<TypeHead>),
    Dynamic,
}

/// Single intermediate JSON tree shared by decode, encode, `json.from`, and `json.to`.
///
/// Allows non-finite `f64` (`NaN`/`±Infinity`) for in-memory `json` values (`NB-24`)
/// and preserves insertion order for objects.
#[derive(Clone, Debug)]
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

impl JsonNode {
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

    /// Walks an in-memory BAML `json` [`Value`] directly into a [`JsonNode`],
    /// preserving `NaN`/`±Infinity` floats (`NB-24`) and using seqlock map snapshots (`NB-40`).
    pub(crate) unsafe fn from_baml_json(w: &mut OSWorker, val: Value) -> Result<Self, DecodeErr> {
        let mut active = Vec::new();
        unsafe { Self::from_baml_json_depth(w, val, &mut active, 0) }
    }

    unsafe fn from_baml_json_depth(
        w: &mut OSWorker,
        val: Value,
        active: &mut Vec<usize>,
        depth: usize,
    ) -> Result<Self, DecodeErr> {
        if depth >= MAX_RECURSION_DEPTH {
            return Err(DecodeErr::new("maximum JSON nesting depth exceeded"));
        }
        let val = unwrap_cells(val).unwrap_or(val);
        if val.is_null() {
            return Ok(Self::Null);
        }
        if let Some(b) = val.as_boolean() {
            return Ok(Self::Bool(b));
        }
        if let Some(i) = val.as_int() {
            return Ok(Self::Int(i));
        }
        if let Some(f) = val.as_float() {
            return Ok(Self::Float(f));
        }
        let Some(layout) = (unsafe { value_layout(val) }) else {
            return Err(DecodeErr::new("value is not a valid JSON value"));
        };
        match layout {
            ObjectLayout::BigInt => Ok(Self::BigInt(unsafe { bigint_to_num(val) })),
            ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice => Ok(
                Self::String(unsafe { read_str(val).unwrap_or("") }.to_owned()),
            ),
            ObjectLayout::Array => {
                let raw = value_as_raw_ptr(val);
                if active
                    .iter()
                    .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
                {
                    return Err(DecodeErr::new("cyclic JSON value"));
                }
                let mark = w.root_mark();
                let r_arr = w.push_root(val);
                active.push(r_arr);
                let mut out = Vec::new();
                let mut i = 0usize;
                loop {
                    let cur_arr = value_as_raw_ptr(w.get_root(r_arr)).cast::<ArrayObject>();
                    let (cur_len, st) = unsafe { snapshot_array_len_and_storage(cur_arr) };
                    if i >= cur_len {
                        break;
                    }
                    let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                    let elem = unsafe { (*data.add(i)).get_relaxed() };
                    match unsafe { Self::from_baml_json_depth(w, elem, active, depth + 1) } {
                        Ok(n) => out.push(n),
                        Err(e) => {
                            active.pop();
                            w.pop_roots_to(mark);
                            return Err(e.prepend_index(i));
                        }
                    }
                    i += 1;
                }
                active.pop();
                w.pop_roots_to(mark);
                Ok(Self::Array(out))
            }
            ObjectLayout::Map => {
                let raw = value_as_raw_ptr(val);
                if active
                    .iter()
                    .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
                {
                    return Err(DecodeErr::new("cyclic JSON value"));
                }
                let mark = w.root_mark();
                let r_map = w.push_root(val);
                active.push(r_map);
                let snapshot = unsafe { snapshot_map_entries_rooted(w, r_map) };
                let mut rooted = Vec::with_capacity(snapshot.len());
                for (k, v, _) in snapshot {
                    let rk = w.push_root(k);
                    let rv = w.push_root(v);
                    rooted.push((rk, rv));
                }
                let mut entries = Vec::with_capacity(rooted.len());
                for (rk, rv) in rooted {
                    let kv = w.get_root(rk);
                    let Some(k_str) = (unsafe { read_str(kv) }).map(str::to_owned) else {
                        active.pop();
                        w.pop_roots_to(mark);
                        return Err(DecodeErr::new("JSON objects require string keys"));
                    };
                    let vv = w.get_root(rv);
                    match unsafe { Self::from_baml_json_depth(w, vv, active, depth + 1) } {
                        Ok(node) => entries.push((k_str, node)),
                        Err(e) => {
                            active.pop();
                            w.pop_roots_to(mark);
                            return Err(e.prepend_key(&k_str));
                        }
                    }
                }
                active.pop();
                w.pop_roots_to(mark);
                Ok(Self::Object(entries))
            }
            _ => Err(DecodeErr::new(format!(
                "expected JSON value, got runtime layout {layout:?}"
            ))),
        }
    }

    /// Materializes this [`JsonNode`] into a dynamic BAML `json` [`Value`] with
    /// typed `json[]` and `map<string, json>` containers (`NB-41`, `NB-24`).
    pub(crate) fn to_baml_json(&self, w: &mut OSWorker) -> Value {
        let json_ty = dynamic_json_elem_type(w);
        self.to_baml_json_with_ty(w, json_ty)
    }

    fn to_baml_json_with_ty(&self, w: &mut OSWorker, json_ty: ThinPtr<TypeObject>) -> Value {
        match self {
            Self::Null => Value::NULL,
            Self::Bool(b) => Value::boolean(*b),
            Self::Int(i) => Value::int(*i),
            Self::BigInt(bi) => alloc_num_bigint(w, bi),
            Self::Float(f) => Value::float(*f),
            Self::String(s) => w.alloc_string_val(s),
            Self::Array(items) => {
                let mark = w.root_mark();
                let arr = w.alloc_array_val(items.len(), json_ty);
                let r_arr = w.push_root(arr);
                for item in items {
                    let elem = item.to_baml_json_with_ty(w, json_ty);
                    let cur_arr = w.get_root(r_arr);
                    unsafe { array_push(w, cur_arr, elem) };
                }
                let out = w.get_root(r_arr);
                w.pop_roots_to(mark);
                out
            }
            Self::Object(entries) => {
                let mark = w.root_mark();
                let str_ty = w.sentinels().string_type;
                let map = w.alloc_map_val(entries.len(), str_ty, json_ty);
                let r_map = w.push_root(map);
                for (k, v) in entries {
                    let key = w.alloc_string_val(k);
                    let r_key = w.push_root(key);
                    let val = v.to_baml_json_with_ty(w, json_ty);
                    let cur_map = w.get_root(r_map);
                    let cur_key = w.get_root(r_key);
                    unsafe { map_set(w, cur_map, cur_key, val) };
                    w.pop_roots_to(r_map + 1);
                }
                let out = w.get_root(r_map);
                w.pop_roots_to(mark);
                out
            }
        }
    }

    /// Formats this [`JsonNode`] as JSON text with optional `indent` (`""` for compact),
    /// rejecting non-finite floats with `reason = "non_finite"`.
    pub(crate) fn write_json_text(&self, indent: &str) -> Result<String, SerializeErr> {
        let mut out = Vec::new();
        self.write_text_inner(&mut out, indent.as_bytes(), 0)?;
        Ok(String::from_utf8(out).expect("JSON text is valid UTF-8"))
    }

    fn write_text_inner(
        &self,
        out: &mut Vec<u8>,
        indent: &[u8],
        level: usize,
    ) -> Result<(), SerializeErr> {
        match self {
            Self::Null => out.extend_from_slice(b"null"),
            Self::Bool(true) => out.extend_from_slice(b"true"),
            Self::Bool(false) => out.extend_from_slice(b"false"),
            Self::Int(i) => out.extend_from_slice(i.to_string().as_bytes()),
            Self::BigInt(bi) => out.extend_from_slice(bi.to_string().as_bytes()),
            Self::Float(f) => {
                let Some(num) = serde_json::Number::from_f64(*f) else {
                    return Err(SerializeErr::new(
                        "non_finite",
                        format!("cannot serialize non-finite float `{f}` to JSON"),
                    ));
                };
                out.extend_from_slice(num.to_string().as_bytes());
            }
            Self::String(s) => write_json_escaped(out, s),
            Self::Array(items) => {
                out.push(b'[');
                if !items.is_empty() {
                    let next = level + 1;
                    for (i, item) in items.iter().enumerate() {
                        if i > 0 {
                            out.push(b',');
                        }
                        if !indent.is_empty() {
                            write_json_newline(out, indent, next);
                        }
                        item.write_text_inner(out, indent, next)
                            .map_err(|e| e.prepend_index(i))?;
                    }
                    if !indent.is_empty() {
                        write_json_newline(out, indent, level);
                    }
                }
                out.push(b']');
            }
            Self::Object(entries) => {
                out.push(b'{');
                if !entries.is_empty() {
                    let next = level + 1;
                    for (i, (k, v)) in entries.iter().enumerate() {
                        if i > 0 {
                            out.push(b',');
                        }
                        if !indent.is_empty() {
                            write_json_newline(out, indent, next);
                        }
                        write_json_escaped(out, k);
                        out.extend_from_slice(if indent.is_empty() { b":" } else { b": " });
                        v.write_text_inner(out, indent, next)
                            .map_err(|e| e.prepend_key(k))?;
                    }
                    if !indent.is_empty() {
                        write_json_newline(out, indent, level);
                    }
                }
                out.push(b'}');
            }
        }
        Ok(())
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
}

/// Reads an in-memory BAML `json` [`Value`] onto `tape`, exactly as
/// [`JsonNode::from_baml_json`] reads it into a tree: the same checks in the
/// same order, the same errors and paths, `NaN`/`±Infinity` kept, maps read
/// through seqlock snapshots. A map's keys are distinct strings, so the
/// tape's objects never repeat a key.
pub(crate) unsafe fn read_baml_json_tape(
    w: &mut OSWorker,
    tape: &mut Tape,
    val: Value,
) -> Result<(), DecodeErr> {
    tape.clear();
    let mut active = Vec::new();
    unsafe { read_baml_json_tape_depth(w, tape, val, &mut active, 0) }
}

unsafe fn read_baml_json_tape_depth(
    w: &mut OSWorker,
    tape: &mut Tape,
    val: Value,
    active: &mut Vec<usize>,
    depth: usize,
) -> Result<(), DecodeErr> {
    if depth >= MAX_RECURSION_DEPTH {
        return Err(DecodeErr::new("maximum JSON nesting depth exceeded"));
    }
    let val = unwrap_cells(val).unwrap_or(val);
    if val.is_null() {
        tape.nodes.push(TapeNode::Null);
        return Ok(());
    }
    if let Some(b) = val.as_boolean() {
        tape.nodes.push(TapeNode::Bool(b));
        return Ok(());
    }
    if let Some(i) = val.as_int() {
        tape.nodes.push(TapeNode::Int(i));
        return Ok(());
    }
    if let Some(f) = val.as_float() {
        tape.nodes.push(TapeNode::Float(f));
        return Ok(());
    }
    let Some(layout) = (unsafe { value_layout(val) }) else {
        return Err(DecodeErr::new("value is not a valid JSON value"));
    };
    match layout {
        ObjectLayout::BigInt => {
            let node = tape.push_bigint(unsafe { bigint_to_num(val) });
            tape.nodes.push(node);
            Ok(())
        }
        ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice => {
            let (start, len) = tape.push_text(unsafe { read_str(val).unwrap_or("") });
            tape.nodes.push(TapeNode::Str { start, len });
            Ok(())
        }
        ObjectLayout::Array => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                return Err(DecodeErr::new("cyclic JSON value"));
            }
            let mark = w.root_mark();
            let r_arr = w.push_root(val);
            active.push(r_arr);
            let at = tape.nodes.len();
            tape.nodes.push(TapeNode::Null);
            let mut i = 0u32;
            let res = loop {
                let cur_arr = value_as_raw_ptr(w.get_root(r_arr)).cast::<ArrayObject>();
                let (cur_len, st) = unsafe { snapshot_array_len_and_storage(cur_arr) };
                if i as usize >= cur_len {
                    break Ok(());
                }
                let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                let elem = unsafe { (*data.add(i as usize)).get_relaxed() };
                if let Err(e) =
                    unsafe { read_baml_json_tape_depth(w, tape, elem, active, depth + 1) }
                {
                    break Err(e.prepend_index(i as usize));
                }
                i += 1;
            };
            active.pop();
            w.pop_roots_to(mark);
            res?;
            let end = tape.next_index();
            tape.nodes[at] = TapeNode::Array { len: i, end };
            Ok(())
        }
        ObjectLayout::Map => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                return Err(DecodeErr::new("cyclic JSON value"));
            }
            let mark = w.root_mark();
            let r_map = w.push_root(val);
            active.push(r_map);
            let snapshot = unsafe { snapshot_map_entries_rooted(w, r_map) };
            let first_entry_root = w.root_mark();
            for &(k, v, _) in &snapshot {
                w.push_root(k);
                w.push_root(v);
            }
            let at = tape.nodes.len();
            tape.nodes.push(TapeNode::Null);
            let mut res = Ok(());
            for n in 0..snapshot.len() {
                let kv = w.get_root(first_entry_root + 2 * n);
                let Some(k_str) = (unsafe { read_str(kv) }) else {
                    res = Err(DecodeErr::new("JSON objects require string keys"));
                    break;
                };
                let (start, len) = tape.push_text(k_str);
                tape.nodes.push(TapeNode::Str { start, len });
                let vv = w.get_root(first_entry_root + 2 * n + 1);
                if let Err(e) = unsafe { read_baml_json_tape_depth(w, tape, vv, active, depth + 1) }
                {
                    let key = tape.str_at(start, len).to_owned();
                    res = Err(e.prepend_key(&key));
                    break;
                }
            }
            active.pop();
            w.pop_roots_to(mark);
            res?;
            let end = tape.next_index();
            #[allow(clippy::cast_possible_truncation)]
            let len = snapshot.len() as u32;
            tape.nodes[at] = TapeNode::Object { len, end };
            Ok(())
        }
        _ => Err(DecodeErr::new(format!(
            "expected JSON value, got runtime layout {layout:?}"
        ))),
    }
}

/// A JSON number as the decoder reads it.
#[derive(Clone, Copy)]
pub(crate) enum JsonNum<'a> {
    Int(i64),
    BigInt(&'a BigInt),
    Float(f64),
}

/// One JSON value the typed decoder reads: a [`JsonNode`] (the hook driver's
/// owned tree) or a [`TapeRef`] (text parsed by [`Tape`]). Both read the same:
/// an object's `get` finds the value a repeated key ends with.
pub(crate) trait JsonSrc<'a>: Copy {
    type Items: Iterator<Item = Self>;
    type Members: Iterator<Item = (&'a str, Self)>;
    /// Where [`JsonSrc::get_next`] looks first.
    type Cursor: Default;

    fn kind(self) -> JsonKind;
    fn number(self) -> Option<JsonNum<'a>>;
    fn as_bool(self) -> Option<bool>;
    fn as_str(self) -> Option<&'a str>;
    /// An array's length and elements.
    fn items(self) -> Option<(usize, Self::Items)>;
    /// An object's member count and members (key, value), in order.
    fn members(self) -> Option<(usize, Self::Members)>;
    /// An object's value under `key`.
    fn get(self, key: &str) -> Option<Self>;
    /// [`JsonSrc::get`], looking first at the entry after the one the
    /// previous call with `cursor` on this same object found: a class's
    /// fields usually come in the order the class declares them.
    fn get_next(self, key: &str, cursor: &mut Self::Cursor) -> Option<Self>;
    /// Builds the dynamic `json` value.
    fn to_baml_json(self, w: &mut OSWorker) -> Value;

    fn is_null(self) -> bool {
        self.kind() == JsonKind::Null
    }

    fn as_i64(self) -> Option<i64> {
        match self.number()? {
            JsonNum::Int(i) => Some(i),
            JsonNum::BigInt(bi) => i64::try_from(bi).ok(),
            JsonNum::Float(_) => None,
        }
    }

    fn as_f64(self) -> Option<f64> {
        match self.number()? {
            JsonNum::Float(f) => Some(f),
            #[allow(clippy::cast_precision_loss)]
            JsonNum::Int(i) => Some(i as f64),
            JsonNum::BigInt(bi) => bi.to_string().parse::<f64>().ok(),
        }
    }

    /// The value as error messages show it.
    fn summary(self) -> String {
        match self.kind() {
            JsonKind::Null => "null".to_owned(),
            JsonKind::Bool => self.as_bool().unwrap_or_default().to_string(),
            JsonKind::Number => match self.number() {
                Some(JsonNum::Int(i)) => i.to_string(),
                Some(JsonNum::BigInt(bi)) => bi.to_string(),
                Some(JsonNum::Float(f)) => f.to_string(),
                None => String::new(),
            },
            JsonKind::String => format!("{:?}", self.as_str().unwrap_or_default()),
            JsonKind::Array => "array".to_owned(),
            JsonKind::Object => "object".to_owned(),
        }
    }
}

impl<'a> JsonSrc<'a> for &'a JsonNode {
    type Cursor = ();
    type Items = std::slice::Iter<'a, JsonNode>;
    type Members = std::iter::Map<
        std::slice::Iter<'a, (String, JsonNode)>,
        fn(&'a (String, JsonNode)) -> (&'a str, &'a JsonNode),
    >;

    fn kind(self) -> JsonKind {
        match self {
            JsonNode::Null => JsonKind::Null,
            JsonNode::Bool(_) => JsonKind::Bool,
            JsonNode::Int(_) | JsonNode::BigInt(_) | JsonNode::Float(_) => JsonKind::Number,
            JsonNode::String(_) => JsonKind::String,
            JsonNode::Array(_) => JsonKind::Array,
            JsonNode::Object(_) => JsonKind::Object,
        }
    }

    fn number(self) -> Option<JsonNum<'a>> {
        match self {
            JsonNode::Int(i) => Some(JsonNum::Int(*i)),
            JsonNode::BigInt(bi) => Some(JsonNum::BigInt(bi)),
            JsonNode::Float(f) => Some(JsonNum::Float(*f)),
            _ => None,
        }
    }

    fn as_bool(self) -> Option<bool> {
        JsonNode::as_bool(self)
    }

    fn as_str(self) -> Option<&'a str> {
        JsonNode::as_str(self)
    }

    fn items(self) -> Option<(usize, Self::Items)> {
        match self {
            JsonNode::Array(items) => Some((items.len(), items.iter())),
            _ => None,
        }
    }

    fn members(self) -> Option<(usize, Self::Members)> {
        match self {
            JsonNode::Object(entries) => {
                Some((entries.len(), entries.iter().map(|(k, v)| (k.as_str(), v))))
            }
            _ => None,
        }
    }

    fn get(self, key: &str) -> Option<Self> {
        match self {
            JsonNode::Object(entries) => JsonNode::object_get(entries, key),
            _ => None,
        }
    }

    fn get_next(self, key: &str, (): &mut ()) -> Option<Self> {
        self.get(key)
    }

    fn to_baml_json(self, w: &mut OSWorker) -> Value {
        JsonNode::to_baml_json(self, w)
    }
}

thread_local! {
    /// Reused tape for `decode`, so a call does not grow fresh buffers.
    static JSON_TAPE: std::cell::Cell<Tape> = const { std::cell::Cell::new(Tape::new()) };
}

/// Largest tape kept for the next call; a bigger one is freed.
const JSON_TAPE_KEEP_NODES: usize = 1 << 16;

/// The thread's tape, empty or holding the last document. A nested call
/// gets a fresh one.
pub(crate) fn take_json_tape() -> Tape {
    JSON_TAPE.with(std::cell::Cell::take)
}

/// Returns a tape from [`take_json_tape`] for the next call.
pub(crate) fn put_json_tape(tape: Tape) {
    if tape.nodes.capacity() <= JSON_TAPE_KEEP_NODES && tape.text.capacity() <= JSON_TEXT_BUF_KEEP {
        JSON_TAPE.with(|t| t.set(tape));
    }
}

/// A node of a [`Tape`].
#[derive(Clone, Copy)]
pub(crate) struct TapeRef<'a> {
    tape: &'a Tape,
    idx: u32,
}

impl<'a> TapeRef<'a> {
    pub(crate) const fn root(tape: &'a Tape) -> Self {
        Self { tape, idx: 0 }
    }

    fn node(self) -> TapeNode {
        self.tape.nodes[self.idx as usize]
    }

    /// The index after this node's subtree.
    fn end(self) -> u32 {
        match self.node() {
            TapeNode::Array { end, .. } | TapeNode::Object { end, .. } => end,
            _ => self.idx + 1,
        }
    }

    /// Converts this subtree into the hook driver's owned [`JsonNode`].
    pub(crate) fn to_node(self) -> JsonNode {
        match self.node() {
            TapeNode::Null => JsonNode::Null,
            TapeNode::Bool(b) => JsonNode::Bool(b),
            TapeNode::Int(i) => JsonNode::Int(i),
            TapeNode::BigInt(n) => JsonNode::BigInt(self.tape.bigints[n as usize].clone()),
            TapeNode::Float(f) => JsonNode::Float(f),
            TapeNode::Str { start, len } => {
                JsonNode::String(self.tape.str_at(start, len).to_owned())
            }
            TapeNode::Array { .. } => JsonNode::Array(
                self.items()
                    .map(|(_, items)| items.map(Self::to_node).collect())
                    .unwrap_or_default(),
            ),
            TapeNode::Object { .. } => JsonNode::Object(
                self.members()
                    .map(|(_, entries)| entries.map(|(k, v)| (k.to_owned(), v.to_node())).collect())
                    .unwrap_or_default(),
            ),
        }
    }

    fn to_baml_json_with_ty(self, w: &mut OSWorker, json_ty: ThinPtr<TypeObject>) -> Value {
        match self.node() {
            TapeNode::Null => Value::NULL,
            TapeNode::Bool(b) => Value::boolean(b),
            TapeNode::Int(i) => Value::int(i),
            TapeNode::BigInt(n) => alloc_num_bigint(w, &self.tape.bigints[n as usize]),
            TapeNode::Float(f) => Value::float(f),
            TapeNode::Str { start, len } => w.alloc_string_val(self.tape.str_at(start, len)),
            TapeNode::Array { len, .. } => {
                let mark = w.root_mark();
                let arr = w.alloc_array_val(len as usize, json_ty);
                let r_arr = w.push_root(arr);
                for item in TapeItems::new(self) {
                    let elem = item.to_baml_json_with_ty(w, json_ty);
                    let cur_arr = w.get_root(r_arr);
                    unsafe { array_push(w, cur_arr, elem) };
                }
                let out = w.get_root(r_arr);
                w.pop_roots_to(mark);
                out
            }
            TapeNode::Object { len, .. } => {
                let mark = w.root_mark();
                let str_ty = w.sentinels().string_type;
                let map = w.alloc_map_val(len as usize, str_ty, json_ty);
                let r_map = w.push_root(map);
                for (k, v) in TapeMembers::new(self) {
                    let key = w.alloc_string_val(k);
                    let r_key = w.push_root(key);
                    let val = v.to_baml_json_with_ty(w, json_ty);
                    let cur_map = w.get_root(r_map);
                    let cur_key = w.get_root(r_key);
                    unsafe { map_set(w, cur_map, cur_key, val) };
                    w.pop_roots_to(r_map + 1);
                }
                let out = w.get_root(r_map);
                w.pop_roots_to(mark);
                out
            }
        }
    }
}

/// The elements of a tape array.
pub(crate) struct TapeItems<'a> {
    tape: &'a Tape,
    next: u32,
    left: u32,
}

impl<'a> TapeItems<'a> {
    fn new(array: TapeRef<'a>) -> Self {
        let left = match array.node() {
            TapeNode::Array { len, .. } => len,
            _ => 0,
        };
        Self {
            tape: array.tape,
            next: array.idx + 1,
            left,
        }
    }
}

impl<'a> Iterator for TapeItems<'a> {
    type Item = TapeRef<'a>;

    fn next(&mut self) -> Option<TapeRef<'a>> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        let item = TapeRef {
            tape: self.tape,
            idx: self.next,
        };
        self.next = item.end();
        Some(item)
    }
}

/// The members (key, value) of a tape object.
pub(crate) struct TapeMembers<'a> {
    tape: &'a Tape,
    next: u32,
    left: u32,
}

impl<'a> TapeMembers<'a> {
    fn new(object: TapeRef<'a>) -> Self {
        let left = match object.node() {
            TapeNode::Object { len, .. } => len,
            _ => 0,
        };
        Self {
            tape: object.tape,
            next: object.idx + 1,
            left,
        }
    }
}

impl<'a> Iterator for TapeMembers<'a> {
    type Item = (&'a str, TapeRef<'a>);

    fn next(&mut self) -> Option<(&'a str, TapeRef<'a>)> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        let TapeNode::Str { start, len } = self.tape.nodes[self.next as usize] else {
            unreachable!("an object entry starts with its key");
        };
        let value = TapeRef {
            tape: self.tape,
            idx: self.next + 1,
        };
        self.next = value.end();
        Some((self.tape.str_at(start, len), value))
    }
}

impl<'a> JsonSrc<'a> for TapeRef<'a> {
    type Cursor = u32;
    type Items = TapeItems<'a>;
    type Members = TapeMembers<'a>;

    fn kind(self) -> JsonKind {
        match self.node() {
            TapeNode::Null => JsonKind::Null,
            TapeNode::Bool(_) => JsonKind::Bool,
            TapeNode::Int(_) | TapeNode::BigInt(_) | TapeNode::Float(_) => JsonKind::Number,
            TapeNode::Str { .. } => JsonKind::String,
            TapeNode::Array { .. } => JsonKind::Array,
            TapeNode::Object { .. } => JsonKind::Object,
        }
    }

    fn number(self) -> Option<JsonNum<'a>> {
        match self.node() {
            TapeNode::Int(i) => Some(JsonNum::Int(i)),
            TapeNode::BigInt(n) => Some(JsonNum::BigInt(&self.tape.bigints[n as usize])),
            TapeNode::Float(f) => Some(JsonNum::Float(f)),
            _ => None,
        }
    }

    fn as_bool(self) -> Option<bool> {
        match self.node() {
            TapeNode::Bool(b) => Some(b),
            _ => None,
        }
    }

    fn as_str(self) -> Option<&'a str> {
        match self.node() {
            TapeNode::Str { start, len } => Some(self.tape.str_at(start, len)),
            _ => None,
        }
    }

    fn items(self) -> Option<(usize, TapeItems<'a>)> {
        match self.node() {
            TapeNode::Array { len, .. } => Some((len as usize, TapeItems::new(self))),
            _ => None,
        }
    }

    fn members(self) -> Option<(usize, TapeMembers<'a>)> {
        match self.node() {
            TapeNode::Object { len, .. } => Some((len as usize, TapeMembers::new(self))),
            _ => None,
        }
    }

    /// Objects on a tape never repeat a key, so the first match is the only one.
    fn get(self, key: &str) -> Option<Self> {
        TapeMembers::new(self)
            .find(|&(k, _)| k == key)
            .map(|(_, v)| v)
    }

    /// The cursor is the tape index of the entry after the last one found,
    /// `0` before any. Keys never repeat, so the first match is the match.
    fn get_next(self, key: &str, cursor: &mut u32) -> Option<Self> {
        let TapeNode::Object { end, .. } = self.node() else {
            return None;
        };
        if *cursor > self.idx
            && *cursor < end
            && let TapeNode::Str { start, len } = self.tape.nodes[*cursor as usize]
            && self.tape.str_at(start, len) == key
        {
            let value = TapeRef {
                tape: self.tape,
                idx: *cursor + 1,
            };
            *cursor = value.end();
            return Some(value);
        }
        let mut at = self.idx + 1;
        while at < end {
            let value = TapeRef {
                tape: self.tape,
                idx: at + 1,
            };
            let next = value.end();
            if let TapeNode::Str { start, len } = self.tape.nodes[at as usize]
                && self.tape.str_at(start, len) == key
            {
                *cursor = next;
                return Some(value);
            }
            at = next;
        }
        None
    }

    fn to_baml_json(self, w: &mut OSWorker) -> Value {
        let json_ty = dynamic_json_elem_type(w);
        self.to_baml_json_with_ty(w, json_ty)
    }
}

fn write_json_newline(out: &mut Vec<u8>, indent: &[u8], level: usize) {
    out.push(b'\n');
    for _ in 0..level {
        out.extend_from_slice(indent);
    }
}

/// Whether any of the eight bytes in `word` is `"`, `\`, or below `0x20`: the
/// bytes JSON text must escape. Exact as a whole-word test (each `has_*` below
/// only misflags bytes above a byte it flags correctly).
#[inline]
pub(crate) const fn word_needs_escape(word: u64) -> bool {
    const ONES: u64 = 0x0101_0101_0101_0101;
    const HIGH: u64 = 0x8080_8080_8080_8080;
    let below_space = word.wrapping_sub(ONES * 0x20) & !word;
    let quote = word ^ (ONES * 0x22); // `"`
    let backslash = word ^ (ONES * 0x5c); // `\`
    let has_quote = quote.wrapping_sub(ONES) & !quote;
    let has_backslash = backslash.wrapping_sub(ONES) & !backslash;
    (below_space | has_quote | has_backslash) & HIGH != 0
}

fn write_json_escaped(out: &mut Vec<u8>, text: &str) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.reserve(text.len() + 2);
    out.push(b'"');
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        let word = match bytes.get(i..i + 8) {
            Some(chunk) => u64::from_le_bytes(chunk.try_into().unwrap_or([0; 8])),
            // The last bytes, padded with spaces, which need no escape.
            None => {
                let mut tail = [b' '; 8];
                tail[..bytes.len() - i].copy_from_slice(&bytes[i..]);
                u64::from_le_bytes(tail)
            }
        };
        if !word_needs_escape(word) {
            i += 8;
            continue;
        }
        let at = i;
        let byte = bytes[at];
        i += 1;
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
        out.extend_from_slice(&bytes[start..at]);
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
        start = i;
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
        JsonTy::Template(tt) => {
            let ctx = RuntimeTypeContext::from_worker(w);
            tt.substitute(type_args, &ctx)
                .unwrap_or(RealizedTy::Unknown)
        }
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
}

impl DecodeErr {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            path: String::new(),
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
            if cls_ref.kind().contains(ClassKind::RUST) {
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
pub(crate) enum JsonKind {
    Null,
    Bool,
    Number,
    String,
    Array,
    Object,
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
        RealizedTy::Class(head, _) => {
            if kind == JsonKind::Object {
                return Some(UnionFit::Keys);
            }
            // A class with a custom `FromJson` hook can decode non-object JSON values
            // (e.g. `Tag::from_json(1)`), ranked below matching primitives.
            let cls = unsafe { head.declaration().cast::<ClassObject>().as_ref() };
            lookup_class_hook(w, cls, HookKind::FromJson).map(|_| UnionFit::Any)
        }
        RealizedTy::Map { .. } | RealizedTy::Interface(..) => {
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

fn matched_object_keys<'a, N: JsonSrc<'a>>(
    w: &OSWorker,
    ty: &RealizedTy<TypeHead>,
    node: N,
    aliased: bool,
    within: &mut Vec<usize>,
) -> usize {
    if is_any_member(w, ty) {
        return 0;
    }
    match ty {
        RealizedTy::Map { .. } => node.members().map_or(0, |(len, _)| len),
        RealizedTy::Class(head, _) => {
            let cls_ref = unsafe { head.declaration().cast::<ClassObject>().as_ref() };
            let mut count = 0usize;
            for field in cls_ref.fields() {
                if aliased && field.attrs.skip {
                    continue;
                }
                let key = field_json_key(field, aliased);
                if node.get(key).is_some() {
                    count += 1;
                }
            }
            count
        }
        RealizedTy::Union(members) => members
            .iter()
            .map(|m| matched_object_keys(w, m, node, aliased, within))
            .max()
            .unwrap_or(0),
        RealizedTy::TypeAlias(head) => {
            let addr = head.declaration().addr().as_ptr() as usize;
            if within.contains(&addr) {
                return 0;
            }
            let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
            within.push(addr);
            let n = matched_object_keys(w, &alias.definition, node, aliased, within);
            within.pop();
            n
        }
        _ => 0,
    }
}

/// Filters and ranks union member indices best-first (stable descending, preserving
/// declaration order on ties), mirroring `bex_vm/src/package_baml/json/union.rs`.
pub(crate) fn rank_union_candidates<'a, 't, N: JsonSrc<'a>, T>(
    w: &OSWorker,
    node: N,
    members: &'t [T],
    member_ty: impl Fn(&'t T) -> JsonTy<'t>,
    type_args: &[RealizedTy<TypeHead>],
    aliased: bool,
) -> Vec<usize> {
    let kind = node.kind();
    let mut ranked: Vec<(usize, u64)> = Vec::with_capacity(members.len());
    let mut within = Vec::new();
    for (idx, m) in members.iter().enumerate() {
        let substituted;
        let realized = match member_ty(m) {
            JsonTy::Realized(r) => r,
            ty => {
                substituted = realize_json_ty(w, ty, type_args);
                &substituted
            }
        };
        within.clear();
        let Some(fit) = member_fit(w, realized, kind, &mut within) else {
            continue;
        };
        let score = match fit {
            UnionFit::Any => 0,
            UnionFit::Rank(r) => 1 + u64::from(r),
            UnionFit::Keys => {
                within.clear();
                1 + if kind == JsonKind::Object {
                    matched_object_keys(w, realized, node, aliased, &mut within) as u64
                } else {
                    0
                }
            }
        };
        ranked.push((idx, score));
    }
    ranked.sort_by(|(_, a), (_, b)| b.cmp(a));
    ranked.into_iter().map(|(idx, _)| idx).collect()
}

// ============================================================================
// Fast-Path Decode (`JsonNode` -> BAML `Value`)
// ============================================================================

/// Fast-path typed decode of a [`JsonNode`]; bails with [`FastDecodeErr::NeedsResumable`]
/// on the first encountered custom `FromJson` hook.
pub(crate) unsafe fn parse_json_node_fast<'a, N: JsonSrc<'a>>(
    worker: &mut OSWorker,
    node: N,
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
    let serde_val: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid JSON: {e}"))?;
    let node = JsonNode::from_serde(serde_val)?;
    let jty = unsafe { ty_from_ptr(ty) };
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
    let serde_val: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid JSON: {e}"))?;
    let node = JsonNode::from_serde(serde_val)?;
    let jty = unsafe { ty_from_ptr(ty) };
    let opts = JsonReadOpts {
        aliased: false,
        skip_top_custom_hook: true,
    };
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

pub(crate) fn decode_bigint_node<'a, N: JsonSrc<'a>>(node: N) -> Option<BigInt> {
    match node.number() {
        Some(JsonNum::Int(i)) => Some(BigInt::from(i)),
        Some(JsonNum::BigInt(bi)) => Some(bi.clone()),
        Some(JsonNum::Float(_)) => None,
        None => node.as_str().and_then(parse_decimal_bigint),
    }
}

pub(crate) fn decode_literal_value<'a, N: JsonSrc<'a>>(
    worker: &mut OSWorker,
    node: N,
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

unsafe fn decode_class_fast<'a, N: JsonSrc<'a>>(
    worker: &mut OSWorker,
    node: N,
    class: ThinPtr<ClassObject>,
    child_type_args: &[RealizedTy<TypeHead>],
    depth: usize,
    opts: JsonReadOpts,
) -> Result<Value, FastDecodeErr> {
    let cls_ref = unsafe { class.as_ref() };

    if !opts.skip_top_custom_hook
        && lookup_class_hook(worker, cls_ref, HookKind::FromJson).is_some()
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

    if node.kind() != JsonKind::Object {
        return Err(DecodeErr::new(format!(
            "expected JSON object for class `{}`, got {}",
            &**cls_ref.name(),
            node.summary()
        ))
        .into());
    }

    let ta_count = usize::from(*cls_ref.type_args());
    let fields = cls_ref.fields();

    let mark = worker.root_mark();
    let inst = unsafe { worker.alloc_instance_val(class) };
    let r_inst = worker.push_root(inst);
    store_class_type_args(worker, r_inst, ta_count, child_type_args);

    let child_opts = JsonReadOpts {
        aliased: opts.aliased,
        skip_top_custom_hook: false,
    };

    let mut cursor = N::Cursor::default();
    for (i, field) in fields.iter().enumerate() {
        let field_ty = JsonTy::Template(&field.ty);
        if opts.aliased && field.attrs.skip {
            let realized_fty = realize_json_ty(worker, field_ty, child_type_args);
            let mut within = Vec::new();
            let Some(empty_val) = empty_value_for_ty(worker, &realized_fty, &mut within) else {
                worker.pop_roots_to(mark);
                return Err(DecodeErr::new(format!(
                    "@skip field `{}` on class `{}` has no empty value",
                    &*field.name,
                    &**cls_ref.name()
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
        let field_val = if let Some(field_node) = node.get_next(lookup_name, &mut cursor) {
            match unsafe {
                parse_json_node_depth_fast(
                    worker,
                    field_node,
                    field_ty,
                    child_type_args,
                    depth + 1,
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
            return Err(DecodeErr::new(format!(
                "missing required field `{lookup_name}` on class `{}`",
                &**cls_ref.name()
            ))
            .prepend_field(lookup_name)
            .into());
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

unsafe fn decode_array_fast<'a, N: JsonSrc<'a>>(
    worker: &mut OSWorker,
    node: N,
    elem_ty: JsonTy<'_>,
    type_args: &[RealizedTy<TypeHead>],
    depth: usize,
    opts: JsonReadOpts,
) -> Result<Value, FastDecodeErr> {
    let Some((len, items)) = node.items() else {
        return Err(DecodeErr::new(format!("expected JSON array, got {}", node.summary())).into());
    };

    let mark = worker.root_mark();
    let elem_ty_ptr = realize_json_ty_to_type_ptr(worker, elem_ty, type_args);
    let arr = worker.alloc_array_val(len, elem_ty_ptr);
    let r_arr = worker.push_root(arr);
    let child_opts = JsonReadOpts {
        aliased: opts.aliased,
        skip_top_custom_hook: false,
    };

    for (i, item) in items.enumerate() {
        let elem = match unsafe {
            parse_json_node_depth_fast(worker, item, elem_ty, type_args, depth + 1, child_opts)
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

unsafe fn decode_map_fast<'a, N: JsonSrc<'a>>(
    worker: &mut OSWorker,
    node: N,
    key_ty: JsonTy<'_>,
    val_ty: JsonTy<'_>,
    type_args: &[RealizedTy<TypeHead>],
    depth: usize,
    opts: JsonReadOpts,
) -> Result<Value, FastDecodeErr> {
    let Some((len, entries)) = node.members() else {
        return Err(DecodeErr::new(format!(
            "expected JSON object for map, got {}",
            node.summary()
        ))
        .into());
    };

    let mark = worker.root_mark();
    let map = alloc_typed_map(worker, len, key_ty, val_ty, type_args);
    let r_map = worker.push_root(map);
    let child_opts = JsonReadOpts {
        aliased: opts.aliased,
        skip_top_custom_hook: false,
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
            parse_json_node_depth_fast(worker, v, val_ty, type_args, depth + 1, child_opts)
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

unsafe fn decode_tuple_fast<'a, N: JsonSrc<'a>>(
    worker: &mut OSWorker,
    node: N,
    elem_tys: &[JsonTy<'_>],
    type_args: &[RealizedTy<TypeHead>],
    depth: usize,
    opts: JsonReadOpts,
) -> Result<Value, FastDecodeErr> {
    let Some((len, items)) = node.items() else {
        return Err(DecodeErr::new(format!(
            "expected JSON array for tuple, got {}",
            node.summary()
        ))
        .into());
    };
    if len != elem_tys.len() {
        return Err(DecodeErr::new(format!(
            "tuple length mismatch: expected {}, got {}",
            elem_tys.len(),
            len
        ))
        .into());
    }
    let mark = worker.root_mark();
    let child_opts = JsonReadOpts {
        aliased: opts.aliased,
        skip_top_custom_hook: false,
    };
    let mut elem_roots = Vec::with_capacity(elem_tys.len());
    for (i, (item, &elem_ty)) in items.zip(elem_tys.iter()).enumerate() {
        let v = match unsafe {
            parse_json_node_depth_fast(worker, item, elem_ty, type_args, depth + 1, child_opts)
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

/// The text of a string literal type.
fn string_literal(ty: JsonTy<'_>) -> Option<&str> {
    match ty {
        JsonTy::Realized(RealizedTy::Literal(Literal::String(s), _))
        | JsonTy::Template(TyTemplate::Literal(Literal::String(s), _)) => Some(s),
        _ => None,
    }
}

unsafe fn decode_union_fast<'a, 't, N: JsonSrc<'a>, T>(
    worker: &mut OSWorker,
    node: N,
    members: &'t [T],
    member_ty: impl Fn(&'t T) -> JsonTy<'t> + Copy,
    type_args: &[RealizedTy<TypeHead>],
    depth: usize,
    opts: JsonReadOpts,
) -> Result<Value, FastDecodeErr> {
    if members.is_empty() {
        return Err(DecodeErr::new("empty union type").into());
    }
    if node.is_null()
        && members
            .iter()
            .any(|m| ty_accepts_null(worker, member_ty(m), type_args))
    {
        return Ok(Value::NULL);
    }
    let child_opts = JsonReadOpts {
        aliased: opts.aliased,
        skip_top_custom_hook: false,
    };
    let mut non_null = members
        .iter()
        .map(member_ty)
        .filter(|&m| !ty_is_null(m, type_args));
    if let (Some(only), None) = (non_null.next(), non_null.next())
        && members.len() > 1
    {
        return unsafe {
            parse_json_node_depth_fast(worker, node, only, type_args, depth + 1, child_opts)
        };
    }

    // Every member of a union of string literals (`"add" | "sub"`) ranks the
    // same, so they are tried in declaration order: the first equal one is
    // the value, and with none the error is the last member's.
    if depth + 1 < MAX_RECURSION_DEPTH
        && let Some(last) = members.last().and_then(|m| string_literal(member_ty(m)))
        && members
            .iter()
            .all(|m| string_literal(member_ty(m)).is_some())
    {
        let Some(s) = node.as_str() else {
            return Err(DecodeErr::new("value did not match any union variant ()").into());
        };
        if members
            .iter()
            .any(|m| string_literal(member_ty(m)) == Some(s))
        {
            return Ok(worker.alloc_string_val(s));
        }
        return Err(DecodeErr::new(format!(
            "value did not match any union variant (expected literal string \"{last}\", got {})",
            node.summary()
        ))
        .into());
    }

    let order = rank_union_candidates(worker, node, members, member_ty, type_args, opts.aliased);
    let mut last_err = None;
    for idx in order {
        match unsafe {
            parse_json_node_depth_fast(
                worker,
                node,
                member_ty(&members[idx]),
                type_args,
                depth + 1,
                child_opts,
            )
        } {
            Ok(v) => return Ok(v),
            Err(FastDecodeErr::NeedsResumable) => return Err(FastDecodeErr::NeedsResumable),
            Err(FastDecodeErr::Decode(e)) => {
                let _ = worker.take_exception();
                last_err = Some(e);
            }
        }
    }
    let last_err = last_err
        .map(DecodeErr::into_display_string)
        .unwrap_or_default();
    Err(DecodeErr::new(format!(
        "value did not match any union variant ({last_err})"
    ))
    .into())
}

pub(crate) unsafe fn parse_json_node_depth_fast<'a, N: JsonSrc<'a>>(
    worker: &mut OSWorker,
    node: N,
    ty: JsonTy<'_>,
    type_args: &[RealizedTy<TypeHead>],
    depth: usize,
    opts: JsonReadOpts,
) -> Result<Value, FastDecodeErr> {
    if depth >= MAX_RECURSION_DEPTH {
        return Err(DecodeErr::new("maximum JSON nesting depth exceeded").into());
    }

    match ty {
        JsonTy::Dynamic => Ok(node.to_baml_json(worker)),
        JsonTy::Realized(rty) => match rty {
            RealizedTy::Unknown => Ok(node.to_baml_json(worker)),
            RealizedTy::Never => Err(DecodeErr::new("cannot parse value of type `never`").into()),
            RealizedTy::Null => {
                if node.is_null() {
                    Ok(Value::NULL)
                } else {
                    Err(DecodeErr::new(format!("expected `null`, got {}", node.summary())).into())
                }
            }
            RealizedTy::Bool => match node.as_bool() {
                Some(b) => Ok(Value::boolean(b)),
                None => {
                    Err(DecodeErr::new(format!("expected `bool`, got {}", node.summary())).into())
                }
            },
            RealizedTy::Int => match node.number() {
                Some(JsonNum::Int(i)) => Ok(Value::int(i)),
                Some(JsonNum::BigInt(bi)) => i64::try_from(bi).map(Value::int).map_err(|_| {
                    DecodeErr::new(format!("expected 64-bit integer, got {}", node.summary()))
                        .into()
                }),
                _ => Err(DecodeErr::new(format!("expected `int`, got {}", node.summary())).into()),
            },
            RealizedTy::Bigint => decode_bigint_node(node)
                .map(|bi| alloc_num_bigint(worker, &bi))
                .ok_or_else(|| {
                    DecodeErr::new(format!("expected `bigint`, got {}", node.summary())).into()
                }),
            RealizedTy::Float => node.as_f64().map(Value::float).ok_or_else(|| {
                DecodeErr::new(format!("expected `float`, got {}", node.summary())).into()
            }),
            RealizedTy::String => match node.as_str() {
                Some(s) => Ok(worker.alloc_string_val(s)),
                None => {
                    Err(DecodeErr::new(format!("expected `string`, got {}", node.summary())).into())
                }
            },
            RealizedTy::Literal(lit, _) => Ok(decode_literal_value(worker, node, lit)?),
            RealizedTy::Union(members) => unsafe {
                decode_union_fast(
                    worker,
                    node,
                    members,
                    JsonTy::Realized,
                    type_args,
                    depth,
                    opts,
                )
            },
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
                let Some(s) = node.as_str() else {
                    return Err(DecodeErr::new(format!(
                        "expected JSON string for enum, got {}",
                        node.summary()
                    ))
                    .into());
                };
                let en = unsafe { head.declaration().cast::<EnumObject>() };
                Ok(unsafe { parse_enum_variant_str(en, s, opts.aliased) }
                    .map_err(DecodeErr::new)?)
            }
            RealizedTy::EnumVariant(head, variant_name) => {
                let Some(s) = node.as_str() else {
                    return Err(DecodeErr::new(format!(
                        "expected JSON string for enum variant, got {}",
                        node.summary()
                    ))
                    .into());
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
                    parse_json_node_depth_fast(
                        worker,
                        node,
                        JsonTy::Realized(&alias.definition),
                        &[],
                        depth + 1,
                        opts,
                    )
                }
            }
            other => Err(DecodeErr::new(format!("cannot parse JSON into type `{other:?}`")).into()),
        },
        JsonTy::Template(tt) => match tt {
            TyTemplate::Unknown => Ok(node.to_baml_json(worker)),
            TyTemplate::Never => Err(DecodeErr::new("cannot parse value of type `never`").into()),
            TyTemplate::Null => {
                if node.is_null() {
                    Ok(Value::NULL)
                } else {
                    Err(DecodeErr::new(format!("expected `null`, got {}", node.summary())).into())
                }
            }
            TyTemplate::Bool => match node.as_bool() {
                Some(b) => Ok(Value::boolean(b)),
                None => {
                    Err(DecodeErr::new(format!("expected `bool`, got {}", node.summary())).into())
                }
            },
            TyTemplate::Int => match node.number() {
                Some(JsonNum::Int(i)) => Ok(Value::int(i)),
                Some(JsonNum::BigInt(bi)) => i64::try_from(bi).map(Value::int).map_err(|_| {
                    DecodeErr::new(format!("expected 64-bit integer, got {}", node.summary()))
                        .into()
                }),
                _ => Err(DecodeErr::new(format!("expected `int`, got {}", node.summary())).into()),
            },
            TyTemplate::Bigint => decode_bigint_node(node)
                .map(|bi| alloc_num_bigint(worker, &bi))
                .ok_or_else(|| {
                    DecodeErr::new(format!("expected `bigint`, got {}", node.summary())).into()
                }),
            TyTemplate::Float => node.as_f64().map(Value::float).ok_or_else(|| {
                DecodeErr::new(format!("expected `float`, got {}", node.summary())).into()
            }),
            TyTemplate::String => match node.as_str() {
                Some(s) => Ok(worker.alloc_string_val(s)),
                None => {
                    Err(DecodeErr::new(format!("expected `string`, got {}", node.summary())).into())
                }
            },
            TyTemplate::Literal(lit, _) => Ok(decode_literal_value(worker, node, lit)?),
            TyTemplate::TypeArgRef(idx) => {
                let resolved = type_args
                    .get(*idx as usize)
                    .map_or(JsonTy::Dynamic, JsonTy::Realized);
                unsafe { parse_json_node_depth_fast(worker, node, resolved, &[], depth + 1, opts) }
            }
            TyTemplate::Union(members) => unsafe {
                decode_union_fast(
                    worker,
                    node,
                    members,
                    JsonTy::Template,
                    type_args,
                    depth,
                    opts,
                )
            },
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
                let Some(s) = node.as_str() else {
                    return Err(DecodeErr::new(format!(
                        "expected JSON string for enum, got {}",
                        node.summary()
                    ))
                    .into());
                };
                let en = unsafe { head.declaration().cast::<EnumObject>() };
                Ok(unsafe { parse_enum_variant_str(en, s, opts.aliased) }
                    .map_err(DecodeErr::new)?)
            }
            TyTemplate::EnumVariant(head, variant_name) => {
                let Some(s) = node.as_str() else {
                    return Err(DecodeErr::new(format!(
                        "expected JSON string for enum variant, got {}",
                        node.summary()
                    ))
                    .into());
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
                    parse_json_node_depth_fast(
                        worker,
                        node,
                        JsonTy::Realized(&alias.definition),
                        &[],
                        depth + 1,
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
    Some(DecodeErr { message, path })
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
    let mut active = Vec::new();
    unsafe { value_to_json_node_depth_fast(worker, val, &mut active, 0, opts) }
}

/// Serializes a BAML [`Value`] into a compact JSON string (non-hooked fast path).
pub unsafe fn stringify_json_value(
    worker: &mut OSWorker,
    val: Value,
    _ty: *const TypeObject,
) -> Result<String, String> {
    match unsafe { value_to_json_node_fast(worker, val, JsonWriteOpts::default()) } {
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

// ============================================================================
// Direct Text Writer (BAML `Value` -> JSON text)
// ============================================================================

/// The value has no fast text form: a custom `ToJson` hook, a value with no
/// JSON form, or a non-finite float. The caller writes it by the
/// `JsonNode` path, which reports the error or starts the hook driver.
pub(crate) struct WriteBail;

thread_local! {
    /// Reused output buffer for [`write_value_json`], so a `stringify` call
    /// does not grow a fresh `Vec` from empty.
    static JSON_TEXT_BUF: std::cell::Cell<Vec<u8>> = const { std::cell::Cell::new(Vec::new()) };
}

/// Largest buffer kept for the next call; a bigger one is freed.
const JSON_TEXT_BUF_KEEP: usize = 1 << 20;

/// Writes `val` as JSON text in one walk and allocates the result string.
///
/// Produces exactly the text `value_to_json_node_fast` followed by
/// `JsonNode::write_json_text` produces: the same walk (cell unwrapping,
/// array and map snapshots, field order, `@skip`, `omit_nulls`, renames),
/// the same number formatting (`itoa`, `zmij` as `serde_json` uses), the same
/// escapes. Every case where that path fails or needs a hook is a
/// [`WriteBail`] here instead, and the caller reruns that path for it.
///
/// `r_val` roots the value; containers and map entries are rooted while
/// their children are written, exactly as in the `JsonNode` walk, because
/// map snapshots can reach a safepoint.
pub(crate) unsafe fn write_value_json(
    w: &mut OSWorker,
    r_val: usize,
    indent: &[u8],
    opts: JsonWriteOpts,
) -> Result<Value, WriteBail> {
    let mut out = JSON_TEXT_BUF.with(std::cell::Cell::take);
    out.clear();
    let mut active = Vec::new();
    let val = w.get_root(r_val);
    let res = unsafe {
        JsonTextWriter {
            out: &mut out,
            indent,
        }
        .value(w, val, &mut active, 0, 0, opts)
    };
    let text = res.map(|()| {
        // SAFETY: every byte written is ASCII punctuation, ASCII number text,
        // the indent (validated to spaces, tabs and line breaks), or a run of
        // a `&str` split only at ASCII bytes, so `out` is UTF-8.
        let s = unsafe { std::str::from_utf8_unchecked(&out) };
        w.alloc_string_val(s)
    });
    if out.capacity() <= JSON_TEXT_BUF_KEEP {
        JSON_TEXT_BUF.with(|b| b.set(out));
    }
    text
}

struct JsonTextWriter<'o, 'i> {
    out: &'o mut Vec<u8>,
    indent: &'i [u8],
}

impl JsonTextWriter<'_, '_> {
    fn newline(&mut self, level: usize) {
        if !self.indent.is_empty() {
            write_json_newline(self.out, self.indent, level);
        }
    }

    fn colon(&mut self) {
        self.out
            .extend_from_slice(if self.indent.is_empty() { b":" } else { b": " });
    }

    /// Mirrors `value_to_json_node_depth_fast` arm for arm.
    unsafe fn value(
        &mut self,
        w: &mut OSWorker,
        val: Value,
        active: &mut Vec<usize>,
        depth: usize,
        level: usize,
        opts: JsonWriteOpts,
    ) -> Result<(), WriteBail> {
        if depth >= MAX_RECURSION_DEPTH {
            return Err(WriteBail);
        }
        let val = unwrap_cells(val).unwrap_or(val);
        if val.is_null() {
            self.out.extend_from_slice(b"null");
            return Ok(());
        }
        if let Some(b) = val.as_boolean() {
            self.out
                .extend_from_slice(if b { b"true" } else { b"false" });
            return Ok(());
        }
        if let Some(i) = val.as_int() {
            self.out
                .extend_from_slice(itoa::Buffer::new().format(i).as_bytes());
            return Ok(());
        }
        if let Some(f) = val.as_float() {
            if !f.is_finite() {
                return Err(WriteBail);
            }
            self.out
                .extend_from_slice(zmij::Buffer::new().format_finite(f).as_bytes());
            return Ok(());
        }
        let Some(layout) = (unsafe { value_layout(val) }) else {
            return Err(WriteBail);
        };
        let child_opts = JsonWriteOpts {
            aliased: opts.aliased,
            omit_nulls: opts.omit_nulls,
            skip_top_custom_hook: false,
        };
        match layout {
            ObjectLayout::BigInt => {
                let text = unsafe { bigint_to_num(val) }.to_string();
                self.out.extend_from_slice(text.as_bytes());
                Ok(())
            }
            ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice => {
                write_json_escaped(self.out, unsafe { read_str(val).unwrap_or("") });
                Ok(())
            }
            ObjectLayout::EnumVariant => {
                let ev = unsafe { &*value_as_raw_ptr(val).cast::<EnumVariantObject>() };
                if opts.aliased && ev.attrs.skip {
                    return Err(WriteBail);
                }
                write_json_escaped(self.out, enum_variant_json_key(ev, opts.aliased));
                Ok(())
            }
            ObjectLayout::Array => {
                let raw = value_as_raw_ptr(val);
                if active
                    .iter()
                    .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
                {
                    return Err(WriteBail);
                }
                let mark = w.root_mark();
                let r_arr = w.push_root(val);
                active.push(r_arr);
                self.out.push(b'[');
                let mut i = 0usize;
                let res = loop {
                    let cur_arr = value_as_raw_ptr(w.get_root(r_arr)).cast::<ArrayObject>();
                    let (cur_len, st) = unsafe { snapshot_array_len_and_storage(cur_arr) };
                    if i >= cur_len {
                        break Ok(());
                    }
                    let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                    let elem = unsafe { (*data.add(i)).get_relaxed() };
                    if i > 0 {
                        self.out.push(b',');
                    }
                    self.newline(level + 1);
                    if let Err(e) =
                        unsafe { self.value(w, elem, active, depth + 1, level + 1, child_opts) }
                    {
                        break Err(e);
                    }
                    i += 1;
                };
                active.pop();
                w.pop_roots_to(mark);
                res?;
                if i > 0 {
                    self.newline(level);
                }
                self.out.push(b']');
                Ok(())
            }
            ObjectLayout::Tuple => {
                let raw = value_as_raw_ptr(val);
                if active
                    .iter()
                    .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
                {
                    return Err(WriteBail);
                }
                let mark = w.root_mark();
                let r_tup = w.push_root(val);
                active.push(r_tup);
                let tup = unsafe {
                    ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast()))
                };
                let len = unsafe { *tup.as_ref().len() } as usize;
                self.out.push(b'[');
                let mut res = Ok(());
                for i in 0..len {
                    let cur_raw = value_as_raw_ptr(w.get_root(r_tup));
                    let elem = unsafe { (*tuple_data_ptr(cur_raw).add(i)).value };
                    if i > 0 {
                        self.out.push(b',');
                    }
                    self.newline(level + 1);
                    res = unsafe { self.value(w, elem, active, depth + 1, level + 1, child_opts) };
                    if res.is_err() {
                        break;
                    }
                }
                active.pop();
                w.pop_roots_to(mark);
                res?;
                if len > 0 {
                    self.newline(level);
                }
                self.out.push(b']');
                Ok(())
            }
            ObjectLayout::Map => {
                let raw = value_as_raw_ptr(val);
                if active
                    .iter()
                    .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
                {
                    return Err(WriteBail);
                }
                if check_map_key_type_serializable(w, raw.cast::<MapObject>()).is_err() {
                    return Err(WriteBail);
                }
                let mark = w.root_mark();
                let r_map = w.push_root(val);
                active.push(r_map);
                let snapshot = unsafe { snapshot_map_entries_rooted(w, r_map) };
                let first_entry_root = w.root_mark();
                for &(k, v, _) in &snapshot {
                    w.push_root(k);
                    w.push_root(v);
                }
                self.out.push(b'{');
                let mut res = Ok(());
                for n in 0..snapshot.len() {
                    let key = w.get_root(first_entry_root + 2 * n);
                    if n > 0 {
                        self.out.push(b',');
                    }
                    self.newline(level + 1);
                    if let Some(s) = unsafe { read_str(key) } {
                        write_json_escaped(self.out, s);
                    } else if unsafe { value_layout(key) } == Some(ObjectLayout::EnumVariant) {
                        let ev = unsafe { &*value_as_raw_ptr(key).cast::<EnumVariantObject>() };
                        if opts.aliased && ev.attrs.skip {
                            res = Err(WriteBail);
                            break;
                        }
                        write_json_escaped(self.out, enum_variant_json_key(ev, opts.aliased));
                    } else {
                        res = Err(WriteBail);
                        break;
                    }
                    self.colon();
                    let entry_val = w.get_root(first_entry_root + 2 * n + 1);
                    res = unsafe {
                        self.value(w, entry_val, active, depth + 1, level + 1, child_opts)
                    };
                    if res.is_err() {
                        break;
                    }
                }
                active.pop();
                w.pop_roots_to(mark);
                res?;
                if !snapshot.is_empty() {
                    self.newline(level);
                }
                self.out.push(b'}');
                Ok(())
            }
            ObjectLayout::Instance => {
                let raw = value_as_raw_ptr(val);
                if active
                    .iter()
                    .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
                {
                    return Err(WriteBail);
                }
                let inst = unsafe {
                    ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
                };
                let class = unsafe { *inst.as_ref().class() };
                let cls_ref = unsafe { class.as_ref() };
                if (!opts.skip_top_custom_hook
                    && lookup_class_hook(w, cls_ref, HookKind::ToJson).is_some())
                    || cls_ref.kind().contains(ClassKind::RUST)
                {
                    return Err(WriteBail);
                }
                let mark = w.root_mark();
                let r_inst = w.push_root(val);
                active.push(r_inst);
                let type_args = usize::from(*cls_ref.type_args());
                let fields = cls_ref.fields();
                self.out.push(b'{');
                let mut written = 0usize;
                let mut res = Ok(());
                for (i, field) in fields.iter().enumerate() {
                    if opts.aliased && field.attrs.skip {
                        continue;
                    }
                    let cur_raw = value_as_raw_ptr(w.get_root(r_inst));
                    let raw_fv =
                        unsafe { (*instance_slots_ptr(cur_raw).add(type_args + i)).get_relaxed() };
                    let field_val = unwrap_cells(raw_fv).unwrap_or(raw_fv);
                    if (opts.omit_nulls || field.attrs.json_omit_null) && field_val.is_null() {
                        continue;
                    }
                    if written > 0 {
                        self.out.push(b',');
                    }
                    written += 1;
                    self.newline(level + 1);
                    write_json_escaped(self.out, field_json_key(field, opts.aliased));
                    self.colon();
                    res = unsafe {
                        self.value(w, field_val, active, depth + 1, level + 1, child_opts)
                    };
                    if res.is_err() {
                        break;
                    }
                }
                active.pop();
                w.pop_roots_to(mark);
                res?;
                if written > 0 {
                    self.newline(level);
                }
                self.out.push(b'}');
                Ok(())
            }
            _ => Err(WriteBail),
        }
    }
}

fn key_ty_is_serializable(ty: &RealizedTy<TypeHead>, within: &mut Vec<usize>) -> bool {
    match ty {
        RealizedTy::String
        | RealizedTy::Unknown
        | RealizedTy::Never
        | RealizedTy::Enum(_)
        | RealizedTy::EnumVariant(..)
        | RealizedTy::Literal(Literal::String(_), _) => true,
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

/// Returns `Err(SerializeErr)` if a map's static key type cannot hold string/enum
/// JSON keys (e.g. `map<int, string>`, `map<1, string>`, `map<int[], string>`),
/// even when the map is empty.
pub(crate) fn check_map_key_type_serializable(
    w: &OSWorker,
    map_ptr: *const MapObject,
) -> Result<(), SerializeErr> {
    let key_ty = unsafe { (*map_ptr).key_ty };
    let sentinels = w.sentinels();
    if key_ty == sentinels.string_type || key_ty == sentinels.unknown_type {
        return Ok(());
    }
    let key_ty_ref = unsafe { key_ty.as_ref() };
    let mut within = Vec::new();
    if !key_ty_is_serializable(&key_ty_ref.ty, &mut within) {
        return Err(SerializeErr::new(
            "map_key",
            "JSON objects require string keys",
        ));
    }
    Ok(())
}

/// Encodes a single map key `Value` into a JSON object key string, respecting
/// enum variant naming and rejecting `@skip` variants under `Naming.Aliased`.
pub(crate) unsafe fn encode_map_key_str(key: Value, aliased: bool) -> Result<String, SerializeErr> {
    if let Some(s) = unsafe { read_str(key) } {
        return Ok(s.to_owned());
    }
    if unsafe { value_layout(key) } == Some(ObjectLayout::EnumVariant) {
        let ev = unsafe { &*value_as_raw_ptr(key).cast::<EnumVariantObject>() };
        if aliased && ev.attrs.skip {
            return Err(SerializeErr::new(
                "enum",
                format!(
                    "cannot serialize @skip enum variant `{}` under Naming.Aliased",
                    &*ev.name
                ),
            ));
        }
        return Ok(enum_variant_json_key(ev, aliased).to_owned());
    }
    Err(SerializeErr::new(
        "map_key",
        "JSON objects require string keys",
    ))
}

pub(crate) unsafe fn value_to_json_node_depth_fast(
    worker: &mut OSWorker,
    val: Value,
    active: &mut Vec<usize>,
    depth: usize,
    opts: JsonWriteOpts,
) -> Result<JsonNode, FastSerializeErr> {
    if depth >= MAX_RECURSION_DEPTH {
        return Err(SerializeErr::new(
            "cycle",
            "cycle or maximum JSON serialization depth exceeded",
        )
        .into());
    }
    let val = unwrap_cells(val).unwrap_or(val);

    if val.is_null() {
        return Ok(JsonNode::Null);
    }
    if let Some(b) = val.as_boolean() {
        return Ok(JsonNode::Bool(b));
    }
    if let Some(i) = val.as_int() {
        return Ok(JsonNode::Int(i));
    }
    if let Some(f) = val.as_float() {
        return Ok(JsonNode::Float(f));
    }

    let Some(layout) = (unsafe { value_layout(val) }) else {
        return Err(SerializeErr::new(
            "unserializable",
            format!(
                "cannot serialize immediate value {:?} to JSON",
                val.header().type_tag()
            ),
        )
        .into());
    };

    let child_opts = JsonWriteOpts {
        aliased: opts.aliased,
        omit_nulls: opts.omit_nulls,
        skip_top_custom_hook: false,
    };

    match layout {
        ObjectLayout::BigInt => Ok(JsonNode::BigInt(unsafe { bigint_to_num(val) })),
        ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice => Ok(
            JsonNode::String(unsafe { read_str(val).unwrap_or("") }.to_owned()),
        ),
        ObjectLayout::EnumVariant => {
            let ev = unsafe { &*value_as_raw_ptr(val).cast::<EnumVariantObject>() };
            if opts.aliased && ev.attrs.skip {
                return Err(SerializeErr::new(
                    "enum",
                    format!(
                        "cannot serialize @skip enum variant `{}` under Naming.Aliased",
                        &*ev.name
                    ),
                )
                .into());
            }
            Ok(JsonNode::String(
                enum_variant_json_key(ev, opts.aliased).to_owned(),
            ))
        }
        ObjectLayout::Array => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(worker.get_root(r)) == raw)
            {
                return Err(
                    SerializeErr::new("cycle", "cyclic array in JSON serialization").into(),
                );
            }
            let mark = worker.root_mark();
            let r_arr = worker.push_root(val);
            active.push(r_arr);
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
                match unsafe {
                    value_to_json_node_depth_fast(worker, elem, active, depth + 1, child_opts)
                } {
                    Ok(v) => out.push(v),
                    Err(FastSerializeErr::Serialize(e)) => {
                        active.pop();
                        worker.pop_roots_to(mark);
                        return Err(FastSerializeErr::Serialize(e.prepend_index(i)));
                    }
                    Err(FastSerializeErr::NeedsResumable) => {
                        active.pop();
                        worker.pop_roots_to(mark);
                        return Err(FastSerializeErr::NeedsResumable);
                    }
                }
                i += 1;
            }
            active.pop();
            worker.pop_roots_to(mark);
            Ok(JsonNode::Array(out))
        }
        ObjectLayout::Tuple => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(worker.get_root(r)) == raw)
            {
                return Err(
                    SerializeErr::new("cycle", "cyclic tuple in JSON serialization").into(),
                );
            }
            let mark = worker.root_mark();
            let r_tup = worker.push_root(val);
            active.push(r_tup);
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            let mut out = Vec::with_capacity(len);
            for i in 0..len {
                let cur_raw = value_as_raw_ptr(worker.get_root(r_tup));
                let elem = unsafe { (*tuple_data_ptr(cur_raw).add(i)).value };
                match unsafe {
                    value_to_json_node_depth_fast(worker, elem, active, depth + 1, child_opts)
                } {
                    Ok(v) => out.push(v),
                    Err(FastSerializeErr::Serialize(e)) => {
                        active.pop();
                        worker.pop_roots_to(mark);
                        return Err(FastSerializeErr::Serialize(e.prepend_index(i)));
                    }
                    Err(FastSerializeErr::NeedsResumable) => {
                        active.pop();
                        worker.pop_roots_to(mark);
                        return Err(FastSerializeErr::NeedsResumable);
                    }
                }
            }
            active.pop();
            worker.pop_roots_to(mark);
            Ok(JsonNode::Array(out))
        }
        ObjectLayout::Map => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(worker.get_root(r)) == raw)
            {
                return Err(SerializeErr::new("cycle", "cyclic map in JSON serialization").into());
            }
            check_map_key_type_serializable(worker, raw.cast::<MapObject>())?;
            let mark = worker.root_mark();
            let r_map = worker.push_root(val);
            active.push(r_map);
            let snapshot = unsafe { snapshot_map_entries_rooted(worker, r_map) };
            let mut rooted = Vec::with_capacity(snapshot.len());
            for (k, v, _) in snapshot {
                let rk = worker.push_root(k);
                let rv = worker.push_root(v);
                rooted.push((rk, rv));
            }
            let mut out = Vec::with_capacity(rooted.len());
            for (rk, rv) in rooted {
                let entry_key = worker.get_root(rk);
                let k_str = match unsafe { encode_map_key_str(entry_key, opts.aliased) } {
                    Ok(s) => s,
                    Err(e) => {
                        active.pop();
                        worker.pop_roots_to(mark);
                        return Err(e.into());
                    }
                };
                let entry_val = worker.get_root(rv);
                match unsafe {
                    value_to_json_node_depth_fast(worker, entry_val, active, depth + 1, child_opts)
                } {
                    Ok(v) => out.push((k_str, v)),
                    Err(FastSerializeErr::Serialize(e)) => {
                        active.pop();
                        worker.pop_roots_to(mark);
                        return Err(FastSerializeErr::Serialize(e.prepend_key(&k_str)));
                    }
                    Err(FastSerializeErr::NeedsResumable) => {
                        active.pop();
                        worker.pop_roots_to(mark);
                        return Err(FastSerializeErr::NeedsResumable);
                    }
                }
            }
            active.pop();
            worker.pop_roots_to(mark);
            Ok(JsonNode::Object(out))
        }
        ObjectLayout::RustInstance => {
            let cls_ref = unsafe { instance_class_ref(val).unwrap_unchecked() };
            if !opts.skip_top_custom_hook
                && lookup_class_hook(worker, cls_ref, HookKind::ToJson).is_some()
            {
                return Err(FastSerializeErr::NeedsResumable);
            }
            let cname = cls_ref.name().to_string();
            Err(SerializeErr::new(
                "unserializable",
                format!("cannot serialize native class `{cname}` to JSON"),
            )
            .into())
        }
        ObjectLayout::Instance => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(worker.get_root(r)) == raw)
            {
                return Err(SerializeErr::new(
                    "cycle",
                    "cyclic class instance in JSON serialization",
                )
                .into());
            }
            let mark = worker.root_mark();
            let r_inst = worker.push_root(val);
            active.push(r_inst);
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let class = unsafe { *inst.as_ref().class() };
            let cls_ref = unsafe { class.as_ref() };

            if !opts.skip_top_custom_hook
                && lookup_class_hook(worker, cls_ref, HookKind::ToJson).is_some()
            {
                active.pop();
                worker.pop_roots_to(mark);
                return Err(FastSerializeErr::NeedsResumable);
            }

            if cls_ref.kind().contains(ClassKind::RUST) {
                active.pop();
                worker.pop_roots_to(mark);
                return Err(SerializeErr::new(
                    "unserializable",
                    format!(
                        "cannot serialize native class `{}` to JSON",
                        &**cls_ref.name()
                    ),
                )
                .into());
            }

            let type_args = usize::from(*cls_ref.type_args());
            let fields = cls_ref.fields();
            let mut obj = Vec::with_capacity(fields.len());
            for (i, field) in fields.iter().enumerate() {
                if opts.aliased && field.attrs.skip {
                    continue;
                }
                let cur_raw = value_as_raw_ptr(worker.get_root(r_inst));
                let raw_fv =
                    unsafe { (*instance_slots_ptr(cur_raw).add(type_args + i)).get_relaxed() };
                let field_val = unwrap_cells(raw_fv).unwrap_or(raw_fv);
                if (opts.omit_nulls || field.attrs.json_omit_null) && field_val.is_null() {
                    continue;
                }
                let key = field_json_key(field, opts.aliased);
                match unsafe {
                    value_to_json_node_depth_fast(worker, field_val, active, depth + 1, child_opts)
                } {
                    Ok(jv) => obj.push((key.to_owned(), jv)),
                    Err(FastSerializeErr::Serialize(e)) => {
                        active.pop();
                        worker.pop_roots_to(mark);
                        return Err(FastSerializeErr::Serialize(e.prepend_field(key)));
                    }
                    Err(FastSerializeErr::NeedsResumable) => {
                        active.pop();
                        worker.pop_roots_to(mark);
                        return Err(FastSerializeErr::NeedsResumable);
                    }
                }
            }
            active.pop();
            worker.pop_roots_to(mark);
            Ok(JsonNode::Object(obj))
        }
        ObjectLayout::Bytes => Err(SerializeErr::new(
            "uint8array",
            "uint8array requires explicit encoding (use to_base64() or to_hex())",
        )
        .into()),
        ObjectLayout::Closure
        | ObjectLayout::BoundMethod
        | ObjectLayout::RawFunction
        | ObjectLayout::RealizedFunction
        | ObjectLayout::HostClosure => {
            Err(SerializeErr::new("function", "cannot serialize function to JSON").into())
        }
        ObjectLayout::Future => {
            Err(SerializeErr::new("future", "cannot serialize `future` to JSON").into())
        }
        other => Err(SerializeErr::new(
            "unserializable",
            format!("cannot serialize value with layout {other:?} to JSON"),
        )
        .into()),
    }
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
