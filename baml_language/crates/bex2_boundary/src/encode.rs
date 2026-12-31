//! BAML values → flat Format v7 wire slots (library to host).
//!
//! No composite values (`Class`, `List`, `Map`, `Tuple`) ever cross the wire:
//! scalars and leaf values (`null`, `bool`, `int`, `float`, `string`, `bytes`,
//! `bigint`, `enum`, `host_value`, `type`) are written inline as flat tagged
//! slots, and composite/stateful heap objects (`Instance`, `List`, `Map`,
//! `Tuple`, `Opaque`, `Function`, `Future`) cross as
//! `slot_tag::REF_HANDLE (u64 id, u8 kind, u32 type_id)`.
//! Panics use non-recursive leaf/record slots without issuing handles.
//!
//! Encoding never allocates on the BAML heap and never parks, so values read
//! here stay where they are for the whole encode.

use bex2_abi::{value_as_raw_ptr, value_layout};
use bex2_embed::heap::Worker;
use bex2_heap_types::{
    ClassKind, ClassObject, EnumObject, EnumVariantObject, InstanceObject, ObjectLayout,
    PackageObject, RustInstanceObject, ThinPtr, TypeObject, Value,
};

use crate::{
    format::{Writer, handle_kind, slot_tag},
    handles::{HandleTable, Origin},
    hostvalue::{HostValueHold, host_value_hold, host_value_token},
    program::{Program, Ty},
    scan::flat_view,
};

/// Status a thrown value ends a call with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThrownKind {
    Threw,
    Panicked,
    /// `baml.panics.Exit { code }` / `baml.sys.exit(code)`.
    Exited(i64),
}

/// How a thrown value ends the call: a value the runtime marked as a panic,
/// or an instance of a `baml.panics` class, is a panic (`baml.panics.Exit`
/// ends the call Exited with its code); anything else was thrown.
pub fn classify_thrown(value: Value) -> ThrownKind {
    if let Some(class) = class_of(value) {
        // SAFETY: a static class object.
        let c = unsafe { class.as_ref() };
        if qualified_class_name(class) == "baml.panics.Exit" {
            return ThrownKind::Exited(
                Worker::instance_field(value, 0)
                    .and_then(Value::as_int)
                    .unwrap_or(0),
            );
        }
        if c.kind().contains(ClassKind::PANIC) {
            return ThrownKind::Panicked;
        }
    }
    if value.is_panic() {
        ThrownKind::Panicked
    } else {
        ThrownKind::Threw
    }
}

/// The runtime's message string for a panic reported as a `PANIC_RECORD`:
/// inverse of [`runtime_panic`].
pub fn runtime_panic_message(class: &str, fields: &[(&str, &str)]) -> Option<String> {
    let mut f = fields.to_vec();
    f.sort_by_key(|(k, _)| *k);
    match (class, f.as_slice()) {
        ("baml.panics.DivisionByZero", []) => {
            Some("DivisionByZero: integer division by zero".to_string())
        }
        ("baml.panics.StackOverflow", [("message", m)]) => Some(format!("StackOverflow: {m}")),
        ("baml.panics.IndexOutOfBounds", [("index", i), ("length", n)]) => Some(format!(
            "IndexOutOfBounds: index {i} out of range for length {n}"
        )),
        ("baml.panics.MapKeyNotFound", [("key", k)]) => {
            Some(format!("MapKeyNotFound: key `{k}` not found"))
        }
        _ => None,
    }
}

/// A field of a runtime panic, as reported to the host.
#[derive(Clone, Debug, PartialEq)]
pub enum PanicField {
    Str(String),
    Int(i64),
}

