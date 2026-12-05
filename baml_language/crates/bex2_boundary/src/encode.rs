//! BAML → host: encodes a heap value into bytes (see the crate README).
//!
//! Encoding runs on a registered `RUNNING_BAML` worker outside any task. It
//! reads the heap and never allocates on it, so no collection can move an
//! object while it walks (a collection waits for this worker). It recurses at
//! most [`MAX_DEPTH`] levels, and refuses a value that contains itself.
//!
//! The value may be shared with tasks a call left running, which may mutate it
//! concurrently. Every read goes through atomic loads and is bounded by the
//! capacity of the storage it reads, so a race gives a stale or mixed snapshot,
//! never an out-of-bounds read.

use std::sync::atomic::{AtomicUsize, Ordering};

use bex2_heap::OSWorker;
use bex2_heap_types::{
    object::{
        ArrayObject, ArrayStorageObject, BigintObject, ClassObject, EnumVariantObject,
        InstanceObject, MapEntriesObject, MapEntry, MapObject, TupleObject, TypeKind, TypeObject,
    },
    value::{ObjectHeader, Value, atomic_load_value_relaxed, tag},
};
use bex2_runtime::ops::{is_type, read_bytes_slice, read_string_bytes};
use bex2_scheduler::snapshot_array_len_and_storage;

use crate::{
    format::{MAX_DEPTH, Writer, dyn_tag, handle_kind},
    handles::{HandleTable, Origin},
    hostvalue::{Pins, host_value_token},
    program::{
        Program, bigint_is_literal, bigint_literal, class_fields, class_name, enum_variants,
        flatten, is_host_value_class, is_opaque_class, type_args,
    },
};

/// A field of a runtime panic, as reported to the host.
pub enum PanicField {
    Str(String),
}

/// A panic the runtime raises as a message string marked as a panic, not
/// as an instance of its `baml.panics` class (natives have no class objects
/// to build one): `panic: DivisionByZero: ...`, `panic: StackOverflow: ...`.
/// Only a string the runtime marked is read this way (see
/// [`Encoder::encode_runtime_panic`]): a string user code throws stays a
/// string, whatever it says. `IndexOutOfBounds: ...` and `MapKeyNotFound:
/// ...` are not marked (compiled code's catch-all arms catch them as
/// strings, unlike the interpreter's panic classes), so they cross as the
/// thrown strings they are.
///
/// Returns the class and the fields the message carries (fields it does not
/// carry, such as `DivisionByZero.dividend`, are left out).
/// The runtime's message string for a panic it reports as a tag 13 instance:
/// the inverse of [`runtime_panic`], so a host that passes such a panic back
/// (a panic reply) gets the same value raised, and reported again the same way.
pub fn runtime_panic_message(class: &str, fields: &[(&str, &str)]) -> Option<String> {
    match (class, fields) {
        ("baml.panics.DivisionByZero", []) => {
            Some("panic: DivisionByZero: integer division by zero".to_string())
        }
        ("baml.panics.StackOverflow", [("message", m)]) => {
            Some(format!("panic: StackOverflow: {m}"))
        }
        _ => None,
    }
}

pub fn runtime_panic(msg: &str) -> Option<(&'static str, Vec<(&'static str, PanicField)>)> {
    let rest = msg.strip_prefix("panic: ")?;
    if rest.starts_with("DivisionByZero") {
        return Some(("baml.panics.DivisionByZero", Vec::new()));
    }
    if let Some(m) = rest.strip_prefix("StackOverflow") {
        let m = m.strip_prefix(": ").unwrap_or(m);
        return Some((
            "baml.panics.StackOverflow",
            vec![("message", PanicField::Str(m.to_string()))],
        ));
    }
    None
}

/// Whether a live bigint is the value of bigint literal `lit`.
///
/// # Safety
/// `v` is a live bigint.
unsafe fn bigint_value_is(v: Value, lit: &str) -> bool {
    let b = v.as_ptr_unchecked().cast::<BigintObject>();
    // SAFETY: caller contract; limbs are inline and immutable.
    let (negative, limbs) = unsafe {
        let n = usize::try_from((*b).limb_count).unwrap_or(0);
        (
            (*b).header.payload_27() != 0,
            std::slice::from_raw_parts(BigintObject::limbs_ptr(b), n),
        )
    };
    bigint_is_literal(lit, negative, limbs)
}

/// Encoder state: the output buffer and the containers on the current path.
pub struct Encoder<'a> {
    program: &'a Program,
    handles: &'a HandleTable,
    worker: &'a mut OSWorker,
    pub out: Vec<u8>,
    path: Vec<usize>,
    /// Handles created by this encoding, released again if it fails.
    added: Vec<u64>,
    /// The declared type of the top-level value, recorded on a handle made
    /// for a top-level function value or future (see `handles::Origin`).
    origin: Origin,
    /// A pin per host value written: the bytes hold back each token's
    /// dropped event until they reach the host (see `hostvalue`).
    pub pins: Pins,
}

