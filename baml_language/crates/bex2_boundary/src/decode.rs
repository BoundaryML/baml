//! Host → BAML: decodes untrusted argument bytes into heap values (see the crate README).
//!
//! Decoding runs on a registered `RUNNING_BAML` worker outside any task, on
//! the task's first run. It allocates (so a collection may move objects at any
//! allocation) and never parks. Every value is stored into a GC root (the
//! worker's root stack, or the caller's GC-scanned argument slots) before the
//! next allocation; no `Value` is held in a Rust local across an allocation.
//!
//! Untrusted input: every length is checked against the bytes left before
//! anything is allocated, nesting is limited to [`MAX_DEPTH`], and the number
//! of values is bounded by the input size (see [`Reader`]). Arbitrary bytes
//! produce an error, never a crash.

use std::ptr;

use bex2_heap::OSWorker;
use bex2_heap_types::{
    exports::ExportedFunc,
    object::{ClassObject, InstanceObject, TypeKind, TypeObject},
    value::{Value, atomic_store_value_pub, tag},
};
use bex2_runtime::ops::{array_push, is_type, map_set};

use crate::{
    format::{ARG_OMITTED, ARG_PRESENT, MAX_DEPTH, Reader, dyn_tag},
    program::{
        Program, class_fields, class_name, enum_variants, flatten, is_erased, is_opaque_class,
        static_str, type_args,
    },
};

/// Decodes the argument bytes of `func` into `args[0..param_count]`.
///
/// Each parameter is preceded by a presence byte: [`ARG_PRESENT`] then the
/// value, or [`ARG_OMITTED`] (only for a parameter with a default).
///
/// # Safety
/// `args` must point to `param_count` GC-scanned slots, and `worker` must be
/// a registered `RUNNING_BAML` worker outside any task.
pub unsafe fn decode_arguments(
    program: &Program,
    worker: &mut OSWorker,
    func: &'static ExportedFunc,
    bytes: &[u8],
    args: *mut Value,
) -> Result<(), String> {
    let mut d = Decoder {
        program,
        worker,
        r: Reader::new(bytes),
    };
    for (i, p) in Program::params(func).iter().enumerate() {
        // SAFETY: parameter names are static strings.
        let name = unsafe { static_str(p.name_ptr, p.name_len) };
        let marker =
            d.r.u8()
                .map_err(|_| format!("missing required argument `{name}`"))?;
        let v = match marker {
            ARG_OMITTED if p.has_default != 0 => Value::OMITTED,
            ARG_OMITTED => return Err(format!("missing required argument `{name}`")),
            // SAFETY: forwarded contract.
            ARG_PRESENT => {
                unsafe { d.decode(p.ty, 0) }.map_err(|e| format!("argument `{name}`: {e}"))?
            }
            other => {
                return Err(format!(
                    "argument `{name}`: invalid presence byte {other} (expected 0 or 1)"
                ));
            }
        };
        // SAFETY: `i < param_count`; nothing allocated since `v` was produced.
        unsafe { *args.add(i) = v };
    }
    if d.r.remaining() != 0 {
        return Err(format!(
            "{} trailing bytes after the last argument",
            d.r.remaining()
        ));
    }
    Ok(())
}