/// Recognizes runtime panics raised as message strings marked as panics.
pub fn runtime_panic(msg: &str) -> Option<(&'static str, Vec<(&'static str, PanicField)>)> {
    let msg = msg.strip_prefix("panic: ").unwrap_or(msg);
    if msg.starts_with("DivisionByZero") {
        return Some(("baml.panics.DivisionByZero", Vec::new()));
    }
    if let Some(m) = msg.strip_prefix("StackOverflow") {
        let m = m.strip_prefix(": ").unwrap_or(m);
        return Some((
            "baml.panics.StackOverflow",
            vec![("message", PanicField::Str(m.to_string()))],
        ));
    }
    if let Some(rest) = msg.strip_prefix("IndexOutOfBounds: index ") {
        let (i, n) = rest.split_once(" out of range for length ")?;
        return Some((
            "baml.panics.IndexOutOfBounds",
            vec![
                ("index", PanicField::Int(i.trim().parse().ok()?)),
                ("length", PanicField::Int(n.trim().parse().ok()?)),
            ],
        ));
    }
    if let Some(rest) = msg.strip_prefix("MapKeyNotFound: key `") {
        let key = rest.strip_suffix("` not found")?;
        return Some((
            "baml.panics.MapKeyNotFound",
            vec![("key", PanicField::Str(key.to_string()))],
        ));
    }
    None
}

pub struct Encoder<'a> {
    pub program: &'a Program,
    pub handles: &'a HandleTable,
}

impl Encoder<'_> {
    fn enc<'o>(&'o self, out: &'o mut Vec<u8>) -> Enc<'o> {
        Enc {
            program: self.program,
            handles: self.handles,
            out,
            added: Vec::new(),
            holds: Vec::new(),
        }
    }

    /// Encodes one flat Format v7 value slot (immediates inline; any heap
    /// object as `slot_tag::REF_HANDLE`).
    pub fn ref_value_held(
        &self,
        value: Value,
        origin_ty: Option<&Ty>,
        out: &mut Vec<u8>,
    ) -> Result<Vec<HostValueHold>, String> {
        let mut e = self.enc(out);
        let r = e.put_ref_slot(value, origin_ty);
        e.finish(r).map(|()| std::mem::take(&mut e.holds))
    }

    /// Encodes `u32 count` + `count` flat Format v7 slots sharing `origin_ty`
    /// (used by `baml_lib_list_slice`).
    pub fn ref_values_seq_held(
        &self,
        values: &[Value],
        origin_ty: Option<&Ty>,
        out: &mut Vec<u8>,
    ) -> Result<Vec<HostValueHold>, String> {
        let mut e = self.enc(out);
        let r = (|| {
            e.out.put_count(values.len())?;
            for &v in values {
                e.put_ref_slot(v, origin_ty)?;
            }
            Ok(())
        })();
        e.finish(r).map(|()| std::mem::take(&mut e.holds))
    }

    /// Host callback arguments: `u32 count` + `count` flat Format v7 slots.
    pub fn host_args_held(
        &self,
        params: &[Ty],
        args: &[Value],
        out: &mut Vec<u8>,
    ) -> Result<Vec<HostValueHold>, String> {
        let mut e = self.enc(out);
        let r = (|| {
            e.out.put_count(args.len())?;
            for (i, &v) in args.iter().enumerate() {
                e.put_ref_slot(v, params.get(i))
                    .map_err(|err| format!("argument {i}: {err}"))?;
            }
            Ok(())
        })();
        e.finish(r).map(|()| std::mem::take(&mut e.holds))
    }

    /// Flat map keys prefixed by `u32 count` (string/int/bool/enum/bigint inline).
    pub fn map_keys_held(
        &self,
        entries: &[(Value, Value)],
        out: &mut Vec<u8>,
    ) -> Result<Vec<HostValueHold>, String> {
        let mut e = self.enc(out);
        let r = (|| {
            e.out.put_count(entries.len())?;
            for &(k, _) in entries {
                e.put_leaf_or_ref_slot(k, true)?;
            }
            Ok(())
        })();
        e.finish(r).map(|()| std::mem::take(&mut e.holds))
    }

    /// Flat map `(inline_key_slot, ref_value_slot)` pairs prefixed by `u32 count`.
    pub fn map_entries_ref_held(
        &self,
        entries: &[(Value, Value)],
        val_origin_ty: Option<&Ty>,
        out: &mut Vec<u8>,
    ) -> Result<Vec<HostValueHold>, String> {
        let mut e = self.enc(out);
        let r = (|| {
            e.out.put_count(entries.len())?;
            for &(k, v) in entries {
                e.put_leaf_or_ref_slot(k, true)?;
                e.put_ref_slot(v, val_origin_ty)?;
            }
            Ok(())
        })();
        e.finish(r).map(|()| std::mem::take(&mut e.holds))
    }

    /// Thrown or panicked value: panics encode as flat `PANIC_RECORD` / `STRING`
    /// without issuing handles; thrown BAML values encode as one flat ref slot.
    pub fn thrown_held(
        &self,
        value: Value,
        out: &mut Vec<u8>,
    ) -> Result<Vec<HostValueHold>, String> {
        if classify_thrown(value) == ThrownKind::Panicked {
            let mut e = self.enc(out);
            let r = e.put_panic_slot(value);
            return e.finish(r).map(|()| std::mem::take(&mut e.holds));
        }
        self.ref_value_held(value, None, out)
    }

    /// Unhandled task failure: never issues handles (which could leak if the
    /// event is never observed or the library shuts down before delivery).
    pub fn thrown_unhandled_held(
        &self,
        value: Value,
        out: &mut Vec<u8>,
    ) -> Result<Vec<HostValueHold>, String> {
        let mut e = self.enc(out);
        let r = if classify_thrown(value) == ThrownKind::Panicked || class_of(value).is_some() {
            e.put_panic_slot(value)
        } else {
            e.put_leaf_only_slot(value)
        };
        e.finish(r).map(|()| std::mem::take(&mut e.holds))
    }
}