impl<'a> Encoder<'a> {
    pub fn new(program: &'a Program, handles: &'a HandleTable, worker: &'a mut OSWorker) -> Self {
        Self {
            program,
            handles,
            worker,
            out: Vec::with_capacity(64),
            path: Vec::new(),
            added: Vec::new(),
            origin: Origin::UNKNOWN,
            pins: Vec::new(),
        }
    }

    /// Records `origin` on a handle made for the top-level value.
    pub fn with_origin(mut self, origin: Origin) -> Self {
        self.origin = origin;
        self
    }

    /// Releases the handles this encoding created (after an error: the host
    /// never learns their ids).
    /// If `e` is a runtime panic raised as a message string (see
    /// [`runtime_panic`]), writes it as an instance of its `baml.panics` class
    /// (tag 13: class name, then the fields) and returns `true`.
    ///
    /// # Safety
    /// `e` is a live value.
    pub unsafe fn encode_runtime_panic(&mut self, e: Value) -> Result<bool, String> {
        // Only a value the runtime marked as a panic; never by its text alone.
        let marked = match e.as_ptr() {
            // SAFETY: a heap value points at a live object starting with its header.
            Some(p) if tag::is_heap_tag(e.type_id()) => unsafe {
                (*p.cast::<ObjectHeader>()).is_panic()
            },
            _ => false,
        };
        if !marked {
            return Ok(false);
        }
        // SAFETY: caller contract; string bytes are read in place.
        let Some(bytes) = (unsafe { bex2_runtime::ops::read_string_bytes(e) }) else {
            return Ok(false);
        };
        let Some((class, fields)) = std::str::from_utf8(bytes).ok().and_then(runtime_panic) else {
            return Ok(false);
        };
        self.out.put_u8(dyn_tag::UNLISTED_INSTANCE);
        self.out.put_blob(class.as_bytes())?;
        self.out.put_count(fields.len())?;
        for (name, value) in fields {
            self.out.put_blob(name.as_bytes())?;
            let PanicField::Str(s) = value;
            self.out.put_u8(dyn_tag::STRING);
            self.out.put_blob(s.as_bytes())?;
        }
        Ok(true)
    }

    /// Whether this encoding issued any handle.
    pub fn issued_handles(&self) -> bool {
        !self.added.is_empty()
    }

    pub fn roll_back(&mut self) {
        for h in self.added.drain(..) {
            self.handles.release(h);
        }
    }

    /// Writes a new handle for `v` (a live value; the worker is running, so it
    /// cannot move before the table holds it).
    fn put_handle(&mut self, v: Value, origin: Origin) -> Result<(), String> {
        let h = self
            .handles
            .insert(v, origin)
            .ok_or("too many live handles (2^24 - 1): release some")?;
        self.added.push(h);
        self.out.put_u64(h);
        Ok(())
    }

    /// Writes a host value (tag 17 and its token), the same in the typed and
    /// the self-describing form. No handle: the host owns the value.
    ///
    /// # Safety
    /// `v` is a live instance of `baml.host.Value`.
    unsafe fn put_host_value(&mut self, v: Value) -> Result<(), String> {
        // SAFETY: caller contract; encoding does not allocate.
        let (token, pin) = unsafe { host_value_token(v) }
            .ok_or("a host value without its token (not made by this library)")?;
        self.out.put_u8(dyn_tag::HOST_VALUE);
        self.out.put_u64(token);
        self.pins.push(pin);
        Ok(())
    }

    /// Enters a container: checks the depth and that the container is not
    /// already on the path (a cycle).
    fn enter(&mut self, v: Value, depth: usize) -> Result<(), String> {
        if depth >= MAX_DEPTH {
            return Err(format!("value is nested deeper than {MAX_DEPTH} levels"));
        }
        let addr = v.as_ptr_unchecked() as usize;
        if self.path.contains(&addr) {
            return Err("value contains itself (a cycle); it cannot be copied".to_string());
        }
        self.path.push(addr);
        Ok(())
    }

    fn leave(&mut self) {
        self.path.pop();
    }