/// A value read in the self-describing form, before it is built on the heap.
/// Strings and bytes borrow the input.
#[derive(Debug)]
enum Dyn<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(&'a str),
    Bytes(&'a [u8]),
    Bigint(bool, Vec<u64>),
    List(Vec<Dyn<'a>>),
    Map(Vec<(Dyn<'a>, Dyn<'a>)>),
    Tuple(Vec<Dyn<'a>>),
    Instance(*const ClassObject, Vec<Dyn<'a>>),
    Enum(*const ClassObject, u32),
}

impl Dyn<'_> {
    fn kind(&self) -> &'static str {
        match self {
            Dyn::Null => "null",
            Dyn::Bool(_) => "bool",
            Dyn::Int(_) => "int",
            Dyn::Float(_) => "float",
            Dyn::Str(_) => "string",
            Dyn::Bytes(_) => "bytes",
            Dyn::Bigint(..) => "bigint",
            Dyn::List(_) => "list",
            Dyn::Map(_) => "map",
            Dyn::Tuple(_) => "tuple",
            Dyn::Instance(..) => "class instance",
            Dyn::Enum(..) => "enum value",
        }
    }
}

struct Decoder<'p, 'w, 'a> {
    program: &'p Program,
    worker: &'w mut OSWorker,
    r: Reader<'a>,
}

fn arg(t: &TypeObject, i: usize) -> *const TypeObject {
    type_args(t).get(i).copied().unwrap_or(ptr::null())
}

/// Refuses a position whose declared type the compiled code erased (see
/// [`is_erased`]): compiled code still assumes the declared type there, and
/// the library cannot know it.
fn refuse_erased(ty: *const TypeObject) -> Result<(), String> {
    // SAFETY: a non-null type pointer is a static type object.
    if !ty.is_null() && is_erased(unsafe { &*ty }) {
        return Err(
            "this position has a type the compiled code does not know at run time \
                    (a type parameter, a recursive type alias, or a resource, prompt or \
                    associated type), so the library cannot check a value for it"
                .to_string(),
        );
    }
    Ok(())
}

fn handle_needed(what: &str) -> String {
    format!("a value of type {what} needs a handle, which this library does not support yet")
}

impl<'a> Decoder<'_, '_, 'a> {
    fn enter(&mut self, depth: usize) -> Result<(), String> {
        if depth >= MAX_DEPTH {
            return Err(format!("value is nested deeper than {MAX_DEPTH} levels"));
        }
        self.r.charge()
    }

    /// Decodes a value of static type `ty` (typed form; unions and unknown
    /// types carry the self-describing form).
    unsafe fn decode(&mut self, ty: *const TypeObject, depth: usize) -> Result<Value, String> {
        // A position read in the self-describing form is charged once, by `read_dyn`.
        // SAFETY: a non-null type pointer is a static type object.
        if ty.is_null()
            || matches!(
                unsafe { (*ty).kind },
                TypeKind::Unknown | TypeKind::Interface
            )
        {
            refuse_erased(ty)?;
            let d = self.read_dyn(depth)?;
            // SAFETY: forwarded contract.
            return unsafe { self.build(&d, ty, depth) };
        }
        // SAFETY: as above.
        if matches!(unsafe { (*ty).kind }, TypeKind::Optional | TypeKind::Union) {
            if depth >= MAX_DEPTH {
                return Err(format!("value is nested deeper than {MAX_DEPTH} levels"));
            }
            // The flat view: a presence byte when null is in the type, then
            // the one member's typed form, or the self-describing value.
            // SAFETY: as above.
            let flat = flatten(unsafe { &*ty });
            if flat.members.is_empty() || (flat.nullable && !self.r.present()?) {
                return Ok(Value::NULL);
            }
            if let [only] = flat.members.as_slice() {
                // SAFETY: forwarded contract.
                return unsafe { self.decode(*only, depth + 1) };
            }
            let d = self.read_dyn(depth)?;
            // SAFETY: forwarded contract.
            return unsafe { self.build_member(&d, &flat.members, depth) };
        }
        self.enter(depth)?;
        // SAFETY: static type object.
        let t = unsafe { &*ty };
        match t.kind {
            TypeKind::Int => Ok(Value::int(self.r.i64()?)),
            TypeKind::Float => Ok(Value::float(self.r.f64()?)),
            TypeKind::Bool => Ok(Value::bool(self.r.bool()?)),
            TypeKind::Null => Ok(Value::NULL),
            TypeKind::LiteralInt | TypeKind::LiteralBool | TypeKind::LiteralFloat => {
                Ok(literal_scalar(t))
            }
            TypeKind::LiteralString => {
                // SAFETY: literal strings are static bytes.
                let s = unsafe { static_str(t.literal_payload as *const u8, t.literal_tag) };
                Ok(self.worker.alloc_string(s))
            }
            TypeKind::String => {
                let s = self.r.str()?;
                Ok(self.worker.alloc_string(s))
            }
            TypeKind::Bytes => {
                let b = self.r.blob()?;
                Ok(self.worker.alloc_bytes(b))
            }
            TypeKind::Bigint => {
                let (neg, limbs) = self.r.bigint()?;
                Ok(self.worker.alloc_bigint(neg, &limbs))
            }
            TypeKind::Class => {
                // SAFETY: forwarded contract.
                unsafe { self.decode_instance(t.class, depth) }
            }
            TypeKind::Enum => {
                let idx = self.r.u32()?;
                enum_value(t.class, idx)
            }
            TypeKind::Array => {
                let elem = arg(t, 0);
                let (n, cap) = self.r.count()?;
                let mark = self.worker.root_mark();
                let arr = self.worker.alloc_array(cap, elem);
                let r_arr = self.worker.push_root(arr);
                for i in 0..n {
                    // SAFETY: forwarded contract.
                    let x = match unsafe { self.decode(elem, depth + 1) } {
                        Ok(x) => x,
                        Err(e) => {
                            self.worker.pop_roots_to(mark);
                            return Err(format!("[{i}]: {e}"));
                        }
                    };
                    let cur = self.worker.get_root(r_arr);
                    // SAFETY: `cur` is a live array; `array_push` roots both values while it allocates.
                    unsafe { array_push(self.worker, cur, x) };
                    if self.worker.take_exception().is_some() {
                        self.worker.pop_roots_to(mark);
                        return Err(format!("[{i}]: could not append to list"));
                    }
                }
                let out = self.worker.get_root(r_arr);
                self.worker.pop_roots_to(mark);
                Ok(out)
            }
            TypeKind::Map => {
                let (kt, vt) = (arg(t, 0), arg(t, 1));
                let (n, cap) = self.r.count()?;
                let mark = self.worker.root_mark();
                let map = self.worker.alloc_map(cap, kt, vt);
                let r_map = self.worker.push_root(map);
                for i in 0..n {
                    // SAFETY: forwarded contract.
                    let key = match unsafe { self.decode(kt, depth + 1) } {
                        Ok(k) => k,
                        Err(e) => {
                            self.worker.pop_roots_to(mark);
                            return Err(format!("map key {i}: {e}"));
                        }
                    };
                    let r_key = self.worker.push_root(key);
                    // SAFETY: forwarded contract.
                    let val = match unsafe { self.decode(vt, depth + 1) } {
                        Ok(v) => v,
                        Err(e) => {
                            self.worker.pop_roots_to(mark);
                            return Err(format!("map value {i}: {e}"));
                        }
                    };
                    let (cur_map, cur_key) =
                        (self.worker.get_root(r_map), self.worker.get_root(r_key));
                    // SAFETY: live map; `map_set` roots its arguments while it allocates.
                    unsafe { map_set(self.worker, cur_map, cur_key, val) };
                    if self.worker.take_exception().is_some() {
                        self.worker.pop_roots_to(mark);
                        return Err(format!("map entry {i}: key cannot be used in a map"));
                    }
                    self.worker.pop_roots_to(r_map + 1);
                }
                let out = self.worker.get_root(r_map);
                self.worker.pop_roots_to(mark);
                Ok(out)
            }
            TypeKind::Tuple => {
                let items = type_args(t);
                let mark = self.worker.root_mark();
                for (i, &it) in items.iter().enumerate() {
                    // SAFETY: forwarded contract.
                    match unsafe { self.decode(it, depth + 1) } {
                        Ok(v) => {
                            self.worker.push_root(v);
                        }
                        Err(e) => {
                            self.worker.pop_roots_to(mark);
                            return Err(format!("tuple item {i}: {e}"));
                        }
                    }
                }
                let elems: Vec<Value> = (0..items.len())
                    .map(|i| self.worker.get_root(mark + i))
                    .collect();
                // `alloc_tuple` roots `elems` across its own allocation.
                let tup = self.worker.alloc_tuple(&elems);
                self.worker.pop_roots_to(mark);
                Ok(tup)
            }
            TypeKind::Unknown | TypeKind::Interface | TypeKind::Optional | TypeKind::Union => {
                unreachable!("handled before the typed form")
            }
            TypeKind::Function => Err(handle_needed("function")),
            TypeKind::Future => Err(handle_needed("future")),
            TypeKind::Type => Err(handle_needed("type")),
            TypeKind::Never => Err("no value has type `never`".to_string()),
        }
    }

    /// Typed fields of an instance of `class`, in declaration order.
    /// Refuses an instance of a generic class: compiled code reads its type
    /// arguments from the instance (a generic interface impl, `x is T`), and
    /// a host cannot give it any yet.
    fn refuse_generic(&self, cls: &ClassObject, class: *const ClassObject) -> Result<(), String> {
        if cls.generic_count == 0 {
            return Ok(());
        }
        Err(format!(
            "`{}` is a generic class: a host cannot give an instance its type arguments yet",
            self.program.qualified_name(class)
        ))
    }

    unsafe fn decode_instance(
        &mut self,
        class: *const ClassObject,
        depth: usize,
    ) -> Result<Value, String> {
        if class.is_null() {
            return Err("class type without a class object".to_string());
        }
        // SAFETY: static class object.
        let cls = unsafe { &*class };
        if is_opaque_class(cls) {
            return Err(handle_needed(&format!("`{}`", class_name(class))));
        }
        self.refuse_generic(cls, class)?;
        let mark = self.worker.root_mark();
        // SAFETY: `class` is a valid class object.
        let inst = unsafe { self.worker.alloc_instance(class) };
        let r_inst = self.worker.push_root(inst);
        let generic = cls.generic_count as usize;
        for (i, fd) in class_fields(cls).iter().enumerate() {
            // SAFETY: forwarded contract.
            let v = match unsafe { self.decode(fd.ty, depth + 1) } {
                Ok(v) => v,
                Err(e) => {
                    self.worker.pop_roots_to(mark);
                    // SAFETY: static field name.
                    let name = unsafe { static_str(fd.name_ptr, fd.name_len) };
                    return Err(format!("field `{name}`: {e}"));
                }
            };
            let cur = self
                .worker
                .get_root(r_inst)
                .as_ptr_unchecked()
                .cast::<InstanceObject>();
            // SAFETY: the instance (re-read after the allocation) has `generic + field_count` slots.
            unsafe { atomic_store_value_pub(InstanceObject::slots_ptr(cur).add(generic + i), v) };
        }
        let out = self.worker.get_root(r_inst);
        self.worker.pop_roots_to(mark);
        Ok(out)
    }

    /// Reads one self-describing value (no heap allocation).
    fn read_dyn(&mut self, depth: usize) -> Result<Dyn<'a>, String> {
        self.enter(depth)?;
        let at = self.r.position();
        let t = self.r.u8()?;
        Ok(match t {
            dyn_tag::NULL => Dyn::Null,
            dyn_tag::BOOL => Dyn::Bool(self.r.bool()?),
            dyn_tag::INT => Dyn::Int(self.r.i64()?),
            dyn_tag::FLOAT => Dyn::Float(self.r.f64()?),
            dyn_tag::STRING => Dyn::Str(self.r.str()?),
            dyn_tag::BYTES => Dyn::Bytes(self.r.blob()?),
            dyn_tag::BIGINT => {
                let (neg, limbs) = self.r.bigint()?;
                Dyn::Bigint(neg, limbs)
            }
            dyn_tag::LIST | dyn_tag::TUPLE => {
                let (n, cap) = self.r.count()?;
                let mut items = Vec::with_capacity(cap);
                for _ in 0..n {
                    items.push(self.read_dyn(depth + 1)?);
                }
                if t == dyn_tag::LIST {
                    Dyn::List(items)
                } else {
                    Dyn::Tuple(items)
                }
            }
            dyn_tag::MAP => {
                let (n, cap) = self.r.count()?;
                let mut entries = Vec::with_capacity(cap / 2);
                for _ in 0..n {
                    let k = self.read_dyn(depth + 1)?;
                    let v = self.read_dyn(depth + 1)?;
                    entries.push((k, v));
                }
                Dyn::Map(entries)
            }
            dyn_tag::INSTANCE => {
                let id = self.r.u32()?;
                let class = self
                    .program
                    .class_of(id)
                    .ok_or_else(|| format!("unknown type id {id}"))?;
                // SAFETY: static class object.
                let cls = unsafe { &*class };
                if cls.is_enum != 0 {
                    return Err(format!("type id {id} is an enum, not a class"));
                }
                if is_opaque_class(cls) {
                    return Err(handle_needed(&format!("`{}`", class_name(class))));
                }
                self.refuse_generic(cls, class)?;
                let fields = class_fields(cls);
                let mut values = Vec::with_capacity(fields.len().min(self.r.remaining()));
                for fd in fields {
                    let v = self.read_typed_dyn(fd.ty, depth + 1).map_err(|e| {
                        // SAFETY: static field name.
                        let name = unsafe { static_str(fd.name_ptr, fd.name_len) };
                        format!("field `{name}`: {e}")
                    })?;
                    values.push(v);
                }
                Dyn::Instance(class, values)
            }
            dyn_tag::ENUM => {
                let id = self.r.u32()?;
                let class = self
                    .program
                    .class_of(id)
                    .ok_or_else(|| format!("unknown type id {id}"))?;
                // SAFETY: static class object.
                if unsafe { (*class).is_enum } == 0 {
                    return Err(format!("type id {id} is a class, not an enum"));
                }
                let idx = self.r.u32()?;
                enum_value(class, idx)?;
                Dyn::Enum(class, idx)
            }
            dyn_tag::HANDLE => return Err(handle_needed("handle")),
            dyn_tag::UNLISTED_INSTANCE | dyn_tag::UNLISTED_ENUM => {
                return Err(
                    "a host cannot send a value of a type that is not in the export table"
                        .to_string(),
                );
            }
            other => return Err(format!("unknown value tag {other} at offset {at}")),
        })
    }

    /// Reads a value of static type `ty` in the typed form, into a [`Dyn`].
    fn read_typed_dyn(&mut self, ty: *const TypeObject, depth: usize) -> Result<Dyn<'a>, String> {
        if ty.is_null() {
            return self.read_dyn(depth);
        }
        refuse_erased(ty)?;
        // SAFETY: static type object.
        let t = unsafe { &*ty };
        match t.kind {
            TypeKind::Unknown | TypeKind::Interface => {
                return self.read_dyn(depth);
            }
            TypeKind::Optional | TypeKind::Union => {
                // The flat view, as in `decode`; `build` picks the member.
                if depth >= MAX_DEPTH {
                    return Err(format!("value is nested deeper than {MAX_DEPTH} levels"));
                }
                let flat = flatten(t);
                if flat.members.is_empty() || (flat.nullable && !self.r.present()?) {
                    return Ok(Dyn::Null);
                }
                if let [only] = flat.members.as_slice() {
                    return self.read_typed_dyn(*only, depth + 1);
                }
                return self.read_dyn(depth);
            }
            _ => {}
        }
        self.enter(depth)?;
        Ok(match t.kind {
            TypeKind::Int => Dyn::Int(self.r.i64()?),
            TypeKind::Float => Dyn::Float(self.r.f64()?),
            TypeKind::Bool => Dyn::Bool(self.r.bool()?),
            TypeKind::Null => Dyn::Null,
            TypeKind::LiteralInt => Dyn::Int((t.literal_payload as u64).cast_signed()),
            TypeKind::LiteralBool => Dyn::Bool(t.literal_payload != 0),
            TypeKind::LiteralFloat => Dyn::Float(f64::from_bits(t.literal_payload as u64)),
            // SAFETY: literal strings are static bytes.
            TypeKind::LiteralString => {
                Dyn::Str(unsafe { static_str(t.literal_payload as *const u8, t.literal_tag) })
            }
            TypeKind::String => Dyn::Str(self.r.str()?),
            TypeKind::Bytes => Dyn::Bytes(self.r.blob()?),
            TypeKind::Bigint => {
                let (neg, limbs) = self.r.bigint()?;
                Dyn::Bigint(neg, limbs)
            }
            TypeKind::Class => {
                if t.class.is_null() {
                    return Err("class type without a class object".to_string());
                }
                // SAFETY: static class object.
                let cls = unsafe { &*t.class };
                if is_opaque_class(cls) {
                    return Err(handle_needed(&format!("`{}`", class_name(t.class))));
                }
                self.refuse_generic(cls, t.class)?;
                let fields = class_fields(cls);
                let mut values = Vec::with_capacity(fields.len().min(self.r.remaining()));
                for fd in fields {
                    let v = self.read_typed_dyn(fd.ty, depth + 1).map_err(|e| {
                        // SAFETY: static field name.
                        let name = unsafe { static_str(fd.name_ptr, fd.name_len) };
                        format!("field `{name}`: {e}")
                    })?;
                    values.push(v);
                }
                Dyn::Instance(t.class, values)
            }
            TypeKind::Enum => {
                let idx = self.r.u32()?;
                enum_value(t.class, idx)?;
                Dyn::Enum(t.class, idx)
            }
            TypeKind::Array => {
                let elem = arg(t, 0);
                let (n, cap) = self.r.count()?;
                let mut items = Vec::with_capacity(cap);
                for _ in 0..n {
                    items.push(self.read_typed_dyn(elem, depth + 1)?);
                }
                Dyn::List(items)
            }
            TypeKind::Map => {
                let (kt, vt) = (arg(t, 0), arg(t, 1));
                let (n, cap) = self.r.count()?;
                let mut entries = Vec::with_capacity(cap / 2);
                for _ in 0..n {
                    let k = self.read_typed_dyn(kt, depth + 1)?;
                    let v = self.read_typed_dyn(vt, depth + 1)?;
                    entries.push((k, v));
                }
                Dyn::Map(entries)
            }
            TypeKind::Tuple => {
                let items = type_args(t);
                let mut values = Vec::with_capacity(items.len());
                for &it in items {
                    values.push(self.read_typed_dyn(it, depth + 1)?);
                }
                Dyn::Tuple(values)
            }
            TypeKind::Function => return Err(handle_needed("function")),
            TypeKind::Future => return Err(handle_needed("future")),
            TypeKind::Type => return Err(handle_needed("type")),
            TypeKind::Never => return Err("no value has type `never`".to_string()),
            TypeKind::Union | TypeKind::Optional | TypeKind::Unknown | TypeKind::Interface => {
                unreachable!()
            }
        })
    }

    /// Builds `d` on the heap as a value of static type `ty` (null = unknown).
    unsafe fn build(
        &mut self,
        d: &Dyn<'a>,
        ty: *const TypeObject,
        depth: usize,
    ) -> Result<Value, String> {
        if depth >= MAX_DEPTH {
            return Err(format!("value is nested deeper than {MAX_DEPTH} levels"));
        }
        refuse_erased(ty)?;
        let kind = if ty.is_null() {
            TypeKind::Unknown
        } else {
            // SAFETY: static type object.
            unsafe { (*ty).kind }
        };
        let mismatch = |want: &str| format!("expected {want}, found {}", d.kind());
        match kind {
            TypeKind::Unknown => {
                // SAFETY: forwarded contract.
                unsafe { self.build_dynamic(d, depth) }
            }
            TypeKind::Optional | TypeKind::Union => {
                // SAFETY: static type object.
                let flat = flatten(unsafe { &*ty });
                if matches!(d, Dyn::Null) && (flat.nullable || flat.members.is_empty()) {
                    return Ok(Value::NULL);
                }
                // SAFETY: forwarded contract.
                unsafe { self.build_member(d, &flat.members, depth) }
            }
            TypeKind::Interface => {
                // SAFETY: forwarded contract.
                let v = unsafe { self.build_dynamic(d, depth) }?;
                // `is_type` reads the value without allocating; `v` stays valid.
                // SAFETY: `v` is live; `ty` is a static type object.
                if unsafe { is_type(self.worker, v, ty) } {
                    Ok(v)
                } else {
                    Err(format!("a {} does not implement this interface", d.kind()))
                }
            }
            _ => {
                // SAFETY: non-null static type object (null maps to `Unknown` above).
                let t = unsafe { &*ty };
                if !own_type_matches(d, t) {
                    return Err(mismatch(&describe_kind(t)));
                }
                match d {
                    Dyn::Instance(class, fields) => {
                        // SAFETY: forwarded contract.
                        unsafe { self.build_instance(*class, fields, depth) }
                    }
                    Dyn::List(items) => {
                        // SAFETY: forwarded contract.
                        unsafe { self.build_list(items, arg(t, 0), depth) }
                    }
                    Dyn::Map(entries) => {
                        // SAFETY: forwarded contract.
                        unsafe { self.build_map(entries, Some((arg(t, 0), arg(t, 1))), depth) }
                    }
                    Dyn::Tuple(items) => {
                        let types = type_args(t);
                        // SAFETY: forwarded contract.
                        unsafe { self.build_tuple(items, Some(types), depth) }
                    }
                    // SAFETY: forwarded contract.
                    scalar => unsafe { self.build_dynamic(scalar, depth) },
                }
            }
        }
    }

    /// Builds `d` with no static type (its own type decides).
    unsafe fn build_dynamic(&mut self, d: &Dyn<'a>, depth: usize) -> Result<Value, String> {
        if depth >= MAX_DEPTH {
            return Err(format!("value is nested deeper than {MAX_DEPTH} levels"));
        }
        Ok(match d {
            Dyn::Null => Value::NULL,
            Dyn::Bool(b) => Value::bool(*b),
            Dyn::Int(i) => Value::int(*i),
            Dyn::Float(f) => Value::float(*f),
            Dyn::Str(s) => self.worker.alloc_string(s),
            Dyn::Bytes(b) => self.worker.alloc_bytes(b),
            Dyn::Bigint(neg, limbs) => self.worker.alloc_bigint(*neg, limbs),
            // SAFETY: forwarded contract.
            Dyn::List(items) => unsafe { self.build_list(items, ptr::null(), depth)? },
            // SAFETY: forwarded contract.
            Dyn::Map(entries) => unsafe { self.build_map(entries, None, depth)? },
            // SAFETY: forwarded contract.
            Dyn::Tuple(items) => unsafe { self.build_tuple(items, None, depth)? },
            // SAFETY: forwarded contract.
            Dyn::Instance(class, fields) => unsafe { self.build_instance(*class, fields, depth)? },
            Dyn::Enum(class, idx) => enum_value(*class, *idx)?,
        })
    }

    unsafe fn build_instance(
        &mut self,
        class: *const ClassObject,
        fields: &[Dyn<'a>],
        depth: usize,
    ) -> Result<Value, String> {
        // SAFETY: static class object (checked when read).
        let cls = unsafe { &*class };
        self.refuse_generic(cls, class)?;
        let descs = class_fields(cls);
        if descs.len() != fields.len() {
            return Err(format!("`{}` field count mismatch", class_name(class)));
        }
        let mark = self.worker.root_mark();
        // SAFETY: valid class object.
        let inst = unsafe { self.worker.alloc_instance(class) };
        let r_inst = self.worker.push_root(inst);
        let generic = cls.generic_count as usize;
        for (i, (fd, fv)) in descs.iter().zip(fields).enumerate() {
            // SAFETY: forwarded contract.
            let v = match unsafe { self.build(fv, fd.ty, depth + 1) } {
                Ok(v) => v,
                Err(e) => {
                    self.worker.pop_roots_to(mark);
                    // SAFETY: static field name.
                    let name = unsafe { static_str(fd.name_ptr, fd.name_len) };
                    return Err(format!("field `{name}`: {e}"));
                }
            };
            let cur = self
                .worker
                .get_root(r_inst)
                .as_ptr_unchecked()
                .cast::<InstanceObject>();
            // SAFETY: instance re-read after the allocation; slot within bounds.
            unsafe { atomic_store_value_pub(InstanceObject::slots_ptr(cur).add(generic + i), v) };
        }
        let out = self.worker.get_root(r_inst);
        self.worker.pop_roots_to(mark);
        Ok(out)
    }

    unsafe fn build_list(
        &mut self,
        items: &[Dyn<'a>],
        elem: *const TypeObject,
        depth: usize,
    ) -> Result<Value, String> {
        let mark = self.worker.root_mark();
        let arr = self.worker.alloc_array(items.len(), elem);
        let r_arr = self.worker.push_root(arr);
        for (i, item) in items.iter().enumerate() {
            // SAFETY: forwarded contract.
            let x = match unsafe { self.build(item, elem, depth + 1) } {
                Ok(x) => x,
                Err(e) => {
                    self.worker.pop_roots_to(mark);
                    return Err(format!("[{i}]: {e}"));
                }
            };
            let cur = self.worker.get_root(r_arr);
            // SAFETY: live array; `array_push` roots its arguments.
            unsafe { array_push(self.worker, cur, x) };
            if self.worker.take_exception().is_some() {
                self.worker.pop_roots_to(mark);
                return Err(format!("[{i}]: could not append to list"));
            }
        }
        let out = self.worker.get_root(r_arr);
        self.worker.pop_roots_to(mark);
        Ok(out)
    }

    unsafe fn build_map(
        &mut self,
        entries: &[(Dyn<'a>, Dyn<'a>)],
        kv: Option<(*const TypeObject, *const TypeObject)>,
        depth: usize,
    ) -> Result<Value, String> {
        let (kt, vt) = kv.unwrap_or((ptr::null(), ptr::null()));
        let mark = self.worker.root_mark();
        let map = self.worker.alloc_map(entries.len(), kt, vt);
        let r_map = self.worker.push_root(map);
        for (i, (k, v)) in entries.iter().enumerate() {
            // SAFETY: forwarded contract.
            let key = match unsafe { self.build(k, kt, depth + 1) } {
                Ok(k) => k,
                Err(e) => {
                    self.worker.pop_roots_to(mark);
                    return Err(format!("map key {i}: {e}"));
                }
            };
            let r_key = self.worker.push_root(key);
            // SAFETY: forwarded contract.
            let val = match unsafe { self.build(v, vt, depth + 1) } {
                Ok(v) => v,
                Err(e) => {
                    self.worker.pop_roots_to(mark);
                    return Err(format!("map value {i}: {e}"));
                }
            };
            let (cur_map, cur_key) = (self.worker.get_root(r_map), self.worker.get_root(r_key));
            // SAFETY: live map; `map_set` roots its arguments.
            unsafe { map_set(self.worker, cur_map, cur_key, val) };
            if self.worker.take_exception().is_some() {
                self.worker.pop_roots_to(mark);
                return Err(format!("map entry {i}: key cannot be used in a map"));
            }
            self.worker.pop_roots_to(r_map + 1);
        }
        let out = self.worker.get_root(r_map);
        self.worker.pop_roots_to(mark);
        Ok(out)
    }

    unsafe fn build_tuple(
        &mut self,
        items: &[Dyn<'a>],
        types: Option<&[*const TypeObject]>,
        depth: usize,
    ) -> Result<Value, String> {
        if let Some(types) = types
            && types.len() != items.len()
        {
            return Err(format!(
                "expected a tuple of {} items, found {}",
                types.len(),
                items.len()
            ));
        }
        let mark = self.worker.root_mark();
        for (i, item) in items.iter().enumerate() {
            let ty = types.map_or(ptr::null(), |t| t[i]);
            // SAFETY: forwarded contract.
            match unsafe { self.build(item, ty, depth + 1) } {
                Ok(v) => {
                    self.worker.push_root(v);
                }
                Err(e) => {
                    self.worker.pop_roots_to(mark);
                    return Err(format!("tuple item {i}: {e}"));
                }
            }
        }
        let elems: Vec<Value> = (0..items.len())
            .map(|i| self.worker.get_root(mark + i))
            .collect();
        let tup = self.worker.alloc_tuple(&elems);
        self.worker.pop_roots_to(mark);
        Ok(tup)
    }
}

impl<'a> Decoder<'_, '_, 'a> {
    /// Builds `d` as one of a flat union's members (see `program::flatten`).
    unsafe fn build_member(
        &mut self,
        d: &Dyn<'a>,
        members: &[*const TypeObject],
        depth: usize,
    ) -> Result<Value, String> {
        let member = match members {
            [] => return Err(format!("expected null, found {}", d.kind())),
            [only] => *only,
            _ => pick_member(d, members)?,
        };
        // SAFETY: forwarded contract.
        unsafe { self.build(d, member, depth + 1) }
    }
}

/// Step-1 union rule: the value's own type must be one of the members.
/// Members of type `unknown` (or an interface) are tried last. Two matching
/// container members (`list<int> | list<string>`) are ambiguous and refused.
fn pick_member(d: &Dyn<'_>, members: &[*const TypeObject]) -> Result<*const TypeObject, String> {
    let mut matches = Vec::new();
    let mut fallback = None;
    for &m in members {
        if m.is_null() {
            fallback.get_or_insert(m);
            continue;
        }
        // SAFETY: static type object.
        let t = unsafe { &*m };
        match t.kind {
            TypeKind::Unknown | TypeKind::Interface => {
                fallback.get_or_insert(m);
            }
            _ => {
                if member_accepts(d, t, 0) {
                    matches.push(m);
                }
            }
        }
    }
    match matches.as_slice() {
        [] => fallback.ok_or_else(|| format!("a {} is not one of the union's members", d.kind())),
        [one] => Ok(*one),
        [first, ..] => {
            if matches!(d, Dyn::List(_) | Dyn::Map(_) | Dyn::Tuple(_)) {
                Err(format!(
                    "a {} matches several union members; this library cannot choose yet",
                    d.kind()
                ))
            } else {
                Ok(*first)
            }
        }
    }
}

/// Whether member type `t` accepts `d` by its own type (looking through
/// optionals and nested unions).
fn member_accepts(d: &Dyn<'_>, t: &TypeObject, depth: usize) -> bool {
    if depth > 32 {
        return false;
    }
    match t.kind {
        TypeKind::Optional => {
            matches!(d, Dyn::Null) || {
                let inner = arg(t, 0);
                // SAFETY: static type object.
                !inner.is_null() && member_accepts(d, unsafe { &*inner }, depth + 1)
            }
        }
        TypeKind::Union => type_args(t).iter().any(|&m| {
            // SAFETY: static type object.
            !m.is_null() && member_accepts(d, unsafe { &*m }, depth + 1)
        }),
        TypeKind::Unknown => true,
        _ => own_type_matches(d, t),
    }
}

/// Whether `d`'s own type is exactly `t` (for literals, also the same value).
fn own_type_matches(d: &Dyn<'_>, t: &TypeObject) -> bool {
    match (d, t.kind) {
        (Dyn::Null, TypeKind::Null)
        | (Dyn::Bool(_), TypeKind::Bool)
        | (Dyn::Int(_), TypeKind::Int)
        | (Dyn::Float(_), TypeKind::Float)
        | (Dyn::Str(_), TypeKind::String)
        | (Dyn::Bytes(_), TypeKind::Bytes)
        | (Dyn::Bigint(..), TypeKind::Bigint)
        | (Dyn::List(_), TypeKind::Array)
        | (Dyn::Map(_), TypeKind::Map) => true,
        (Dyn::Tuple(items), TypeKind::Tuple) => items.len() == t.args_len,
        (Dyn::Bool(b), TypeKind::LiteralBool) => *b == (t.literal_payload != 0),
        (Dyn::Int(i), TypeKind::LiteralInt) => *i == (t.literal_payload as u64).cast_signed(),
        (Dyn::Float(f), TypeKind::LiteralFloat) => {
            f.to_bits() == f64::from_bits(t.literal_payload as u64).to_bits()
        }
        (Dyn::Str(s), TypeKind::LiteralString) => {
            // SAFETY: literal strings are static bytes.
            *s == unsafe { static_str(t.literal_payload as *const u8, t.literal_tag) }
        }
        (Dyn::Instance(c, _), TypeKind::Class) | (Dyn::Enum(c, _), TypeKind::Enum) => {
            ptr::eq(*c, t.class)
        }
        _ => false,
    }
}

fn describe_kind(t: &TypeObject) -> String {
    match t.kind {
        TypeKind::Class | TypeKind::Enum => format!("`{}`", class_name(t.class)),
        TypeKind::Array => "list".to_string(),
        TypeKind::LiteralInt
        | TypeKind::LiteralBool
        | TypeKind::LiteralFloat
        | TypeKind::LiteralString => "a literal value".to_string(),
        other => format!("{other:?}").to_lowercase(),
    }
}

fn literal_scalar(t: &TypeObject) -> Value {
    match t.kind {
        TypeKind::LiteralInt => Value::int((t.literal_payload as u64).cast_signed()),
        TypeKind::LiteralBool => Value::bool(t.literal_payload != 0),
        TypeKind::LiteralFloat => Value::float(f64::from_bits(t.literal_payload as u64)),
        _ => Value::NULL,
    }
}

/// The enum value at `idx` of enum class `class`.
fn enum_value(class: *const ClassObject, idx: u32) -> Result<Value, String> {
    if class.is_null() {
        return Err("enum type without an enum object".to_string());
    }
    // SAFETY: static enum class object.
    let variants = enum_variants(unsafe { &*class });
    match variants.get(idx as usize) {
        Some(&v) if !v.is_null() => Ok(Value::ptr(tag::ENUM_VARIANT, v.cast_mut().cast::<u8>())),
        _ => Err(format!(
            "variant index {idx} is out of range for enum `{}` ({} variants)",
            class_name(class),
            variants.len()
        )),
    }
}