/// Encodes `baml.panics.HostContractViolation { message, class_name, language }`
/// as a flat `slot_tag::PANIC_RECORD`.
pub fn contract_violation(
    message: &str,
    class_name: Option<&str>,
    language: Option<&str>,
) -> Vec<u8> {
    let mut out = Vec::new();
    out.put_u8(slot_tag::PANIC_RECORD);
    let _ = out.put_blob(b"baml.panics.HostContractViolation");
    out.put_u32(3);
    let _ = out.put_blob(b"message");
    out.put_u8(slot_tag::STRING);
    let _ = out.put_blob(message.as_bytes());
    let _ = out.put_blob(b"class_name");
    put_opt_string(&mut out, class_name);
    let _ = out.put_blob(b"language");
    put_opt_string(&mut out, language);
    out
}

/// Appends rendered BAML stack-trace lines (`u32` count, then length-prefixed
/// UTF-8 lines) extracted from `context` (`baml.errors.Context`) onto `out`
/// when at least one frame is present. Does nothing when `context` is null or
/// carries no frames, keeping trace-less thrown payloads unchanged.
pub fn encode_stack_trace(context: Value, out: &mut Vec<u8>) {
    if context.is_null() {
        return;
    }
    // `baml.errors.Context` field 1 is `stack_trace: baml.errors.StackTrace`.
    let Some(trace_val) = Worker::instance_field(context, 1) else {
        return;
    };
    if trace_val.is_null() {
        return;
    }
    // `baml.errors.StackTrace` field 0 is `frames: baml.errors.StackFrame[]`.
    let Some(frames_val) = Worker::instance_field(trace_val, 0) else {
        return;
    };
    let n = Worker::list_len(frames_val).unwrap_or(0);
    if n == 0 {
        return;
    }
    let mut lines: Vec<String> = Vec::with_capacity(n);
    // SAFETY: callback only reads string/int fields of live StackFrame instances
    // without allocating on the BAML heap or triggering GC.
    let _ = unsafe {
        Worker::for_each_list_item::<std::convert::Infallible>(frames_val, |_, frame| {
            let file = Worker::instance_field(frame, 0)
                .and_then(str_of)
                .unwrap_or_default();
            let line = Worker::instance_field(frame, 1)
                .and_then(Value::as_int)
                .unwrap_or(0);
            let func = Worker::instance_field(frame, 2)
                .and_then(str_of)
                .unwrap_or_default();
            if file.is_empty() && line == 0 {
                if !func.is_empty() {
                    lines.push(format!("in {func}"));
                }
            } else {
                lines.push(format!("File \"{file}\", line {line}, in {func}"));
            }
            Ok(())
        })
    };
    if lines.is_empty() {
        return;
    }
    if out.put_count(lines.len()).is_err() {
        return;
    }
    for line in &lines {
        let _ = out.put_blob(line.as_bytes());
    }
}