    /// Encodes `v` as a value of static type `ty`.
    ///
    /// # Safety
    /// `v` must be a live heap value (or immediate) and `ty` a valid type object.
    pub unsafe fn encode(
        &mut self,
        v: Value,
        ty: *const TypeObject,
        depth: usize,
    ) -> Result<(), String> {
        if ty.is_null() {
            // SAFETY: forwarded contract.
            return unsafe { self.encode_dynamic(v, depth) };
        }
        // SAFETY: `ty` is a static type object.
        let t = unsafe { &*ty };
        match t.kind {
            TypeKind::Int => match v.type_id() {
                tag::INT => {
                    self.out.put_u64(v.payload.0 as u64);
                    Ok(())
                }
                other => Err(mismatch("int", other)),
            },
            TypeKind::Float => match v.type_id() {
                tag::FLOAT => {
                    self.out.put_u64(v.payload.0 as u64);
                    Ok(())
                }
                #[allow(clippy::cast_precision_loss)]
                tag::INT => {
                    let f = (v.payload.0 as u64).cast_signed() as f64;
                    self.out.put_u64(f.to_bits());
                    Ok(())
                }
                other => Err(mismatch("float", other)),
            },
            TypeKind::Bool => match v.as_bool() {
                Some(b) => {
                    self.out.put_u8(u8::from(b));
                    Ok(())
                }
                None => Err(mismatch("bool", v.type_id())),
            },
            TypeKind::Null
            | TypeKind::LiteralInt
            | TypeKind::LiteralBool
            | TypeKind::LiteralFloat
            | TypeKind::LiteralString => Ok(()),
            TypeKind::String => {
                // SAFETY: `v` is live; string bytes are read without allocating.
                let bytes = unsafe { read_string_bytes(v) }
                    .ok_or_else(|| mismatch("string", v.type_id()))?;
                self.out.put_blob(bytes)
            }
            TypeKind::Bytes => {
                // SAFETY: as above, for a `BytesObject`.
                let bytes =
                    unsafe { read_bytes_slice(v) }.ok_or_else(|| mismatch("bytes", v.type_id()))?;
                self.out.put_blob(bytes)
            }
            // SAFETY: forwarded contract.
            TypeKind::Bigint => {
                // A bigint literal type takes only its own value (`is_type`
                // treats it as any bigint).
                if let Some(lit) = bigint_literal(t)
                    && (v.type_id() != tag::BIGINT || !unsafe { bigint_value_is(v, lit) })
                {
                    return Err(format!("expected the literal {lit}n"));
                }
                // SAFETY: forwarded contract.
                unsafe { self.encode_bigint(v) }
            }
            TypeKind::Class => {
                if v.type_id() != tag::INSTANCE {
                    return Err(mismatch("class instance", v.type_id()));
                }
                // SAFETY: forwarded contract; `v` is an instance.
                unsafe { self.encode_instance_fields(v, depth) }
            }
            TypeKind::Enum => {
                if v.type_id() != tag::ENUM_VARIANT {
                    return Err(mismatch("enum value", v.type_id()));
                }
                // SAFETY: `v` is an enum variant (static object).
                let idx = unsafe { variant_index(v) }?;
                self.out.put_u32(idx);
                Ok(())
            }
            TypeKind::Optional | TypeKind::Union => {
                // The flat view: one presence byte when null is in the type,
                // then one member index when more than one member is left.
                let flat = flatten(t);
                if flat.members.is_empty() {
                    return if v.is_null() {
                        Ok(())
                    } else {
                        Err(mismatch("null", v.type_id()))
                    };
                }
                if flat.nullable {
                    if v.is_null() {
                        self.out.put_u8(0);
                        return Ok(());
                    }
                    self.out.put_u8(1);
                }
                if let [only] = flat.members.as_slice() {
                    // SAFETY: forwarded contract.
                    return unsafe { self.encode(v, *only, depth + 1) };
                }
                // SAFETY: forwarded contract.
                unsafe { self.encode_union_member(v, flat.members.as_slice(), depth) }
            }
            TypeKind::Array => {
                if v.type_id() != tag::ARRAY {
                    return Err(mismatch("list", v.type_id()));
                }
                let elem = type_args(t).first().copied().unwrap_or(std::ptr::null());
                self.enter(v, depth)?;
                // SAFETY: `v` is a live array.
                let r = unsafe { self.encode_array(v, Elem::Typed(elem), depth) };
                self.leave();
                r
            }
            TypeKind::Map => {
                if v.type_id() != tag::MAP {
                    return Err(mismatch("map", v.type_id()));
                }
                let args = type_args(t);
                let k = args.first().copied().unwrap_or(std::ptr::null());
                let val = args.get(1).copied().unwrap_or(std::ptr::null());
                self.enter(v, depth)?;
                // SAFETY: `v` is a live map.
                let r = unsafe { self.encode_map(v, (Elem::Typed(k), Elem::Typed(val)), depth) };
                self.leave();
                r
            }
            TypeKind::Tuple => {
                if v.type_id() != tag::TUPLE {
                    return Err(mismatch("tuple", v.type_id()));
                }
                let items = type_args(t);
                self.enter(v, depth)?;
                // SAFETY: `v` is a live tuple.
                let r = unsafe { self.encode_tuple(v, Items::Typed(items), depth) };
                self.leave();
                r
            }
            // SAFETY: forwarded contract.
            TypeKind::Unknown | TypeKind::Interface => unsafe { self.encode_dynamic(v, depth) },
            TypeKind::Function => {
                if !tag::is_callable_tag(v.type_id()) {
                    return Err(mismatch("function", v.type_id()));
                }
                // Only a top-level value has a known declared type.
                let origin = if depth == 0 {
                    self.origin
                } else {
                    Origin::UNKNOWN
                };
                self.put_handle(v, origin)
            }
            TypeKind::Future => {
                if v.type_id() != tag::FUTURE {
                    return Err(mismatch("future", v.type_id()));
                }
                let origin = if depth == 0 {
                    self.origin
                } else {
                    Origin::UNKNOWN
                };
                self.put_handle(v, origin)
            }
            TypeKind::Type => Err(format!(
                "a value of type {} cannot cross the boundary",
                kind_name(t.kind)
            )),
            TypeKind::Never => Err("a value of type `never` cannot exist".to_string()),
        }
    }