fn put_opt_string(out: &mut Vec<u8>, s: Option<&str>) {
    match s {
        Some(s) => {
            out.put_u8(slot_tag::STRING);
            let _ = out.put_blob(s.as_bytes());
        }
        None => out.put_u8(slot_tag::NULL),
    }
}

struct Enc<'o> {
    program: &'o Program,
    handles: &'o HandleTable,
    out: &'o mut Vec<u8>,
    added: Vec<u64>,
    holds: Vec<HostValueHold>,
}

impl Enc<'_> {
    fn finish(&mut self, r: Result<(), String>) -> Result<(), String> {
        if r.is_err() {
            for h in self.added.drain(..) {
                self.handles.release(h);
            }
        }
        r
    }

    fn type_description(&self, v: Value) -> Result<String, String> {
        if unsafe { value_layout(v) } != Some(ObjectLayout::Type) {
            return Err(format!("expected type, found {}", value_kind_name(v)));
        }
        let realized = unsafe { &(*value_as_raw_ptr(v).cast::<TypeObject>()).ty };
        let ty = self
            .program
            .ty_of_type_value(realized)
            .map_err(|e| format!("this type cannot be described to the host: {e}"))?;
        Ok(crate::describe::type_value_json(self.program, &ty).to_string())
    }

    fn put_handle(&mut self, v: Value, origin: Origin) -> Result<(), String> {
        let h = self.handles.issue(v, origin)?;
        self.added.push(h);
        self.out.put_u64(h);
        Ok(())
    }

    fn put_host_value(&mut self, v: Value) -> Result<(), String> {
        let (token, hold) = host_value_hold(v)
            .ok_or("a host value without its token (not made by this library)")?;
        self.holds.push(hold);
        self.out.put_u8(slot_tag::HOST_VALUE);
        self.out.put_u64(token);
        Ok(())
    }

    fn put_enum(&mut self, v: Value) -> Result<(), String> {
        let ev = value_as_raw_ptr(v).cast::<EnumVariantObject>();
        let (owner, idx, name) = unsafe { ((*ev).owner, (*ev).index, &*(*ev).name) };
        match self.program.enum_id(owner) {
            Some(id) => {
                self.out.put_u8(slot_tag::ENUM);
                self.out.put_u32(id);
                self.out.put_u32(idx);
                Ok(())
            }
            None => {
                self.out.put_u8(slot_tag::UNLISTED_ENUM);
                self.out.put_blob(qualified_enum_name(owner).as_bytes())?;
                self.out.put_blob(name.as_bytes())
            }
        }
    }

    /// Writes one flat Format v7 ref slot: immediates inline; any handle-bearing
    /// heap object as `slot_tag::REF_HANDLE (u64 id, u8 kind, u32 type_id)`.
    fn put_ref_slot(&mut self, v: Value, declared: Option<&Ty>) -> Result<(), String> {
        if v.is_omitted() {
            self.out.put_u8(slot_tag::OMITTED);
            return Ok(());
        }
        if v.is_null() {
            self.out.put_u8(slot_tag::NULL);
            return Ok(());
        }
        if let Some(b) = v.as_boolean() {
            self.out.put_u8(slot_tag::BOOL);
            self.out.put_u8(u8::from(b));
            return Ok(());
        }
        if let Some(i) = v.as_int() {
            self.out.put_u8(slot_tag::INT);
            self.out.put_u64(i as u64);
            return Ok(());
        }
        if let Some(f) = v.as_float() {
            self.out.put_u8(slot_tag::FLOAT);
            self.out.put_u64(f.to_bits());
            return Ok(());
        }
        if host_value_token(v).is_some() {
            return self.put_host_value(v);
        }
        match unsafe { value_layout(v) } {
            Some(ObjectLayout::String | ObjectLayout::SmallString | ObjectLayout::StringSlice) => {
                let s = str_of(v).ok_or("unreadable string")?;
                self.out.put_u8(slot_tag::STRING);
                self.out.put_blob(s.as_bytes())
            }
            Some(ObjectLayout::Bytes) => {
                let b = bytes_of(v).ok_or("unreadable bytes")?;
                self.out.put_u8(slot_tag::BYTES);
                self.out.put_blob(&b)
            }
            Some(ObjectLayout::BigInt) => {
                let (neg, mag) = bigint_of(v).ok_or("unreadable bigint")?;
                self.out.put_u8(slot_tag::BIGINT);
                self.out.put_u8(u8::from(neg && !mag.is_empty()));
                self.out.put_blob(&mag)
            }
            Some(ObjectLayout::EnumVariant) => self.put_enum(v),
            Some(ObjectLayout::Type) => {
                let desc = self.type_description(v)?;
                self.out.put_u8(slot_tag::TYPE);
                self.out.put_blob(desc.as_bytes())
            }
            _ => {
                let Some(kind) = handle_kind_of_value(v) else {
                    return Err(format!(
                        "a value of kind `{}` cannot cross the boundary",
                        value_kind_name(v)
                    ));
                };
                let type_id = handle_type_id_of_value(self.program, v);
                let origin = resolve_ref_origin(kind, declared);
                self.out.put_u8(slot_tag::REF_HANDLE);
                self.put_handle(v, origin)?;
                self.out.put_u8(kind);
                self.out.put_u32(type_id);
                Ok(())
            }
        }
    }

    /// Writes a flat leaf slot (inline strings/bytes/bigints/enums/scalars)
    /// for map keys (or falls back to `put_ref_slot` if `allow_handle`).
    fn put_leaf_or_ref_slot(&mut self, v: Value, allow_handle: bool) -> Result<(), String> {
        if v.is_null() {
            self.out.put_u8(slot_tag::NULL);
            return Ok(());
        }
        if let Some(b) = v.as_boolean() {
            self.out.put_u8(slot_tag::BOOL);
            self.out.put_u8(u8::from(b));
            return Ok(());
        }
        if let Some(i) = v.as_int() {
            self.out.put_u8(slot_tag::INT);
            self.out.put_u64(i as u64);
            return Ok(());
        }
        if let Some(f) = v.as_float() {
            self.out.put_u8(slot_tag::FLOAT);
            self.out.put_u64(f.to_bits());
            return Ok(());
        }
        if host_value_token(v).is_some() {
            if allow_handle {
                return self.put_host_value(v);
            }
            return Err(
                "cannot copy the error: it holds a value that crosses as a handle".to_string(),
            );
        }
        match unsafe { value_layout(v) } {
            Some(ObjectLayout::String | ObjectLayout::SmallString | ObjectLayout::StringSlice) => {
                let s = str_of(v).ok_or("unreadable string")?;
                self.out.put_u8(slot_tag::STRING);
                self.out.put_blob(s.as_bytes())
            }
            Some(ObjectLayout::Bytes) => {
                let b = bytes_of(v).ok_or("unreadable bytes")?;
                self.out.put_u8(slot_tag::BYTES);
                self.out.put_blob(&b)
            }
            Some(ObjectLayout::BigInt) => {
                let (neg, mag) = bigint_of(v).ok_or("unreadable bigint")?;
                self.out.put_u8(slot_tag::BIGINT);
                self.out.put_u8(u8::from(neg && !mag.is_empty()));
                self.out.put_blob(&mag)
            }
            Some(ObjectLayout::EnumVariant) => self.put_enum(v),
            Some(ObjectLayout::Type) => {
                let desc = self.type_description(v)?;
                self.out.put_u8(slot_tag::TYPE);
                self.out.put_blob(desc.as_bytes())
            }
            _ if allow_handle => self.put_ref_slot(v, None),
            _ => Err(format!(
                "cannot copy unhandled `{}` without issuing a handle",
                value_kind_name(v)
            )),
        }
    }

    fn put_leaf_only_slot(&mut self, v: Value) -> Result<(), String> {
        self.put_leaf_or_ref_slot(v, false)
    }

    /// Writes a panic as a flat `STRING` or `PANIC_RECORD` (never issues handles).
    fn put_panic_slot(&mut self, v: Value) -> Result<(), String> {
        if v.is_panic()
            && let Some(s) = str_of(v)
            && let Some((class, fields)) = runtime_panic(s)
        {
            self.out.put_u8(slot_tag::PANIC_RECORD);
            self.out.put_blob(class.as_bytes())?;
            self.out.put_count(fields.len())?;
            for (name, field) in fields {
                self.out.put_blob(name.as_bytes())?;
                match field {
                    PanicField::Str(s) => {
                        self.out.put_u8(slot_tag::STRING);
                        self.out.put_blob(s.as_bytes())?;
                    }
                    PanicField::Int(i) => {
                        self.out.put_u8(slot_tag::INT);
                        self.out.put_u64(i as u64);
                    }
                }
            }
            return Ok(());
        }
        if let Some(cls) = class_of(v) {
            let class_name = qualified_class_name(cls);
            let fields = unsafe { cls.as_ref().fields() };
            self.out.put_u8(slot_tag::PANIC_RECORD);
            self.out.put_blob(class_name.as_bytes())?;
            self.out.put_count(fields.len())?;
            for (i, f) in fields.iter().enumerate() {
                self.out.put_blob(f.name.as_bytes())?;
                let fv = Worker::instance_field(v, i).unwrap_or(Value::NULL);
                if self.put_leaf_only_slot(fv).is_err() {
                    self.out.put_u8(slot_tag::STRING);
                    let desc = format!("<{}>", value_kind_name(fv));
                    self.out.put_blob(desc.as_bytes())?;
                }
            }
            return Ok(());
        }
        if let Some(s) = str_of(v) {
            self.out.put_u8(slot_tag::STRING);
            return self.out.put_blob(s.as_bytes());
        }
        self.out.put_u8(slot_tag::STRING);
        self.out.put_blob(value_kind_name(v).as_bytes())
    }
}

/// The string a value holds, if it is one.
pub(crate) fn str_of(v: Value) -> Option<&'static str> {
    // SAFETY: header read of a live value; encoding never allocates so the slice stays valid.
    unsafe { bex2_runtime::ops::read_string_bytes(v) }.and_then(|b| std::str::from_utf8(b).ok())
}

/// Copies the bytes of a `uint8array` (`BytesObject`).
fn bytes_of(v: Value) -> Option<Vec<u8>> {
    use std::sync::atomic::Ordering;
    let slice = unsafe { bex2_runtime::ops::read_bytes_slice(v) }?;
    Some(slice.iter().map(|b| b.load(Ordering::Acquire)).collect())
}

/// `(negative, shortest little-endian magnitude bytes)` of a bigint (or an int).
pub(crate) fn bigint_of(v: Value) -> Option<(bool, Vec<u8>)> {
    if let Some(i) = v.as_int() {
        let neg = i < 0;
        let mag = i.unsigned_abs();
        let mut b = mag.to_le_bytes().to_vec();
        while b.last() == Some(&0) {
            b.pop();
        }
        return Some((neg && !b.is_empty(), b));
    }
    Worker::bigint_le(v)
}

/// The class of an instance value (plain or Rust-backed), if it is one.
pub fn class_of(v: Value) -> Option<ThinPtr<ClassObject>> {
    let layout = unsafe { value_layout(v) };
    let nn = std::ptr::NonNull::new(value_as_raw_ptr(v).cast::<()>())?;
    match layout {
        Some(ObjectLayout::Instance) => {
            let p = unsafe { ThinPtr::<InstanceObject>::from_addr(nn) };
            Some(*unsafe { p.as_ref() }.class())
        }
        Some(ObjectLayout::RustInstance) => {
            let p = unsafe { ThinPtr::<RustInstanceObject>::from_addr(nn) };
            Some(*unsafe { p.as_ref() }.class())
        }
        _ => None,
    }
}