    /// Writes the flat member index of `v` among `members` (two or more),
    /// then `v` in that member's typed form. The member that is exactly the
    /// value's run-time type goes first, then the first member that accepts
    /// it. Nothing is left written when no member takes it.
    ///
    /// # Safety
    /// `v` is a live value; `members` are static type objects.
    unsafe fn encode_union_member(
        &mut self,
        v: Value,
        members: &[*const TypeObject],
        depth: usize,
    ) -> Result<(), String> {
        let mut why = None;
        // The member that is exactly the value's run-time type goes
        // first (a list or map built under a member's element types,
        // an instance's own class): the value comes back as the arm
        // it was built under. Then the first member that accepts it.
        // SAFETY: `v` is live; static types; nothing allocates.
        let exact = unsafe { exact_member(v, members) };
        let order = exact
            .into_iter()
            .chain((0..members.len()).filter(move |&j| Some(j) != exact));
        for i in order {
            let m = members[i];
            // SAFETY: `is_type` reads the value and static types; it does not allocate.
            if !unsafe { is_type(self.worker, v, m) } {
                continue;
            }
            // `is_type` does not see bigint literal values (`[2n]` passes
            // as a `1n[]`): the encoding checks them at every depth, and
            // a member it refuses is undone before the next is tried.
            let (mark, handles, pins) = (self.out.len(), self.added.len(), self.pins.len());
            self.out.put_u32(u32::try_from(i).unwrap_or(u32::MAX));
            // SAFETY: forwarded contract.
            match unsafe { self.encode(v, m, depth + 1) } {
                Ok(()) => return Ok(()),
                Err(e) => {
                    self.out.truncate(mark);
                    self.pins.truncate(pins);
                    for h in self.added.drain(handles..) {
                        self.handles.release(h);
                    }
                    why = Some(e);
                }
            }
        }
        Err(why.unwrap_or_else(|| {
            format!(
                "value (tag {}) matches no member of its union type",
                v.type_id()
            )
        }))
    }

    /// Encodes `v` in the self-describing form at a position whose declared
    /// type is `ty` (a host function's argument, the result or thrown value
    /// of a call through a function value, an exported function's thrown
    /// value, and the positions nested in those that the self-describing
    /// form reaches: list elements, map keys and values, tuple items; never
    /// inside an unlisted instance, whose field types a host cannot read in
    /// `describe`). Where that type is a union with two
    /// or more flat members, the value is written in the member form (tag
    /// 16, the run-time member's index, its typed form): the form the library
    /// takes from a host. A value no member takes, and any position whose
    /// type is `unknown` or not a union, is written as `encode_dynamic` does.
    ///
    /// # Safety
    /// `v` must be a live heap value or an immediate.
    pub unsafe fn encode_dynamic_as(
        &mut self,
        v: Value,
        ty: *const TypeObject,
        depth: usize,
    ) -> Result<(), String> {
        // SAFETY: a non-null type pointer is a static type object.
        let Some(t) = (unsafe { ty.as_ref() }) else {
            // SAFETY: forwarded contract.
            return unsafe { self.encode_dynamic(v, depth) };
        };
        if depth >= MAX_DEPTH {
            return Err(format!("value is nested deeper than {MAX_DEPTH} levels"));
        }
        match (t.kind, v.type_id()) {
            (TypeKind::Optional | TypeKind::Union, _) if !v.is_null() => {
                let flat = flatten(t);
                match flat.members.as_slice() {
                    // SAFETY: forwarded contract.
                    [only] => unsafe { self.encode_dynamic_as(v, *only, depth) },
                    ms @ [_, _, ..] => {
                        let (mark, handles, pins) =
                            (self.out.len(), self.added.len(), self.pins.len());
                        self.out.put_u8(dyn_tag::MEMBER);
                        // SAFETY: forwarded contract.
                        if unsafe { self.encode_union_member(v, ms, depth) }.is_ok() {
                            return Ok(());
                        }
                        // No member takes it (an error the throws type does
                        // not name, raised by the runtime): as it is.
                        self.out.truncate(mark);
                        self.pins.truncate(pins);
                        for h in self.added.drain(handles..) {
                            self.handles.release(h);
                        }
                        // SAFETY: forwarded contract.
                        unsafe { self.encode_dynamic(v, depth) }
                    }
                    // SAFETY: forwarded contract.
                    [] => unsafe { self.encode_dynamic(v, depth) },
                }
            }
            (TypeKind::Array, tag::ARRAY) => {
                self.out.put_u8(dyn_tag::LIST);
                let elem = type_args(t).first().copied().unwrap_or(std::ptr::null());
                self.enter(v, depth)?;
                // SAFETY: `v` is a live array.
                let r = unsafe { self.encode_array(v, Elem::As(elem), depth) };
                self.leave();
                r
            }
            (TypeKind::Map, tag::MAP) => {
                self.out.put_u8(dyn_tag::MAP);
                let args = type_args(t);
                let k = args.first().copied().unwrap_or(std::ptr::null());
                let val = args.get(1).copied().unwrap_or(std::ptr::null());
                self.enter(v, depth)?;
                // SAFETY: `v` is a live map.
                let r = unsafe { self.encode_map(v, (Elem::As(k), Elem::As(val)), depth) };
                self.leave();
                r
            }
            (TypeKind::Tuple, tag::TUPLE) => {
                self.out.put_u8(dyn_tag::TUPLE);
                self.enter(v, depth)?;
                // SAFETY: `v` is a live tuple.
                let r = unsafe { self.encode_tuple(v, Items::As(type_args(t)), depth) };
                self.leave();
                r
            }
            // SAFETY: forwarded contract.
            _ => unsafe { self.encode_dynamic(v, depth) },
        }
    }