fn package_prefix(pkg: Option<&ThinPtr<PackageObject>>) -> &'static str {
    match pkg {
        Some(p) if &*unsafe { p.as_ref() }.claimed_name == "baml" => "baml.",
        _ => "",
    }
}

fn join_name(prefix: &str, ns: Option<&str>, name: &str) -> String {
    let mut out = prefix.to_string();
    if let Some(ns) = ns
        && !ns.is_empty()
    {
        out.push_str(ns);
        out.push('.');
    }
    out.push_str(name);
    out
}

/// `package.namespace.Name` for library classes, `namespace.Name` for the
/// program's own.
pub fn qualified_class_name(class: ThinPtr<ClassObject>) -> String {
    let c = unsafe { class.as_ref() };
    join_name(
        package_prefix(c.package().as_ref()),
        c.namespace_path().as_deref(),
        c.name(),
    )
}

fn qualified_enum_name(en: ThinPtr<EnumObject>) -> String {
    let e = unsafe { en.as_ref() };
    join_name(
        package_prefix(e.package().as_ref()),
        e.namespace_path().as_deref(),
        e.name(),
    )
}

/// Returns the `format::handle_kind::*` discriminant for any handle-bearing heap
/// value, or `None` for immediate values (`null`, `bool`, `int`, `float`, `enum`, `type`).
pub fn handle_kind_of_value(v: Value) -> Option<u8> {
    if !v.is_object() {
        return None;
    }
    match unsafe { value_layout(v) } {
        Some(
            ObjectLayout::Closure
            | ObjectLayout::BoundMethod
            | ObjectLayout::RawFunction
            | ObjectLayout::RealizedFunction
            | ObjectLayout::HostClosure,
        ) => Some(handle_kind::FUNCTION),
        Some(ObjectLayout::Future) => Some(handle_kind::FUTURE),
        Some(ObjectLayout::RustInstance) => Some(handle_kind::OBJECT),
        Some(ObjectLayout::Instance) => {
            if let Some(c) = class_of(v)
                && unsafe { c.as_ref().kind().contains(ClassKind::RUST) }
            {
                Some(handle_kind::OBJECT)
            } else {
                Some(handle_kind::INSTANCE)
            }
        }
        Some(ObjectLayout::Array) => Some(handle_kind::LIST),
        Some(ObjectLayout::Map) => Some(handle_kind::MAP),
        Some(ObjectLayout::Tuple) => Some(handle_kind::TUPLE),
        _ => None,
    }
}