    /// Encodes `v` in the self-describing form.
    ///
    /// # Safety
    /// `v` must be a live heap value or an immediate.
    pub unsafe fn encode_dynamic(&mut self, v: Value, depth: usize) -> Result<(), String> {
        if depth >= MAX_DEPTH {
            return Err(format!("value is nested deeper than {MAX_DEPTH} levels"));
        }
        match v.type_id() {
            tag::NULL => {
                self.out.put_u8(dyn_tag::NULL);
                Ok(())
            }
            tag::BOOL => {
                self.out.put_u8(dyn_tag::BOOL);
                self.out.put_u8(u8::from(v.as_bool().unwrap_or(false)));
                Ok(())
            }
            tag::INT => {
                self.out.put_u8(dyn_tag::INT);
                self.out.put_u64(v.payload.0 as u64);
                Ok(())
            }
            tag::FLOAT => {
                self.out.put_u8(dyn_tag::FLOAT);
                self.out.put_u64(v.payload.0 as u64);
                Ok(())
            }
            tag::STRING | tag::STRING_SLICE | tag::EXTERNAL_STRING => {
                self.out.put_u8(dyn_tag::STRING);
                // SAFETY: `v` is a live string.
                let bytes = unsafe { read_string_bytes(v) }.unwrap_or(&[]);
                self.out.put_blob(bytes)
            }
            tag::BYTES => {
                self.out.put_u8(dyn_tag::BYTES);
                // SAFETY: `v` is a live bytes object.
                let bytes = unsafe { read_bytes_slice(v) }.unwrap_or(&[]);
                self.out.put_blob(bytes)
            }
            tag::BIGINT => {
                self.out.put_u8(dyn_tag::BIGINT);
                // SAFETY: `v` is a live bigint.
                unsafe { self.encode_bigint(v) }
            }
            tag::ARRAY => {
                self.out.put_u8(dyn_tag::LIST);
                self.enter(v, depth)?;
                // SAFETY: `v` is a live array.
                let r = unsafe { self.encode_array(v, Elem::Dyn, depth) };
                self.leave();
                r
            }
            tag::MAP => {
                self.out.put_u8(dyn_tag::MAP);
                self.enter(v, depth)?;
                // SAFETY: `v` is a live map.
                let r = unsafe { self.encode_map(v, (Elem::Dyn, Elem::Dyn), depth) };
                self.leave();
                r
            }
            tag::TUPLE => {
                self.out.put_u8(dyn_tag::TUPLE);
                self.enter(v, depth)?;
                // SAFETY: `v` is a live tuple.
                let r = unsafe { self.encode_tuple(v, Items::Dyn, depth) };
                self.leave();
                r
            }
            tag::INSTANCE => {
                let inst = v.as_ptr_unchecked().cast::<InstanceObject>();
                // SAFETY: `v` is a live instance; its class is a static object.
                let class = unsafe { (*inst).class };
                if is_host_value_class(class) {
                    // SAFETY: an instance of `baml.host.Value`.
                    return unsafe { self.put_host_value(v) };
                }
                if let Some(id) = self.program.type_id_of(class) {
                    self.out.put_u8(dyn_tag::INSTANCE);
                    self.out.put_u32(id);
                    // SAFETY: forwarded contract.
                    unsafe { self.encode_instance_fields(v, depth) }
                } else {
                    // SAFETY: forwarded contract.
                    unsafe { self.encode_unlisted_instance(v, class, depth) }
                }
            }
            tag::ENUM_VARIANT => {
                let ev = v.as_ptr_unchecked().cast::<EnumVariantObject>();
                // SAFETY: enum variants are static objects.
                let class = unsafe { (*ev).enum_class };
                if let Some(id) = self.program.type_id_of(class) {
                    self.out.put_u8(dyn_tag::ENUM);
                    self.out.put_u32(id);
                    // SAFETY: as above.
                    let idx = unsafe { variant_index(v) }?;
                    self.out.put_u32(idx);
                } else {
                    self.out.put_u8(dyn_tag::UNLISTED_ENUM);
                    self.out
                        .put_blob(self.program.qualified_name(class).as_bytes())?;
                    // SAFETY: static variant name.
                    let name =
                        unsafe { crate::program::static_str((*ev).name_ptr, (*ev).name_len) };
                    self.out.put_blob(name.as_bytes())?;
                }
                Ok(())
            }
            t if tag::is_callable_tag(t) => {
                self.out.put_u8(dyn_tag::HANDLE);
                self.put_handle(v, Origin::UNKNOWN)?;
                self.out.put_u8(handle_kind::FUNCTION);
                Ok(())
            }
            tag::FUTURE => {
                self.out.put_u8(dyn_tag::HANDLE);
                self.put_handle(v, Origin::UNKNOWN)?;
                self.out.put_u8(handle_kind::FUTURE);
                Ok(())
            }
            other => Err(format!(
                "a value of kind `{}` cannot cross the boundary",
                tag_name(other)
            )),
        }
    }

    unsafe fn encode_bigint(&mut self, v: Value) -> Result<(), String> {
        if v.type_id() != tag::BIGINT {
            return Err(mismatch("bigint", v.type_id()));
        }
        let b = v.as_ptr_unchecked().cast::<BigintObject>();
        // SAFETY: `v` is a live bigint; limbs are inline and immutable.
        let (negative, limbs) = unsafe {
            let hdr: ObjectHeader = (*b).header;
            let n = usize::try_from((*b).limb_count).unwrap_or(0);
            (
                hdr.payload_27() != 0,
                std::slice::from_raw_parts(BigintObject::limbs_ptr(b), n),
            )
        };
        let mut mag: Vec<u8> = limbs.iter().flat_map(|l| l.to_le_bytes()).collect();
        while mag.last() == Some(&0) {
            mag.pop();
        }
        self.out.put_u8(u8::from(negative && !mag.is_empty()));
        self.out.put_blob(&mag)
    }

    /// Typed fields of an instance, in declaration order.
    unsafe fn encode_instance_fields(&mut self, v: Value, depth: usize) -> Result<(), String> {
        let inst = v.as_ptr_unchecked().cast::<InstanceObject>();
        // SAFETY: `v` is a live instance with a static class.
        let class: &ClassObject = unsafe { &*(*inst).class };
        if is_host_value_class(std::ptr::from_ref(class)) {
            // SAFETY: an instance of `baml.host.Value`.
            return unsafe { self.put_host_value(v) };
        }
        if is_opaque_class(class) {
            // The typed form of an opaque object is its handle.
            return self.put_handle(v, Origin::UNKNOWN);
        }
        self.enter(v, depth)?;
        let generic = class.generic_count as usize;
        // SAFETY: the instance has `generic + field_count` slots.
        let slots = unsafe { InstanceObject::slots_ptr(inst) };
        for (i, fd) in class_fields(class).iter().enumerate() {
            // SAFETY: slot index within the instance's slot count.
            let fv = unsafe { atomic_load_value_relaxed(slots.add(generic + i)) };
            // SAFETY: `fv` is reachable from a live instance.
            if let Err(e) = unsafe { self.encode(fv, fd.ty, depth + 1) } {
                self.leave();
                // SAFETY: static field name.
                let name = unsafe { crate::program::static_str(fd.name_ptr, fd.name_len) };
                return Err(format!("field `{name}`: {e}"));
            }
        }
        self.leave();
        Ok(())
    }

    unsafe fn encode_unlisted_instance(
        &mut self,
        v: Value,
        class: *const ClassObject,
        depth: usize,
    ) -> Result<(), String> {
        // SAFETY: static class object.
        let cls = unsafe { &*class };
        if is_opaque_class(cls) {
            self.out.put_u8(dyn_tag::HANDLE);
            self.put_handle(v, Origin::UNKNOWN)?;
            self.out.put_u8(handle_kind::OBJECT);
            return Ok(());
        }
        self.out.put_u8(dyn_tag::UNLISTED_INSTANCE);
        self.out
            .put_blob(self.program.qualified_name(class).as_bytes())?;
        let fields = class_fields(cls);
        self.out.put_count(fields.len())?;
        self.enter(v, depth)?;
        let inst = v.as_ptr_unchecked().cast::<InstanceObject>();
        // SAFETY: live instance with `generic + field_count` slots.
        let slots = unsafe { InstanceObject::slots_ptr(inst) };
        let generic = cls.generic_count as usize;
        for (i, fd) in fields.iter().enumerate() {
            // SAFETY: static field name; slot index within bounds.
            let name = unsafe { crate::program::static_str(fd.name_ptr, fd.name_len) };
            if let Err(e) = self.out.put_blob(name.as_bytes()) {
                self.leave();
                return Err(e);
            }
            // SAFETY: as above.
            let fv = unsafe { atomic_load_value_relaxed(slots.add(generic + i)) };
            // SAFETY: reachable from a live instance.
            // Plain, at any depth inside: a host has no declared field types
            // for a class `describe` does not list, so no member index (tag
            // 16) is written here; it could not know the list it refers to.
            if let Err(e) = unsafe { self.encode_dynamic(fv, depth + 1) } {
                self.leave();
                return Err(format!("field `{name}`: {e}"));
            }
        }
        self.leave();
        Ok(())
    }

    /// `elem = None` means self-describing elements.
    unsafe fn encode_array(&mut self, v: Value, elem: Elem, depth: usize) -> Result<(), String> {
        let arr = v.as_ptr_unchecked().cast::<ArrayObject>();
        // SAFETY: `(len, storage)` is published with one 128-bit store; the snapshot is consistent.
        let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
        let len = if storage.is_null() {
            0
        } else {
            // SAFETY: live storage object; never read past its capacity.
            len.min(unsafe { (*storage).cap })
        };
        self.out.put_count(len)?;
        if len == 0 {
            return Ok(());
        }
        // SAFETY: `storage` holds `cap >= len` values.
        let data = unsafe { ArrayStorageObject::data_ptr(storage) };
        for i in 0..len {
            // SAFETY: `i < len <= cap`.
            let x = unsafe { atomic_load_value_relaxed(data.add(i)) };
            // SAFETY: reachable from a live array.
            let r = unsafe { self.encode_elem(x, elem, depth + 1) };
            r.map_err(|e| format!("[{i}]: {e}"))?;
        }
        Ok(())
    }