/// Returns the listed `TypeId` for a `Class`/`Opaque` handle value, or `u32::MAX`
/// for non-named handles (`List`, `Map`, `Tuple`, `Function`, `Future`, or unlisted classes).
pub fn handle_type_id_of_value(program: &Program, v: Value) -> u32 {
    class_of(v)
        .and_then(|c| program.class_id(c))
        .unwrap_or(u32::MAX)
}

fn resolve_ref_origin(kind: u8, declared: Option<&Ty>) -> Origin {
    if let Some(mut ty) = declared {
        while let Ty::Alias(_, body) = ty {
            ty = body;
        }
        let (members, _) = flat_view(ty);
        match kind {
            handle_kind::FUNCTION => {
                let mut fns = members.iter().filter(|m| matches!(m, Ty::Function(_)));
                if let (Some(first), None) = (fns.next(), fns.next()) {
                    return Origin::Typed(first.clone());
                }
            }
            handle_kind::FUTURE => {
                let mut futs = members.iter().filter(|m| matches!(m, Ty::Future(..)));
                if let (Some(first), None) = (futs.next(), futs.next()) {
                    return Origin::Typed(first.clone());
                }
            }
            _ => {}
        }
    }
    match kind {
        handle_kind::FUNCTION | handle_kind::FUTURE => Origin::Untyped,
        _ => Origin::Object,
    }
}