    unsafe fn encode_map(
        &mut self,
        v: Value,
        (kt, vt): (Elem, Elem),
        depth: usize,
    ) -> Result<(), String> {
        let map = v.as_ptr_unchecked().cast::<MapObject>();
        // SAFETY: live map; the fields are word-sized and read atomically.
        let (entries, used, live) = unsafe {
            (
                load_word((&raw const (*map).entries).cast::<usize>()) as *mut MapEntriesObject,
                load_word(&raw const (*map).used),
                load_word(&raw const (*map).len),
            )
        };
        let used = if entries.is_null() {
            0
        } else {
            // SAFETY: live entries object; never read past its capacity.
            used.min(unsafe { (*entries).cap })
        };
        // Collect the occupied entries first so the count is exact.
        let mut occupied: Vec<(Value, Value)> = Vec::with_capacity(live.min(used));
        if used > 0 {
            // SAFETY: `entries` holds `cap >= used` records.
            let base = unsafe { MapEntriesObject::entries_ptr(entries) };
            for i in 0..used {
                // SAFETY: `i < used <= cap`.
                let e: *mut MapEntry = unsafe { base.add(i) };
                // SAFETY: as above; key and value are read atomically.
                let (occ, key, val) = unsafe {
                    (
                        load_word((&raw const (*e).occupied).cast::<usize>()),
                        atomic_load_value_relaxed(&raw const (*e).key),
                        atomic_load_value_relaxed(&raw const (*e).val),
                    )
                };
                if occ != 0 {
                    occupied.push((key, val));
                }
            }
        }
        self.out.put_count(occupied.len())?;
        for (key, val) in occupied {
            // SAFETY: reachable from a live map (no allocation happened since the read).
            unsafe {
                self.encode_elem(key, kt, depth + 1)?;
                self.encode_elem(val, vt, depth + 1)?;
            }
        }
        Ok(())
    }

    unsafe fn encode_tuple(
        &mut self,
        v: Value,
        items: Items<'_>,
        depth: usize,
    ) -> Result<(), String> {
        let tup = v.as_ptr_unchecked().cast::<TupleObject>();
        // SAFETY: live tuple; `len` is immutable.
        let len = unsafe { (*tup).len };
        // SAFETY: the tuple holds `len` slots.
        let slots = unsafe { TupleObject::slots_ptr(tup) };
        match items {
            Items::Typed(items) => {
                if items.len() != len {
                    return Err(format!(
                        "tuple has {len} items, its type has {}",
                        items.len()
                    ));
                }
                for (i, &t) in items.iter().enumerate() {
                    // SAFETY: `i < len`; reachable from a live tuple.
                    unsafe { self.encode(atomic_load_value_relaxed(slots.add(i)), t, depth + 1) }?;
                }
            }
            Items::Dyn | Items::As(_) => {
                self.out.put_count(len)?;
                for i in 0..len {
                    let elem = match items {
                        Items::As(types) => {
                            Elem::As(types.get(i).copied().unwrap_or(std::ptr::null()))
                        }
                        _ => Elem::Dyn,
                    };
                    // SAFETY: as above.
                    unsafe {
                        self.encode_elem(atomic_load_value_relaxed(slots.add(i)), elem, depth + 1)
                    }?;
                }
            }
        }
        Ok(())
    }
}

/// How the elements of a container are written.
#[derive(Clone, Copy)]
enum Elem {
    /// The typed form of this type.
    Typed(*const TypeObject),
    /// Self-describing.
    Dyn,
    /// Self-describing, guided by this declared type (see `encode_dynamic_as`).
    As(*const TypeObject),
}

/// How the items of a tuple are written.
#[derive(Clone, Copy)]
enum Items<'t> {
    Typed(&'t [*const TypeObject]),
    Dyn,
    As(&'t [*const TypeObject]),
}

impl Encoder<'_> {
    /// One element in the form `elem` says.
    ///
    /// # Safety
    /// `x` is a live value.
    unsafe fn encode_elem(&mut self, x: Value, elem: Elem, depth: usize) -> Result<(), String> {
        // SAFETY: forwarded contract.
        unsafe {
            match elem {
                Elem::Typed(t) => self.encode(x, t, depth),
                Elem::Dyn => self.encode_dynamic(x, depth),
                Elem::As(t) => self.encode_dynamic_as(x, t, depth),
            }
        }
    }
}

/// The index of the union member that is exactly `v`'s run-time type: for a
/// list, the member `T[]` whose element type object is the list's own; for a
/// map, the member `map<K, V>` with the map's key and value type objects; for
/// an instance or enum value, the member naming its class or enum. Type
/// objects are interned per type, so pointer equality is type equality.
/// `None` for any other value (scalars carry no type beyond their kind: a
/// string under `string | "a"` still takes the first member that accepts it).
///
/// # Safety
/// `v` is a live value; its header and type fields are read without allocating.
unsafe fn exact_member(v: Value, members: &[*const TypeObject]) -> Option<usize> {
    let p = v.as_ptr()?;
    let want = |pred: &dyn Fn(&TypeObject) -> bool| {
        members.iter().position(|&m| {
            // SAFETY: union members are static type objects.
            !m.is_null() && pred(unsafe { &*m })
        })
    };
    match v.type_id() {
        tag::ARRAY => {
            // SAFETY: a live array; its element type never changes.
            let elem = unsafe { (*p.cast::<ArrayObject>()).elem_ty };
            if elem.is_null() {
                return None;
            }
            want(&|t| t.kind == TypeKind::Array && type_args(t).first() == Some(&elem))
        }
        tag::MAP => {
            // SAFETY: a live map; its key and value types never change.
            let (k, val) = unsafe {
                let m = p.cast::<MapObject>();
                ((*m).key_ty, (*m).val_ty)
            };
            if k.is_null() || val.is_null() {
                return None;
            }
            want(&|t| t.kind == TypeKind::Map && type_args(t) == [k, val])
        }
        tag::INSTANCE => {
            // SAFETY: a live instance with a static class.
            let class = unsafe { (*p.cast::<InstanceObject>()).class };
            want(&|t| t.kind == TypeKind::Class && std::ptr::eq(t.class, class))
        }
        tag::ENUM_VARIANT => {
            // SAFETY: enum variants are static objects.
            let class = unsafe { (*p.cast::<EnumVariantObject>()).enum_class };
            want(&|t| t.kind == TypeKind::Enum && std::ptr::eq(t.class, class))
        }
        _ => None,
    }
}

/// Reads a word that other workers may update concurrently.
///
/// # Safety
/// `p` must point to a live, 8-byte-aligned word.
unsafe fn load_word(p: *const usize) -> usize {
    // SAFETY: `AtomicUsize` has the same layout as `usize`; the word is aligned and live.
    unsafe { (*p.cast::<AtomicUsize>()).load(Ordering::Relaxed) }
}

/// Position of an enum value among its enum's variants.
///
/// # Safety
/// `v` must be an `ENUM_VARIANT` value pointing at a static variant object.
pub unsafe fn variant_index(v: Value) -> Result<u32, String> {
    let ev = v.as_ptr_unchecked().cast::<EnumVariantObject>();
    // SAFETY: static variant object with a static enum class.
    let class = unsafe { &*(*ev).enum_class };
    let variants = enum_variants(class);
    if let Some(i) = variants.iter().position(|&p| std::ptr::eq(p, ev)) {
        return Ok(u32::try_from(i).unwrap_or(u32::MAX));
    }
    // SAFETY: as above.
    let d = unsafe { (*ev).discriminant };
    if (d as usize) < variants.len() {
        Ok(d)
    } else {
        Err(format!(
            "enum value of `{}` has no known variant",
            class_name(class)
        ))
    }
}

fn mismatch(expected: &str, found: u32) -> String {
    format!("expected {expected}, found a {}", tag_name(found))
}

pub fn tag_name(t: u32) -> &'static str {
    match t {
        tag::NULL => "null",
        tag::BOOL => "bool",
        tag::INT => "int",
        tag::FLOAT => "float",
        tag::STRING | tag::STRING_SLICE | tag::EXTERNAL_STRING => "string",
        tag::INSTANCE => "class instance",
        tag::ENUM_VARIANT => "enum value",
        tag::ARRAY => "list",
        tag::MAP => "map",
        tag::TUPLE => "tuple",
        tag::BIGINT => "bigint",
        tag::BYTES => "bytes",
        tag::FUTURE => "future",
        tag::CLOSURE | tag::BOUND_METHOD | tag::RAW_FUNCTION | tag::REALIZED_FUNCTION => "function",
        tag::HOST_CLOSURE => "host function",
        tag::TYPE => "type",
        tag::OWNED => "native object",
        _ => "runtime object",
    }
}

fn kind_name(k: TypeKind) -> &'static str {
    match k {
        TypeKind::Function => "function",
        TypeKind::Future => "future",
        TypeKind::Type => "type",
        _ => "this kind",
    }
}

#[cfg(test)]
mod tests {
    use super::{PanicField, runtime_panic};

    #[test]
    fn runtime_panic_messages_become_classes() {
        let (c, f) = runtime_panic("panic: DivisionByZero: integer division by zero").unwrap();
        assert_eq!((c, f.len()), ("baml.panics.DivisionByZero", 0));
        let (c, f) = runtime_panic("panic: StackOverflow: call stack limit exceeded").unwrap();
        assert_eq!(c, "baml.panics.StackOverflow");
        assert!(
            matches!(f.as_slice(), [("message", PanicField::Str(m))] if m == "call stack limit exceeded")
        );
        assert!(runtime_panic("boom").is_none());
        assert!(runtime_panic("IndexOutOfBounds: index 7 out of range for length 3").is_none());
        assert!(runtime_panic("panic: something else").is_none());
    }
}