fn value_kind_name(v: Value) -> &'static str {
    if v.is_null() {
        return "null";
    }
    if v.as_boolean().is_some() {
        return "bool";
    }
    if v.as_int().is_some() {
        return "int";
    }
    if v.as_float().is_some() {
        return "float";
    }
    match unsafe { value_layout(v) } {
        Some(ObjectLayout::String | ObjectLayout::SmallString | ObjectLayout::StringSlice) => {
            "string"
        }
        Some(ObjectLayout::Instance) => "class instance",
        Some(ObjectLayout::RustInstance) => "native object",
        Some(ObjectLayout::EnumVariant) => "enum value",
        Some(ObjectLayout::Array) => "list",
        Some(ObjectLayout::Map) => "map",
        Some(ObjectLayout::Tuple) => "tuple",
        Some(ObjectLayout::BigInt) => "bigint",
        Some(ObjectLayout::Bytes) => "bytes",
        Some(ObjectLayout::Future) => "future",
        Some(
            ObjectLayout::Closure
            | ObjectLayout::BoundMethod
            | ObjectLayout::RawFunction
            | ObjectLayout::RealizedFunction,
        ) => "function",
        Some(ObjectLayout::HostClosure) => "host function",
        Some(ObjectLayout::Type) => "type",
        _ => "runtime object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_panic_messages_become_classes() {
        let (c, f) = runtime_panic("DivisionByZero: integer division by zero").unwrap();
        assert_eq!((c, f.len()), ("baml.panics.DivisionByZero", 0));
        let (c, f) = runtime_panic("panic: StackOverflow: call stack limit exceeded").unwrap();
        assert_eq!(c, "baml.panics.StackOverflow");
        assert_eq!(
            f,
            vec![(
                "message",
                PanicField::Str("call stack limit exceeded".into())
            )]
        );
        let (c, f) = runtime_panic("IndexOutOfBounds: index 5 out of range for length 2").unwrap();
        assert_eq!(c, "baml.panics.IndexOutOfBounds");
        assert_eq!(
            f,
            vec![
                ("index", PanicField::Int(5)),
                ("length", PanicField::Int(2))
            ]
        );
        let (c, f) = runtime_panic("MapKeyNotFound: key `zz` not found").unwrap();
        assert_eq!(c, "baml.panics.MapKeyNotFound");
        assert_eq!(f, vec![("key", PanicField::Str("zz".into()))]);
        assert!(runtime_panic("boom").is_none());
        assert!(runtime_panic("IndexOutOfBounds: expected array").is_none());
    }

    #[test]
    fn runtime_panic_messages_round_trip() {
        for msg in [
            "DivisionByZero: integer division by zero",
            "StackOverflow: call stack limit exceeded",
            "IndexOutOfBounds: index 5 out of range for length 2",
            "MapKeyNotFound: key `zz` not found",
        ] {
            let (c, f) = runtime_panic(msg).unwrap();
            let strs: Vec<(&str, String)> = f
                .iter()
                .map(|(n, v)| {
                    (
                        *n,
                        match v {
                            PanicField::Str(s) => s.clone(),
                            PanicField::Int(i) => i.to_string(),
                        },
                    )
                })
                .collect();
            let refs: Vec<(&str, &str)> = strs.iter().map(|(n, v)| (*n, v.as_str())).collect();
            assert_eq!(runtime_panic_message(c, &refs).as_deref(), Some(msg));
        }
    }
}
