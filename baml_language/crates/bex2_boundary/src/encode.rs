//! BAML values → bytes (library to host).
//!
//! The library calls only
//! [`Encoder::result`], [`Encoder::thrown`], [`Encoder::host_args`] and
//! [`classify_thrown`]. Encoding never allocates on the BAML heap and never
//! parks, so values read here stay where they are for the whole encode (a
//! collection waits for the worker running it).
//!
//! Reads go through `baml_native_rt::__glue` (strings, bytes, bigints,
//! lists, maps, tuples, fields, enum discriminants) and read-only object
//! layouts of `bex2_heap_types` (an instance's class, a list's or map's
//! run-time element types, an enum variant's owner and name). Lists and
//! maps are read through `native_rt`'s snapshot accessors, so a value
//! shared with tasks the call left running gives a stale or mixed snapshot,
//! never an out-of-bounds read. Nesting is limited to [`MAX_DEPTH`] and a
//! value that contains itself is refused.

use baml_type::{Literal, RealizedTy};
use bex2_abi::{value_as_raw_ptr, value_layout};
use bex2_embed::heap::Worker;
use bex2_heap_types::{
    ArrayObject, ClassKind, ClassObject, EnumObject, EnumVariantObject, InstanceObject, MapObject,
    ObjectLayout, PackageObject, RustInstanceObject, ThinPtr, TypeHead, TypeObject, Value,
};

use crate::{
    decode::{DEEP_DEPTH, bigint_is_literal, off_deep_stack, on_deep_stack},
    format::{MAX_DEPTH, Writer, dyn_tag, handle_kind},
    handles::{HandleTable, Origin},
    hostvalue::{HostValueHold, host_value_hold, host_value_token},
    program::{Lit, Program, RuntimeType, Ty, TypeId, TypeKind},
    scan::{flat_view, is_host_value_type, substitute},
};

/// Status a thrown value ends a call with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThrownKind {
    Threw,
    Panicked,
    /// `baml.panics.Exit { code }` / `baml.sys.exit(code)`.
    Exited(i64),
}

/// How a thrown value ends the call (README, "Results"): a value the
/// runtime marked as a panic, or an instance of a `baml.panics` class, is a
/// panic (`baml.panics.Exit` ends the call Exited with its code); anything
/// else was thrown.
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

/// The runtime's message string for a panic the library reports as an
/// instance (tag 13) from a message string: the inverse of
/// [`runtime_panic`], so a host that passes such a panic back (a panic
/// reply) gets the same value raised, and reported again the same way.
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

/// A panic the runtime raises as a message string marked as a panic, not as
/// an instance of its `baml.panics` class: `DivisionByZero: ...`,
/// `StackOverflow: ...`, `IndexOutOfBounds: index 5 out of range for length
/// 2`, `MapKeyNotFound: key ...`. Only a string the runtime
/// marked is read this way: a string user code throws stays a string,
/// whatever it says. Returns the class and the fields the message carries
/// (`DivisionByZero.dividend` is not in the message, so it is left out).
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
    /// The result of an export, in the typed form of its return type. A
    /// function value or future in a typed position (the whole result, a
    /// field, an element, a union member) is issued under that position's
    /// declared type (it can be passed back where that type is).
    pub fn result(&self, ty: &Ty, value: Value, out: &mut Vec<u8>) -> Result<(), String> {
        let mut e = self.enc(out);
        let r = e.typed(ty, value, 0);
        e.finish(r)
    }

    /// A thrown or panic value, self-describing (in the member form when
    /// `throws` is a union of two or more flat members). A runtime panic
    /// raised as a message string crosses as an instance of its
    /// `baml.panics` class.
    pub fn thrown(&self, throws: &Ty, value: Value, out: &mut Vec<u8>) -> Result<(), String> {
        let mut e = self.enc(out);
        let r = (|| {
            if value.is_panic() && e.runtime_panic(value)? {
                return Ok(());
            }
            e.dynamic_as(value, throws, 0)
        })();
        e.finish(r)
    }

    /// The arguments of a host call: a `u32` count, then each value
    /// self-describing (member form under a union parameter type).
    pub fn host_args(
        &self,
        params: &[Ty],
        args: &[Value],
        out: &mut Vec<u8>,
    ) -> Result<(), String> {
        let mut e = self.enc(out);
        let r = (|| {
            e.out.put_count(args.len())?;
            for (i, v) in args.iter().enumerate() {
                let ty = params.get(i).unwrap_or(&Ty::Unknown);
                e.dynamic_as(*v, ty, 0)
                    .map_err(|err| format!("argument {i}: {err}"))?;
            }
            Ok(())
        })();
        e.finish(r)
    }

    fn enc<'o>(&'o self, out: &'o mut Vec<u8>) -> Enc<'o> {
        Enc {
            program: self.program,
            handles: self.handles,
            out,
            path: Vec::new(),
            added: Vec::new(),
            holds: Vec::new(),
        }
    }

    /// [`Self::result`], also returning a hold per host value written (keep
    /// them with the bytes until the host has them).
    pub fn result_held(
        &self,
        ty: &Ty,
        value: Value,
        out: &mut Vec<u8>,
    ) -> Result<Vec<HostValueHold>, String> {
        let mut e = self.enc(out);
        let r = e.typed(ty, value, 0);
        e.finish(r).map(|()| std::mem::take(&mut e.holds))
    }

    /// Bridge3 `RETURN_HANDLE` result of an export: immediates (`int`, `float`,
    /// `bool`, `null`, `enum`, `literal`) inline, handle-bearing types (`Class`,
    /// `Generic`, `Opaque`, `List`, `Map`, `Bytes`, `String`, `Bigint`, `Tuple`,
    /// `Function`, `Future`) as `u64` handle ids.
    pub fn result_ref_held(
        &self,
        ty: &Ty,
        value: Value,
        out: &mut Vec<u8>,
    ) -> Result<Vec<HostValueHold>, String> {
        let mut e = self.enc(out);
        let r = e.ref_typed(ty, value, 0);
        e.finish(r).map(|()| std::mem::take(&mut e.holds))
    }

    /// One self-describing Bridge3 ref value: immediates use standard `dyn_tag`s;
    /// any handle-bearing heap object uses `dyn_tag::REF_HANDLE (19)` carrying
    /// `(u64 handle_id, u8 handle_kind, u32 type_id)`.
    pub fn ref_value_held(
        &self,
        value: Value,
        origin_ty: Option<&Ty>,
        out: &mut Vec<u8>,
    ) -> Result<Vec<HostValueHold>, String> {
        let mut e = self.enc(out);
        let r = e.ref_dynamic(value, origin_ty);
        e.finish(r).map(|()| std::mem::take(&mut e.holds))
    }

    /// Multiple self-describing Bridge3 ref values prefixed by `u32 count`
    /// (used by `baml_lib_list_slice`).
    pub fn ref_values_seq_held(
        &self,
        values: &[Value],
        out: &mut Vec<u8>,
    ) -> Result<Vec<HostValueHold>, String> {
        let mut e = self.enc(out);
        let r = (|| {
            e.out.put_count(values.len())?;
            for &v in values {
                e.ref_dynamic(v, None)?;
            }
            Ok(())
        })();
        e.finish(r).map(|()| std::mem::take(&mut e.holds))
    }

    /// Self-describing map keys prefixed by `u32 count` (keys encoded inline).
    pub fn map_keys_held(
        &self,
        entries: &[(Value, Value)],
        out: &mut Vec<u8>,
    ) -> Result<Vec<HostValueHold>, String> {
        let mut e = self.enc(out);
        let r = (|| {
            e.out.put_count(entries.len())?;
            for &(k, _) in entries {
                e.dynamic(k, 0)?;
            }
            Ok(())
        })();
        e.finish(r).map(|()| std::mem::take(&mut e.holds))
    }

    /// Self-describing map `(inline_key, ref_value)` pairs prefixed by `u32 count`.
    pub fn map_entries_ref_held(
        &self,
        entries: &[(Value, Value)],
        out: &mut Vec<u8>,
    ) -> Result<Vec<HostValueHold>, String> {
        let mut e = self.enc(out);
        let r = (|| {
            e.out.put_count(entries.len())?;
            for &(k, v) in entries {
                e.dynamic(k, 0)?;
                e.ref_dynamic(v, None)?;
            }
            Ok(())
        })();
        e.finish(r).map(|()| std::mem::take(&mut e.holds))
    }

    /// Eager value snapshot of any heap object in self-describing format
    /// (detects cycles and reports an error containing `"cycle"`).
    pub fn snapshot_held(
        &self,
        value: Value,
        out: &mut Vec<u8>,
    ) -> Result<Vec<HostValueHold>, String> {
        let mut e = self.enc(out);
        let r = e.dynamic(value, 0);
        e.finish(r).map(|()| std::mem::take(&mut e.holds))
    }

    /// Thrown value in Bridge3 `RETURN_HANDLE` mode: panics remain eager
    /// value-encoded; thrown BAML values (including thrown classes) cross as
    /// self-describing ref values (cycle-safe `*Ref` handles).
    pub fn thrown_ref_held(
        &self,
        throws: &Ty,
        value: Value,
        out: &mut Vec<u8>,
    ) -> Result<Vec<HostValueHold>, String> {
        if value.is_panic() {
            return self.thrown_held(throws, value, out);
        }
        self.ref_value_held(value, None, out)
    }

    /// Host callback arguments in Bridge3 `ref_mode`: `u32 count`, then each
    /// argument as a self-describing ref value (passing `*Ref` handles to S7
    /// callbacks while preserving declared `Function`/`Future` origins).
    pub fn host_args_ref_held(
        &self,
        params: &[Ty],
        args: &[Value],
        out: &mut Vec<u8>,
    ) -> Result<Vec<HostValueHold>, String> {
        let mut e = self.enc(out);
        let r = (|| {
            e.out.put_count(args.len())?;
            for (i, &v) in args.iter().enumerate() {
                let ty = params.get(i);
                e.ref_dynamic(v, ty)
                    .map_err(|err| format!("argument {i}: {err}"))?;
            }
            Ok(())
        })();
        e.finish(r).map(|()| std::mem::take(&mut e.holds))
    }

    /// [`Self::thrown`], also returning the holds of the host values written.
    pub fn thrown_held(
        &self,
        throws: &Ty,
        value: Value,
        out: &mut Vec<u8>,
    ) -> Result<Vec<HostValueHold>, String> {
        let mut e = self.enc(out);
        let r = (|| {
            if value.is_panic() && e.runtime_panic(value)? {
                return Ok(());
            }
            e.dynamic_as(value, throws, 0)
        })();
        e.finish(r).map(|()| std::mem::take(&mut e.holds))
    }

    /// [`Self::thrown_held`] for an unawaited task failure: refuses values
    /// that would issue new handles (which would leak if the future is later
    /// observed or the library shuts down before delivery).
    pub fn thrown_unhandled_held(
        &self,
        value: Value,
        out: &mut Vec<u8>,
    ) -> Result<Vec<HostValueHold>, String> {
        let mut e = self.enc(out);
        let r = (|| {
            if value.is_panic() && e.runtime_panic(value)? {
                return Ok(());
            }
            e.dynamic_as(value, &Ty::Unknown, 0)?;
            if !e.added.is_empty() {
                return Err(
                    "cannot copy the error: it holds a value that crosses as a handle".to_string(),
                );
            }
            Ok(())
        })();
        e.finish(r).map(|()| std::mem::take(&mut e.holds))
    }

    /// [`Self::host_args`], also returning the holds of the host values written.
    pub fn host_args_held(
        &self,
        params: &[Ty],
        args: &[Value],
        out: &mut Vec<u8>,
    ) -> Result<Vec<HostValueHold>, String> {
        let mut e = self.enc(out);
        let r = (|| {
            e.out.put_count(args.len())?;
            for (i, v) in args.iter().enumerate() {
                let ty = params.get(i).unwrap_or(&Ty::Unknown);
                e.dynamic_as(*v, ty, 0)
                    .map_err(|err| format!("argument {i}: {err}"))?;
            }
            Ok(())
        })();
        e.finish(r).map(|()| std::mem::take(&mut e.holds))
    }
}

/// The panic value of a contract violation (a host reply the library could
/// not accept): `baml.panics.HostContractViolation { message, class_name,
/// language }`, self-describing (tag 10 when the class is listed, else tag
/// 13). The library reports a call that ended with one as Panicked with
/// these bytes.
pub fn contract_violation(
    program: &Program,
    message: &str,
    class_name: Option<&str>,
    language: Option<&str>,
) -> Vec<u8> {
    let mut out = Vec::new();
    let listed = program
        .types
        .iter()
        .position(|t| t.qualified_name == "baml.panics.HostContractViolation")
        .filter(|&i| program.fields(i as TypeId).len() == 3);
    let opt = |out: &mut Vec<u8>, s: Option<&str>, typed: bool| match (s, typed) {
        (Some(s), true) => {
            out.put_u8(1);
            let _ = out.put_blob(s.as_bytes());
        }
        (None, true) => out.put_u8(0),
        (Some(s), false) => {
            out.put_u8(dyn_tag::STRING);
            let _ = out.put_blob(s.as_bytes());
        }
        (None, false) => out.put_u8(dyn_tag::NULL),
    };
    if let Some(id) = listed {
        out.put_u8(dyn_tag::INSTANCE);
        out.put_u32(id as u32);
        let _ = out.put_blob(message.as_bytes());
        opt(&mut out, class_name, true);
        opt(&mut out, language, true);
    } else {
        out.put_u8(dyn_tag::UNLISTED_INSTANCE);
        let _ = out.put_blob(b"baml.panics.HostContractViolation");
        out.put_u32(3);
        let _ = out.put_blob(b"message");
        out.put_u8(dyn_tag::STRING);
        let _ = out.put_blob(message.as_bytes());
        let _ = out.put_blob(b"class_name");
        opt(&mut out, class_name, false);
        let _ = out.put_blob(b"language");
        opt(&mut out, language, false);
    }
    out
}

/// One encoding: the output, the containers on the current path (cycle
/// check) and the handles issued (released again if the encoding fails).
struct Enc<'o> {
    program: &'o Program,
    handles: &'o HandleTable,
    out: &'o mut Vec<u8>,
    path: Vec<usize>,
    added: Vec<u64>,
    /// A hold per host value written: the bytes hold back each token's
    /// dropped notice until they reach the host.
    holds: Vec<HostValueHold>,
}

fn nested() -> String {
    format!("value is nested deeper than {MAX_DEPTH} levels")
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

    /// Undoes the output and handles written after `(mark, handles)`.
    fn roll_back(&mut self, mark: usize, handles: usize) {
        self.out.truncate(mark);
        for h in self.added.drain(handles..) {
            self.handles.release(h);
        }
    }

    /// A `reflect.Type` value's description: the JSON form `describe`
    /// writes types in (a recursive alias by name), which a host sends back
    /// as it is and `baml_lib_instantiate` also reads.
    fn type_description(&self, v: Value) -> Result<String, String> {
        // SAFETY: header read of a live value.
        if unsafe { value_layout(v) } != Some(ObjectLayout::Type) {
            return Err(mismatch("type", v));
        }
        // SAFETY: a live type object; its type never changes.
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

    /// Tag 17 and the token (the typed and the self-describing form alike).
    fn put_host_value(&mut self, v: Value) -> Result<(), String> {
        let (token, hold) = host_value_hold(v)
            .ok_or("a host value without its token (not made by this library)")?;
        self.holds.push(hold);
        self.out.put_u8(dyn_tag::HOST_VALUE);
        self.out.put_u64(token);
        Ok(())
    }

    /// Enters a container: checks the depth and that the container is not
    /// already on the path (a cycle).
    fn enter(&mut self, v: Value, depth: usize) -> Result<(), String> {
        if depth >= MAX_DEPTH {
            return Err(nested());
        }
        let addr = value_as_raw_ptr(v) as usize;
        if self.path.contains(&addr) {
            return Err("value contains itself (a cycle); it cannot be copied".to_string());
        }
        self.path.push(addr);
        Ok(())
    }

    fn leave(&mut self) {
        self.path.pop();
    }

    /// If `v` is a runtime panic raised as a message string, writes it as an
    /// instance of its `baml.panics` class and returns true: tag 10 with the
    /// typed fields when the class is listed and the message carries every
    /// field, else tag 13 with the fields the message carries.
    fn runtime_panic(&mut self, v: Value) -> Result<bool, String> {
        let Some(s) = str_of(v) else {
            return Ok(false);
        };
        let Some((class, fields)) = runtime_panic(s) else {
            return Ok(false);
        };
        let listed = self
            .program
            .types
            .iter()
            .position(|t| t.qualified_name == class)
            .map(|i| i as TypeId);
        if let Some(id) = listed
            && let TypeKind::Class { fields: descs } = &self.program.type_def(id).kind
        {
            let mut bytes = Vec::new();
            let all = descs.iter().all(|d| {
                let Some((_, f)) = fields.iter().find(|(n, _)| *n == d.name) else {
                    return false;
                };
                match (f, &d.ty) {
                    (PanicField::Int(i), Ty::Int) => {
                        bytes.put_u64(*i as u64);
                        true
                    }
                    (PanicField::Str(s), Ty::String) => bytes.put_blob(s.as_bytes()).is_ok(),
                    _ => false,
                }
            });
            if all {
                self.out.put_u8(dyn_tag::INSTANCE);
                self.out.put_u32(id);
                self.out.extend_from_slice(&bytes);
                return Ok(true);
            }
        }
        self.out.put_u8(dyn_tag::UNLISTED_INSTANCE);
        self.out.put_blob(class.as_bytes())?;
        self.out.put_count(fields.len())?;
        for (name, value) in fields {
            self.out.put_blob(name.as_bytes())?;
            match value {
                PanicField::Str(s) => {
                    self.out.put_u8(dyn_tag::STRING);
                    self.out.put_blob(s.as_bytes())?;
                }
                PanicField::Int(i) => {
                    self.out.put_u8(dyn_tag::INT);
                    self.out.put_u64(i as u64);
                }
            }
        }
        Ok(true)
    }

    /// Writes the Bridge3 `Ref(ty)` typed form: immediates inline, handle-bearing
    /// types as `u64` handles, optionals with presence byte, unions with canonical
    /// member index + `Ref(member)`.
    fn ref_typed(&mut self, ty: &Ty, v: Value, depth: usize) -> Result<(), String> {
        if depth == DEEP_DEPTH && off_deep_stack() {
            return on_deep_stack(|| self.ref_typed(ty, v, depth));
        }
        match ty {
            Ty::Alias(_, body) => return self.ref_typed(body, v, depth),
            Ty::AliasRef(_) => return self.ref_dynamic(v, None),
            _ => {}
        }
        if depth >= MAX_DEPTH {
            return Err(nested());
        }
        let program = self.program;
        match ty {
            Ty::Int
            | Ty::Float
            | Ty::Bool
            | Ty::Null
            | Ty::Literal(_)
            | Ty::Enum(_)
            | Ty::EnumVariant(..)
            | Ty::HostValue
            | Ty::Type
            | Ty::Never => self.typed(ty, v, depth),
            Ty::Class(id) | Ty::Generic(id, _) if is_host_value_type(program, *id) => {
                self.put_host_value(v)
            }
            Ty::Opaque(id) if is_host_value_type(program, *id) => self.put_host_value(v),
            Ty::Class(id) | Ty::Generic(id, _) => {
                let args: &[Ty] = match ty {
                    Ty::Generic(_, a) => a,
                    _ => &[],
                };
                let def = program.type_def(*id);
                let Some(c) = class_of(v) else {
                    return Err(mismatch(&def.qualified_name, v));
                };
                if let RuntimeType::Class(want) = def.runtime
                    && c != want
                {
                    return Err(format!(
                        "expected a `{}`, found another class",
                        def.qualified_name
                    ));
                }
                if !args.is_empty() && !instance_type_args_match(program, v, args) {
                    return Err(format!(
                        "expected a `{}` with matching type arguments",
                        def.qualified_name
                    ));
                }
                self.put_handle(v, Origin::Typed(ty.clone()))
            }
            Ty::Opaque(id) => {
                let Some(c) = class_of(v) else {
                    return Err(mismatch("class instance", v));
                };
                if !matches!(program.type_def(*id).runtime, RuntimeType::Class(want) if c == want) {
                    return Err(mismatch(&program.type_def(*id).name, v));
                }
                self.put_handle(v, Origin::Object)
            }
            Ty::String => {
                if !matches!(
                    unsafe { value_layout(v) },
                    Some(
                        ObjectLayout::String
                            | ObjectLayout::SmallString
                            | ObjectLayout::StringSlice
                    )
                ) {
                    return Err(mismatch("string", v));
                }
                self.put_handle(v, Origin::Typed(Ty::String))
            }
            Ty::Bytes => {
                if unsafe { value_layout(v) } != Some(ObjectLayout::Bytes) {
                    return Err(mismatch("bytes", v));
                }
                self.put_handle(v, Origin::Typed(Ty::Bytes))
            }
            Ty::Bigint => {
                if unsafe { value_layout(v) } != Some(ObjectLayout::BigInt) {
                    return Err(mismatch("bigint", v));
                }
                self.put_handle(v, Origin::Typed(Ty::Bigint))
            }
            Ty::List(_) => {
                if unsafe { value_layout(v) } != Some(ObjectLayout::Array) {
                    return Err(mismatch("list", v));
                }
                self.put_handle(v, Origin::Typed(ty.clone()))
            }
            Ty::Map(..) => {
                if unsafe { value_layout(v) } != Some(ObjectLayout::Map) {
                    return Err(mismatch("map", v));
                }
                self.put_handle(v, Origin::Typed(ty.clone()))
            }
            Ty::Tuple(_) => {
                if unsafe { value_layout(v) } != Some(ObjectLayout::Tuple) {
                    return Err(mismatch("tuple", v));
                }
                self.put_handle(v, Origin::Typed(ty.clone()))
            }
            Ty::Function(_) => {
                if !is_callable(v) {
                    return Err(mismatch("function", v));
                }
                self.put_handle(v, Origin::Typed(ty.clone()))
            }
            Ty::Future(..) => {
                if unsafe { value_layout(v) } != Some(ObjectLayout::Future) {
                    return Err(mismatch("future", v));
                }
                self.put_handle(v, Origin::Typed(ty.clone()))
            }
            Ty::Optional(_) | Ty::Union(_) => {
                let (members, nullable) = flat_view(ty);
                if members.is_empty() {
                    return if v.is_null() {
                        Ok(())
                    } else {
                        Err(mismatch("null", v))
                    };
                }
                if nullable {
                    if v.is_null() {
                        self.out.put_u8(0);
                        return Ok(());
                    }
                    self.out.put_u8(1);
                }
                if let [only] = members {
                    return self.ref_typed(only, v, depth + 1);
                }
                self.ref_union_member(v, members, depth)
            }
            Ty::Unknown | Ty::Erased | Ty::Projection(..) | Ty::TypeParam(_) | Ty::Interface(_) => {
                self.ref_dynamic(v, None)
            }
            Ty::Alias(..) | Ty::AliasRef(_) => unreachable!("handled at top"),
        }
    }

    fn ref_union_member(&mut self, v: Value, members: &[Ty], depth: usize) -> Result<(), String> {
        let exact = exact_member(self.program, v, members);
        let order = exact
            .into_iter()
            .chain((0..members.len()).filter(move |&j| Some(j) != exact));
        let canonical = self.program.canonical_order(members);
        let mut why = None;
        for i in order {
            if !kind_fits(self.program, v, &members[i]) {
                continue;
            }
            let (mark, handles) = (self.out.len(), self.added.len());
            let number = canonical.iter().position(|&w| w == i).unwrap_or(i);
            self.out.put_u32(number as u32);
            match self.ref_typed(&members[i], v, depth + 1) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    self.roll_back(mark, handles);
                    why = Some(e);
                }
            }
        }
        Err(why.unwrap_or_else(|| {
            format!(
                "a {} matches no member of its union type",
                value_kind_name(v)
            )
        }))
    }

    /// Writes one self-describing ref value: immediates as standard `dyn_tag`s;
    /// any handle-bearing heap object as `dyn_tag::REF_HANDLE (19)` carrying
    /// `(u64 handle_id, u8 handle_kind, u32 type_id)`.
    fn ref_dynamic(&mut self, v: Value, declared: Option<&Ty>) -> Result<(), String> {
        if v.is_null() {
            self.out.put_u8(dyn_tag::NULL);
            return Ok(());
        }
        if let Some(b) = v.as_boolean() {
            self.out.put_u8(dyn_tag::BOOL);
            self.out.put_u8(u8::from(b));
            return Ok(());
        }
        if let Some(i) = v.as_int() {
            self.out.put_u8(dyn_tag::INT);
            self.out.put_u64(i as u64);
            return Ok(());
        }
        if let Some(f) = v.as_float() {
            self.out.put_u8(dyn_tag::FLOAT);
            self.out.put_u64(f.to_bits());
            return Ok(());
        }
        if host_value_token(v).is_some() {
            return self.put_host_value(v);
        }
        let layout = unsafe { value_layout(v) };
        match layout {
            Some(ObjectLayout::EnumVariant) => {
                let ev = value_as_raw_ptr(v).cast::<EnumVariantObject>();
                let (owner, idx, name) = unsafe { ((*ev).owner, (*ev).index, &*(*ev).name) };
                match self.program.enum_id(owner) {
                    Some(id) => {
                        self.out.put_u8(dyn_tag::ENUM);
                        self.out.put_u32(id);
                        self.out.put_u32(idx);
                        Ok(())
                    }
                    None => {
                        self.out.put_u8(dyn_tag::UNLISTED_ENUM);
                        self.out.put_blob(qualified_enum_name(owner).as_bytes())?;
                        self.out.put_blob(name.as_bytes())
                    }
                }
            }
            Some(ObjectLayout::Type) => {
                let desc = self.type_description(v)?;
                self.out.put_u8(dyn_tag::TYPE);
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
                self.out.put_u8(dyn_tag::REF_HANDLE);
                self.put_handle(v, origin)?;
                self.out.put_u8(kind);
                self.out.put_u32(type_id);
                Ok(())
            }
        }
    }

    /// `v` as a value of declared type `ty`, in the typed form.
    fn typed(&mut self, ty: &Ty, v: Value, depth: usize) -> Result<(), String> {
        if depth == DEEP_DEPTH && off_deep_stack() {
            return on_deep_stack(|| self.typed(ty, v, depth));
        }
        match ty {
            Ty::Alias(_, body) => return self.typed(body, v, depth),
            // `unknown` in `describe`: self-describing.
            Ty::AliasRef(_) => return self.dynamic(v, depth),
            _ => {}
        }
        if depth >= MAX_DEPTH {
            return Err(nested());
        }
        let program = self.program;
        match ty {
            Ty::Int => {
                let i = v.as_int().ok_or_else(|| mismatch("int", v))?;
                self.out.put_u64(i as u64);
            }
            Ty::Float => {
                #[allow(clippy::cast_precision_loss)]
                let f = v
                    .as_float()
                    .or_else(|| v.as_int().map(|i| i as f64))
                    .ok_or_else(|| mismatch("float", v))?;
                self.out.put_u64(f.to_bits());
            }
            Ty::Bool => {
                let b = v.as_boolean().ok_or_else(|| mismatch("bool", v))?;
                self.out.put_u8(u8::from(b));
            }
            Ty::Literal(Lit::Bigint(lit)) => {
                let (neg, mag) = bigint_of(v).ok_or_else(|| mismatch("bigint", v))?;
                let limbs = limbs_of(&mag);
                if !bigint_is_literal(lit, neg, &limbs) {
                    return Err(format!("expected the literal {lit}n"));
                }
                self.put_bigint(neg, &mag)?;
            }
            Ty::Null => {
                if !v.is_null() {
                    return Err(mismatch("null", v));
                }
            }
            Ty::Literal(Lit::Int(lit)) => {
                if v.as_int() != Some(*lit) {
                    return Err(format!("expected the literal {lit}"));
                }
            }
            Ty::Literal(Lit::Float(lit)) => {
                let target: f64 = lit
                    .parse()
                    .map_err(|_| format!("invalid float literal {lit}"))?;
                #[allow(clippy::cast_precision_loss)]
                let actual = v
                    .as_float()
                    .or_else(|| v.as_int().map(|i| i as f64))
                    .ok_or_else(|| format!("expected the literal {lit}"))?;
                #[allow(clippy::float_cmp)]
                if actual != target {
                    return Err(format!("expected the literal {lit}"));
                }
            }
            Ty::Literal(Lit::Bool(lit)) => {
                if v.as_boolean() != Some(*lit) {
                    return Err(format!("expected the literal {lit}"));
                }
            }
            Ty::Literal(Lit::String(lit)) => {
                if str_of(v) != Some(lit.as_ref()) {
                    return Err(format!("expected the literal {lit:?}"));
                }
            }
            Ty::String => {
                let s = str_of(v).ok_or_else(|| mismatch("string", v))?;
                self.out.put_blob(s.as_bytes())?;
            }
            Ty::Bytes => {
                let bytes = bytes_of(v).ok_or_else(|| mismatch("bytes", v))?;
                self.out.put_blob(&bytes)?;
            }
            Ty::Bigint => {
                let (neg, mag) = bigint_of(v).ok_or_else(|| mismatch("bigint", v))?;
                self.put_bigint(neg, &mag)?;
            }
            Ty::Class(id) | Ty::Generic(id, _) if is_host_value_type(program, *id) => {
                self.put_host_value(v)?;
            }
            Ty::Opaque(id) if is_host_value_type(program, *id) => self.put_host_value(v)?,
            Ty::HostValue => self.put_host_value(v)?,
            Ty::Class(id) | Ty::Generic(id, _) => {
                let args: &[Ty] = match ty {
                    Ty::Generic(_, a) => a,
                    _ => &[],
                };
                if class_of(v).is_none() {
                    return Err(mismatch("class instance", v));
                }
                self.instance_fields(*id, args, v, depth)?;
            }
            Ty::Opaque(id) => {
                let Some(c) = class_of(v) else {
                    return Err(mismatch("class instance", v));
                };
                if !matches!(program.type_def(*id).runtime, RuntimeType::Class(want) if c == want) {
                    return Err(mismatch(&program.type_def(*id).name, v));
                }
                self.put_handle(v, Origin::Object)?;
            }
            Ty::Enum(id) => {
                if enum_owner(v).is_none_or(|o| program.enum_id(o) != Some(*id)) {
                    return Err(mismatch(&program.type_def(*id).name, v));
                }
                let disc = Worker::enum_variant(v).ok_or_else(|| mismatch("enum value", v))?;
                self.out.put_u32(disc);
            }
            Ty::EnumVariant(id, want) => {
                if enum_owner(v).is_none_or(|o| program.enum_id(o) != Some(*id)) {
                    return Err(mismatch(&program.type_def(*id).name, v));
                }
                let disc = Worker::enum_variant(v).ok_or_else(|| mismatch("enum value", v))?;
                if disc != *want {
                    return Err(mismatch(&program.type_def(*id).name, v));
                }
                self.out.put_u32(disc);
            }
            Ty::Optional(_) | Ty::Union(_) => {
                let (members, nullable) = flat_view(ty);
                if members.is_empty() {
                    return if v.is_null() {
                        Ok(())
                    } else {
                        Err(mismatch("null", v))
                    };
                }
                if nullable {
                    if v.is_null() {
                        self.out.put_u8(0);
                        return Ok(());
                    }
                    self.out.put_u8(1);
                }
                if let [only] = members {
                    return self.typed(only, v, depth + 1);
                }
                self.union_member(v, members, depth)?;
            }
            Ty::List(elem) => {
                // SAFETY: header read of a live value.
                if unsafe { value_layout(v) } != Some(ObjectLayout::Array) {
                    return Err(mismatch("list", v));
                }
                self.enter(v, depth)?;
                let r = self.list(v, Elem::Typed(elem), depth);
                self.leave();
                r?;
            }
            Ty::Map(k, val) => {
                // SAFETY: header read of a live value.
                if unsafe { value_layout(v) } != Some(ObjectLayout::Map) {
                    return Err(mismatch("map", v));
                }
                self.enter(v, depth)?;
                let r = self.map(v, (Elem::Typed(k), Elem::Typed(val)), depth);
                self.leave();
                r?;
            }
            Ty::Tuple(items) => {
                // SAFETY: header read of a live value.
                if unsafe { value_layout(v) } != Some(ObjectLayout::Tuple) {
                    return Err(mismatch("tuple", v));
                }
                self.enter(v, depth)?;
                let r = self.tuple(v, Items::Typed(items), depth);
                self.leave();
                r?;
            }
            Ty::Unknown | Ty::Erased | Ty::Projection(..) | Ty::TypeParam(_) | Ty::Interface(_) => {
                self.dynamic(v, depth)?;
            }
            // A typed position: the handle is issued under its declared
            // type, at any depth (a field, an element, a member), so it can
            // be called (a function value of an exact type) and passed back
            // where that type is declared.
            Ty::Function(_) => {
                if !is_callable(v) {
                    return Err(mismatch("function", v));
                }
                self.put_handle(v, Origin::Typed(ty.clone()))?;
            }
            Ty::Future(..) => {
                // SAFETY: header read of a live value.
                if unsafe { value_layout(v) } != Some(ObjectLayout::Future) {
                    return Err(mismatch("future", v));
                }
                self.put_handle(v, Origin::Typed(ty.clone()))?;
            }
            // By description: the JSON form `describe` writes types in.
            Ty::Type => {
                let desc = self.type_description(v)?;
                self.out.put_blob(desc.as_bytes())?;
            }
            Ty::Never => return Err("a value of type `never` cannot exist".to_string()),
            Ty::Alias(..) | Ty::AliasRef(_) => unreachable!("handled at the top of `typed`"),
        }
        Ok(())
    }

    /// Writes the flat member index of `v` among `members` (two or more),
    /// then `v` in that member's typed form. The member that is exactly the
    /// value's run-time type goes first, then the first member that takes
    /// it. Nothing is left written when no member takes it.
    fn union_member(&mut self, v: Value, members: &[Ty], depth: usize) -> Result<(), String> {
        let exact = exact_member(self.program, v, members);
        let order = exact
            .into_iter()
            .chain((0..members.len()).filter(move |&j| Some(j) != exact));
        // The member is chosen in the order written; its number is its
        // canonical position.
        let canonical = self.program.canonical_order(members);
        let mut why = None;
        for i in order {
            if !kind_fits(self.program, v, &members[i]) {
                continue;
            }
            let (mark, handles) = (self.out.len(), self.added.len());
            let number = canonical.iter().position(|&w| w == i).unwrap_or(i);
            self.out.put_u32(number as u32);
            match self.typed(&members[i], v, depth + 1) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    self.roll_back(mark, handles);
                    why = Some(e);
                }
            }
        }
        Err(why.unwrap_or_else(|| {
            format!(
                "a {} matches no member of its union type",
                value_kind_name(v)
            )
        }))
    }

    /// `v` self-describing at a position whose declared type is `ty`: where
    /// that type is a union with two or more flat members, in the member
    /// form (tag 16, the run-time member's index, its typed form); at list
    /// items, tuple items and map keys and values, guided by the declared
    /// element types; anywhere else (and a value no member takes) as
    /// [`Self::dynamic`] writes it.
    fn dynamic_as(&mut self, v: Value, ty: &Ty, depth: usize) -> Result<(), String> {
        if depth == DEEP_DEPTH && off_deep_stack() {
            return on_deep_stack(|| self.dynamic_as(v, ty, depth));
        }
        match ty {
            Ty::Alias(_, body) => return self.dynamic_as(v, body, depth),
            Ty::AliasRef(_) => return self.dynamic(v, depth),
            _ => {}
        }
        if depth >= MAX_DEPTH {
            return Err(nested());
        }
        // SAFETY: header read of a live value.
        let layout = unsafe { value_layout(v) };
        match ty {
            Ty::Optional(_) | Ty::Union(_) if !v.is_null() => {
                let (members, _) = flat_view(ty);
                match members {
                    [only] => self.dynamic_as(v, only, depth),
                    ms @ [_, _, ..] => {
                        let (mark, handles) = (self.out.len(), self.added.len());
                        self.out.put_u8(dyn_tag::MEMBER);
                        if self.union_member(v, ms, depth).is_ok() {
                            return Ok(());
                        }
                        // No member takes it (an error the throws type does
                        // not name, raised by the runtime): as it is.
                        self.roll_back(mark, handles);
                        self.dynamic(v, depth)
                    }
                    [] => self.dynamic(v, depth),
                }
            }
            Ty::List(elem) if layout == Some(ObjectLayout::Array) => {
                self.out.put_u8(dyn_tag::LIST);
                self.enter(v, depth)?;
                let r = self.list(v, Elem::As(elem), depth);
                self.leave();
                r
            }
            Ty::Map(k, val) if layout == Some(ObjectLayout::Map) => {
                self.out.put_u8(dyn_tag::MAP);
                self.enter(v, depth)?;
                let r = self.map(v, (Elem::As(k), Elem::As(val)), depth);
                self.leave();
                r
            }
            Ty::Tuple(items) if layout == Some(ObjectLayout::Tuple) => {
                self.out.put_u8(dyn_tag::TUPLE);
                self.enter(v, depth)?;
                let r = self.tuple(v, Items::As(items), depth);
                self.leave();
                r
            }
            // A function type or a future is declared here (a host call's
            // argument, a host function's or a function value's result): the
            // handle is issued under it, as in the typed form, so the host
            // can call it and pass it back. Under `unknown` it stays untyped.
            Ty::Function(_) if is_callable(v) => {
                self.out.put_u8(dyn_tag::HANDLE);
                self.put_handle(v, Origin::Typed(ty.clone()))?;
                self.out.put_u8(handle_kind::FUNCTION);
                Ok(())
            }
            Ty::Future(..) if layout == Some(ObjectLayout::Future) => {
                self.out.put_u8(dyn_tag::HANDLE);
                self.put_handle(v, Origin::Typed(ty.clone()))?;
                self.out.put_u8(handle_kind::FUTURE);
                Ok(())
            }
            _ => self.dynamic(v, depth),
        }
    }

    /// `v` in the self-describing form.
    fn dynamic(&mut self, v: Value, depth: usize) -> Result<(), String> {
        if depth == DEEP_DEPTH && off_deep_stack() {
            return on_deep_stack(|| self.dynamic(v, depth));
        }
        if depth >= MAX_DEPTH {
            return Err(nested());
        }
        if v.is_null() {
            self.out.put_u8(dyn_tag::NULL);
            return Ok(());
        }
        if let Some(b) = v.as_boolean() {
            self.out.put_u8(dyn_tag::BOOL);
            self.out.put_u8(u8::from(b));
            return Ok(());
        }
        if let Some(i) = v.as_int() {
            self.out.put_u8(dyn_tag::INT);
            self.out.put_u64(i as u64);
            return Ok(());
        }
        if let Some(f) = v.as_float() {
            self.out.put_u8(dyn_tag::FLOAT);
            self.out.put_u64(f.to_bits());
            return Ok(());
        }
        // SAFETY: header read of a live value.
        let layout = unsafe { value_layout(v) };
        match layout {
            Some(ObjectLayout::String | ObjectLayout::SmallString | ObjectLayout::StringSlice) => {
                self.out.put_u8(dyn_tag::STRING);
                let s = str_of(v).ok_or("unreadable string")?;
                self.out.put_blob(s.as_bytes())
            }
            Some(ObjectLayout::Bytes) => {
                self.out.put_u8(dyn_tag::BYTES);
                let bytes = bytes_of(v).ok_or("unreadable bytes")?;
                self.out.put_blob(&bytes)
            }
            Some(ObjectLayout::BigInt) => {
                self.out.put_u8(dyn_tag::BIGINT);
                let (neg, mag) = bigint_of(v).ok_or("unreadable bigint")?;
                self.put_bigint(neg, &mag)
            }
            Some(ObjectLayout::Array) => {
                self.out.put_u8(dyn_tag::LIST);
                self.enter(v, depth)?;
                let r = self.list(v, Elem::Dyn, depth);
                self.leave();
                r
            }
            Some(ObjectLayout::Map) => {
                self.out.put_u8(dyn_tag::MAP);
                self.enter(v, depth)?;
                let r = self.map(v, (Elem::Dyn, Elem::Dyn), depth);
                self.leave();
                r
            }
            Some(ObjectLayout::Tuple) => {
                self.out.put_u8(dyn_tag::TUPLE);
                self.enter(v, depth)?;
                let r = self.tuple(v, Items::Dyn, depth);
                self.leave();
                r
            }
            Some(ObjectLayout::Instance | ObjectLayout::RustInstance) => {
                let class = class_of(v).ok_or("an instance without a class")?;
                if host_value_token(v).is_some() {
                    return self.put_host_value(v);
                }
                match self.program.class_id(class) {
                    Some(id) if is_host_value_type(self.program, id) => self.put_host_value(v),
                    Some(id) => match self.program.type_def(id).kind {
                        TypeKind::Class { .. } => {
                            self.out.put_u8(dyn_tag::INSTANCE);
                            self.out.put_u32(id);
                            // Fields typed by a class parameter stay
                            // self-describing: `describe` says `erased`
                            // there, and a host has no type arguments.
                            self.instance_fields(id, &[], v, depth)
                        }
                        _ => {
                            // A listed opaque class: tag 10, the type id, the handle.
                            self.out.put_u8(dyn_tag::INSTANCE);
                            self.out.put_u32(id);
                            self.put_handle(v, Origin::Object)
                        }
                    },
                    None => self.unlisted_instance(v, class, depth),
                }
            }
            Some(ObjectLayout::EnumVariant) => {
                let ev = value_as_raw_ptr(v).cast::<EnumVariantObject>();
                // SAFETY: enum variants are static objects.
                let (owner, idx, name) = unsafe { ((*ev).owner, (*ev).index, &*(*ev).name) };
                match self.program.enum_id(owner) {
                    Some(id) => {
                        self.out.put_u8(dyn_tag::ENUM);
                        self.out.put_u32(id);
                        self.out.put_u32(idx);
                        Ok(())
                    }
                    None => {
                        self.out.put_u8(dyn_tag::UNLISTED_ENUM);
                        self.out.put_blob(qualified_enum_name(owner).as_bytes())?;
                        self.out.put_blob(name.as_bytes())
                    }
                }
            }
            Some(
                ObjectLayout::Closure
                | ObjectLayout::BoundMethod
                | ObjectLayout::RawFunction
                | ObjectLayout::RealizedFunction
                | ObjectLayout::HostClosure,
            ) => {
                self.out.put_u8(dyn_tag::HANDLE);
                self.put_handle(v, Origin::Untyped)?;
                self.out.put_u8(handle_kind::FUNCTION);
                Ok(())
            }
            Some(ObjectLayout::Future) => {
                self.out.put_u8(dyn_tag::HANDLE);
                self.put_handle(v, Origin::Untyped)?;
                self.out.put_u8(handle_kind::FUTURE);
                Ok(())
            }
            Some(ObjectLayout::Type) => {
                let desc = self.type_description(v)?;
                self.out.put_u8(dyn_tag::TYPE);
                self.out.put_blob(desc.as_bytes())
            }
            _ => Err(format!(
                "a value of kind `{}` cannot cross the boundary",
                value_kind_name(v)
            )),
        }
    }

    /// The typed fields of an instance of listed class `id`, in declaration
    /// order (a handle for an opaque class, tag 17 for a host value).
    fn instance_fields(
        &mut self,
        id: TypeId,
        args: &[Ty],
        v: Value,
        depth: usize,
    ) -> Result<(), String> {
        let program = self.program;
        let def = program.type_def(id);
        if let (Some(c), RuntimeType::Class(want)) = (class_of(v), def.runtime)
            && c != want
        {
            return Err(format!(
                "expected a `{}`, found another class",
                def.qualified_name
            ));
        }
        if !args.is_empty() && !instance_type_args_match(program, v, args) {
            return Err(format!(
                "expected a `{}` with matching type arguments",
                def.qualified_name
            ));
        }
        match &def.kind {
            TypeKind::Opaque => self.put_handle(v, Origin::Object),
            TypeKind::HostValue => self.put_host_value(v),
            TypeKind::Class { fields } => {
                self.enter(v, depth)?;
                for (i, f) in fields.iter().enumerate() {
                    let fv = Worker::instance_field(v, i).unwrap_or(Value::NULL);
                    let fty = substitute(&f.ty, args);
                    if let Err(e) = self.typed(&fty, fv, depth + 1) {
                        self.leave();
                        return Err(format!("field `{}`: {e}", f.name));
                    }
                }
                self.leave();
                Ok(())
            }
            _ => Err(format!("`{}` is not a class", def.qualified_name)),
        }
    }

    /// Tag 13: class name, field count, then named self-describing fields
    /// (plain at any depth: a host has no field types for a class `describe`
    /// does not list). An opaque or Rust-backed class crosses as a handle.
    fn unlisted_instance(
        &mut self,
        v: Value,
        class: ThinPtr<ClassObject>,
        depth: usize,
    ) -> Result<(), String> {
        // SAFETY: a static class object.
        let c = unsafe { class.as_ref() };
        // Only a Rust-backed class crosses as a handle (a field's name
        // means nothing to the bridge, a leading underscore included).
        let opaque = c.kind().contains(ClassKind::RUST);
        // SAFETY: header read.
        if opaque || unsafe { value_layout(v) } == Some(ObjectLayout::RustInstance) {
            self.out.put_u8(dyn_tag::HANDLE);
            self.put_handle(v, Origin::Object)?;
            self.out.put_u8(handle_kind::OBJECT);
            return Ok(());
        }
        self.out.put_u8(dyn_tag::UNLISTED_INSTANCE);
        self.out.put_blob(qualified_class_name(class).as_bytes())?;
        let fields = c.fields();
        self.out.put_count(fields.len())?;
        self.enter(v, depth)?;
        for (i, f) in fields.iter().enumerate() {
            if let Err(e) = self.out.put_blob(f.name.as_bytes()) {
                self.leave();
                return Err(e);
            }
            let fv = Worker::instance_field(v, i).unwrap_or(Value::NULL);
            if let Err(e) = self.dynamic(fv, depth + 1) {
                self.leave();
                return Err(format!("field `{}`: {e}", &*f.name));
            }
        }
        self.leave();
        Ok(())
    }

    fn put_bigint(&mut self, neg: bool, mag: &[u8]) -> Result<(), String> {
        self.out.put_u8(u8::from(neg && !mag.is_empty()));
        self.out.put_blob(mag)
    }

    fn list(&mut self, v: Value, elem: Elem<'_>, depth: usize) -> Result<(), String> {
        if let Elem::Typed(t @ (Ty::Int | Ty::Float | Ty::Bool)) = elem {
            return self.scalar_list(v, t, depth);
        }
        let n = Worker::list_len(v).unwrap_or(0);
        let mut items = Vec::with_capacity(n);
        // SAFETY: callback only pushes `Value`s into a Rust `Vec` without touching
        // the BAML heap or triggering a GC safepoint.
        let _ = unsafe {
            Worker::for_each_list_item::<std::convert::Infallible>(v, |_, x| {
                items.push(x);
                Ok(())
            })
        };
        self.out.put_count(items.len())?;
        for (i, x) in items.into_iter().enumerate() {
            self.elem(x, elem, depth + 1)
                .map_err(|e| format!("[{i}]: {e}"))?;
        }
        Ok(())
    }

    /// A list of `int`, `float` or `bool` in the typed form, snapshotting the
    /// backing storage once and writing each element directly without per-item
    /// layout checks or recursive dispatch.
    fn scalar_list(&mut self, list: Value, elem_ty: &Ty, depth: usize) -> Result<(), String> {
        let len = Worker::list_len(list).unwrap_or(0);
        if len > 0 && depth + 1 >= MAX_DEPTH {
            return Err(format!("[0]: {}", nested()));
        }
        let at = self.out.len();
        self.out.put_count(len)?;
        self.out
            .reserve(len * if matches!(elem_ty, Ty::Bool) { 1 } else { 8 });
        // SAFETY: callback only reads scalar `Value` payloads and writes into the
        // Rust wire buffer without touching the BAML heap or triggering GC.
        let written = match unsafe {
            Worker::for_each_list_item(list, |i, item| {
                // Re-check depth on the first actually-observed item in case a
                // concurrent task appended to an initially empty list at depth MAX_DEPTH - 1.
                if i == 0 && depth + 1 >= MAX_DEPTH {
                    return Err(format!("[0]: {}", nested()));
                }
                match elem_ty {
                    Ty::Int => {
                        let int = item
                            .as_int()
                            .ok_or_else(|| format!("[{i}]: {}", mismatch("int", item)))?;
                        self.out.put_u64(int as u64);
                        Ok(())
                    }
                    Ty::Float => {
                        #[allow(clippy::cast_precision_loss)]
                        let float = item
                            .as_float()
                            .or_else(|| item.as_int().map(|int| int as f64))
                            .ok_or_else(|| format!("[{i}]: {}", mismatch("float", item)))?;
                        self.out.put_u64(float.to_bits());
                        Ok(())
                    }
                    _ => {
                        let flag = item
                            .as_boolean()
                            .ok_or_else(|| format!("[{i}]: {}", mismatch("bool", item)))?;
                        self.out.put_u8(u8::from(flag));
                        Ok(())
                    }
                }
            })
        } {
            Some(Ok(n)) => n,
            Some(Err(e)) => return Err(e),
            None => 0,
        };
        if written != len {
            // Fits: `written < len`, and `len` fitted.
            #[allow(clippy::cast_possible_truncation)]
            let count = (written as u32).to_le_bytes();
            self.out[at..at + 4].copy_from_slice(&count);
        }
        Ok(())
    }

    fn map(
        &mut self,
        v: Value,
        (kt, vt): (Elem<'_>, Elem<'_>),
        depth: usize,
    ) -> Result<(), String> {
        let entries = snapshot_map(v);
        self.out.put_count(entries.len())?;
        for (k, val) in entries {
            self.elem(k, kt, depth + 1)?;
            self.elem(val, vt, depth + 1)?;
        }
        Ok(())
    }

    fn tuple(&mut self, v: Value, items: Items<'_>, depth: usize) -> Result<(), String> {
        let len = Worker::tuple_len(v).unwrap_or(0);
        match items {
            Items::Typed(types) => {
                if types.len() != len {
                    return Err(format!(
                        "tuple has {len} items, its type has {}",
                        types.len()
                    ));
                }
                for (i, t) in types.iter().enumerate() {
                    let item = Worker::tuple_get(v, i).unwrap_or(Value::NULL);
                    self.typed(t, item, depth + 1)?;
                }
            }
            Items::Dyn | Items::As(_) => {
                self.out.put_count(len)?;
                for i in 0..len {
                    let elem = match items {
                        Items::As(types) => Elem::As(types.get(i).unwrap_or(&Ty::Unknown)),
                        _ => Elem::Dyn,
                    };
                    let item = Worker::tuple_get(v, i).unwrap_or(Value::NULL);
                    self.elem(item, elem, depth + 1)?;
                }
            }
        }
        Ok(())
    }

    fn elem(&mut self, x: Value, elem: Elem<'_>, depth: usize) -> Result<(), String> {
        match elem {
            Elem::Typed(t) => self.typed(t, x, depth),
            Elem::Dyn => self.dynamic(x, depth),
            Elem::As(t) => self.dynamic_as(x, t, depth),
        }
    }
}

/// How the elements of a container are written.
#[derive(Clone, Copy)]
enum Elem<'t> {
    /// The typed form of this type.
    Typed(&'t Ty),
    /// Self-describing.
    Dyn,
    /// Self-describing, guided by this declared type (see `dynamic_as`).
    As(&'t Ty),
}

/// How the items of a tuple are written.
#[derive(Clone, Copy)]
enum Items<'t> {
    Typed(&'t [Ty]),
    Dyn,
    As(&'t [Ty]),
}

/// The string a value holds, if it is one.
fn str_of(v: Value) -> Option<&'static str> {
    // SAFETY: header read of a live value; encoding never allocates so the slice stays valid.
    unsafe { bex2_runtime::ops::read_string_bytes(v) }.and_then(|b| std::str::from_utf8(b).ok())
}

/// Copies the bytes of a `uint8array` (`BytesObject`).
fn bytes_of(v: Value) -> Option<Vec<u8>> {
    use std::sync::atomic::Ordering;
    let slice = unsafe { bex2_runtime::ops::read_bytes_slice(v) }?;
    Some(slice.iter().map(|b| b.load(Ordering::Relaxed)).collect())
}

/// Takes a consistent seqlock snapshot of a `MapObject`'s entries without allocating on the BAML heap.
fn snapshot_map(v: Value) -> Vec<(Value, Value)> {
    if unsafe { value_layout(v) } != Some(ObjectLayout::Map) {
        return Vec::new();
    }
    let map = value_as_raw_ptr(v).cast::<MapObject>();
    let mut raw = Vec::new();
    let mut spins: u32 = 0;
    while !unsafe { MapObject::try_snapshot(map, &mut raw) } {
        spins = spins.wrapping_add(1);
        if spins < 16 {
            std::hint::spin_loop();
        } else {
            std::thread::yield_now();
            spins = 0;
        }
    }
    raw.into_iter().map(|(k, val, _)| (k, val)).collect()
}

/// `(negative, shortest little-endian magnitude bytes)` of a bigint (or an int).
fn bigint_of(v: Value) -> Option<(bool, Vec<u8>)> {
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

/// Magnitude bytes as `u64` limbs.
fn limbs_of(mag: &[u8]) -> Vec<u64> {
    mag.chunks(8)
        .map(|c| {
            let mut a = [0u8; 8];
            a[..c.len()].copy_from_slice(c);
            u64::from_le_bytes(a)
        })
        .collect()
}

fn is_callable(v: Value) -> bool {
    // SAFETY: header read of a live value.
    matches!(
        unsafe { value_layout(v) },
        Some(
            ObjectLayout::Closure
                | ObjectLayout::BoundMethod
                | ObjectLayout::RawFunction
                | ObjectLayout::RealizedFunction
                | ObjectLayout::HostClosure
        )
    )
}

/// The class of an instance value (plain or Rust-backed), if it is one.
pub fn class_of(v: Value) -> Option<ThinPtr<ClassObject>> {
    // SAFETY: header read of a live value; an instance's class pointer is
    // immutable.
    let layout = unsafe { value_layout(v) };
    let nn = std::ptr::NonNull::new(value_as_raw_ptr(v).cast::<()>())?;
    match layout {
        Some(ObjectLayout::Instance) => {
            // SAFETY: a live instance.
            let p = unsafe { ThinPtr::<InstanceObject>::from_addr(nn) };
            Some(*unsafe { p.as_ref() }.class())
        }
        Some(ObjectLayout::RustInstance) => {
            // SAFETY: a live Rust instance.
            let p = unsafe { ThinPtr::<RustInstanceObject>::from_addr(nn) };
            Some(*unsafe { p.as_ref() }.class())
        }
        _ => None,
    }
}

/// The class of a (plain) instance value, if it is one.
pub fn instance_class(v: Value) -> Option<ThinPtr<ClassObject>> {
    class_of(v)
}

fn package_prefix(pkg: Option<&ThinPtr<PackageObject>>) -> &'static str {
    match pkg {
        // SAFETY: a static package object.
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
/// program's own (the names tags 13 and 14 carry).
pub fn qualified_class_name(class: ThinPtr<ClassObject>) -> String {
    // SAFETY: a static class object.
    let c = unsafe { class.as_ref() };
    join_name(
        package_prefix(c.package().as_ref()),
        c.namespace_path().as_deref(),
        c.name(),
    )
}

fn qualified_enum_name(en: ThinPtr<EnumObject>) -> String {
    // SAFETY: a static enum object.
    let e = unsafe { en.as_ref() };
    join_name(
        package_prefix(e.package().as_ref()),
        e.namespace_path().as_deref(),
        e.name(),
    )
}

/// Whether `v`'s run-time kind can be a value of member `m` (a cheap
/// filter before trying to write it; the typed write checks the rest).
fn kind_fits(program: &Program, v: Value, m: &Ty) -> bool {
    // SAFETY: header read of a live value.
    let layout = unsafe { value_layout(v) };
    match m {
        Ty::Alias(_, body) => kind_fits(program, v, body),
        Ty::AliasRef(_) => true,
        Ty::Null => v.is_null(),
        Ty::Int => v.as_int().is_some(),
        Ty::Float => v.as_float().is_some(),
        Ty::Bool => v.as_boolean().is_some(),
        Ty::Literal(Lit::Int(i)) => v.as_int() == Some(*i),
        Ty::Literal(Lit::Bool(b)) => v.as_boolean() == Some(*b),
        Ty::Literal(Lit::Float(f)) => v
            .as_float()
            .zip(f.parse::<f64>().ok())
            .is_some_and(|(a, b)| a.to_bits() == b.to_bits()),
        Ty::Literal(Lit::String(s)) => str_of(v) == Some(&**s),
        Ty::Literal(Lit::Bigint(_)) | Ty::Bigint => layout == Some(ObjectLayout::BigInt),
        Ty::String => str_of(v).is_some(),
        Ty::Bytes => layout == Some(ObjectLayout::Bytes),
        Ty::List(_) => layout == Some(ObjectLayout::Array),
        Ty::Map(..) => layout == Some(ObjectLayout::Map),
        Ty::Tuple(ts) => {
            layout == Some(ObjectLayout::Tuple) && Worker::tuple_len(v) == Some(ts.len())
        }
        Ty::Class(id) | Ty::Generic(id, _) | Ty::Opaque(id) => {
            if is_host_value_type(program, *id) {
                return host_value_token(v).is_some();
            }
            match (class_of(v), program.type_def(*id).runtime) {
                (Some(c), RuntimeType::Class(want)) => c == want,
                _ => false,
            }
        }
        Ty::HostValue => host_value_token(v).is_some(),
        Ty::Enum(id) => enum_owner(v).is_some_and(|o| program.enum_id(o) == Some(*id)),
        Ty::EnumVariant(id, i) => {
            enum_owner(v).is_some_and(|o| program.enum_id(o) == Some(*id))
                && Worker::enum_variant(v) == Some(*i)
        }
        Ty::Function(_) => is_callable(v),
        Ty::Future(..) => layout == Some(ObjectLayout::Future),
        Ty::Unknown | Ty::Erased | Ty::Projection(..) | Ty::TypeParam(_) | Ty::Interface(_) => true,
        Ty::Optional(_) | Ty::Union(_) => true,
        Ty::Type => layout == Some(ObjectLayout::Type),
        Ty::Never => false,
    }
}

fn enum_owner(v: Value) -> Option<ThinPtr<EnumObject>> {
    // SAFETY: header read of a live value; enum variants are static.
    if unsafe { value_layout(v) } != Some(ObjectLayout::EnumVariant) {
        return None;
    }
    Some(unsafe { (*value_as_raw_ptr(v).cast::<EnumVariantObject>()).owner })
}

/// The index of the union member that is exactly `v`'s run-time type: for a
/// list, the member `T[]` whose element type is the list's own; for a map,
/// the member `map<K, V>` with the map's key and value types; for an
/// instance or enum value, the member naming its class or enum. `None` for
/// any other value (scalars carry no type beyond their kind).
fn exact_member(program: &Program, v: Value, members: &[Ty]) -> Option<usize> {
    // SAFETY: header read of a live value.
    match unsafe { value_layout(v) } {
        Some(ObjectLayout::Array) => {
            let arr = value_as_raw_ptr(v).cast::<ArrayObject>();
            // SAFETY: a live array; its element type never changes.
            let elem = unsafe { &(*arr).ty.as_ref().ty };
            if matches!(elem, RealizedTy::Unknown) {
                return None;
            }
            members
                .iter()
                .position(|m| matches!(m, Ty::List(e) if realized_is(program, elem, e, 0)))
        }
        Some(ObjectLayout::Map) => {
            let map = value_as_raw_ptr(v).cast::<MapObject>();
            // SAFETY: a live map; its key and value types never change.
            let (k, val) = unsafe { (&(*map).key_ty.as_ref().ty, &(*map).value_ty.as_ref().ty) };
            if matches!(k, RealizedTy::Unknown) && matches!(val, RealizedTy::Unknown) {
                return None;
            }
            members.iter().position(|m| {
                matches!(m, Ty::Map(mk, mv)
                    if realized_is(program, k, mk, 0) && realized_is(program, val, mv, 0))
            })
        }
        Some(ObjectLayout::Instance | ObjectLayout::RustInstance) => {
            let class = class_of(v)?;
            members.iter().position(|m| match m {
                Ty::Class(id) | Ty::Opaque(id) => {
                    matches!(program.type_def(*id).runtime, RuntimeType::Class(c) if c == class)
                }
                Ty::Generic(id, args) => {
                    matches!(program.type_def(*id).runtime, RuntimeType::Class(c) if c == class)
                        && instance_type_args_match(program, v, args)
                }
                _ => false,
            })
        }
        Some(ObjectLayout::EnumVariant) => {
            let owner = enum_owner(v)?;
            let id = program.enum_id(owner)?;
            members
                .iter()
                .position(|m| matches!(m, Ty::Enum(e) if *e == id))
        }
        Some(ObjectLayout::Type) => members.iter().position(|m| matches!(m, Ty::Type)),
        _ => None,
    }
}

fn head_is(program: &Program, head: &TypeHead, id: TypeId) -> bool {
    let addr = head.declaration().addr().as_ptr() as usize;
    match program.type_def(id).runtime {
        RuntimeType::Class(c) => c.addr().as_ptr() as usize == addr,
        RuntimeType::Enum(e) => e.addr().as_ptr() as usize == addr,
        RuntimeType::Interface(_) | RuntimeType::None => false,
    }
}

/// Whether an instance's runtime type-argument slots are compatible with `expected`.
///
/// If a runtime type argument cannot be represented by [`ty_of_realized`] (e.g.
/// a function, interface, future, or unlisted class), it is treated as
/// compatible (`true`) rather than falsely rejecting valid generic instances.
fn instance_type_args_match(program: &Program, v: Value, expected: &[Ty]) -> bool {
    for (i, want) in expected.iter().enumerate() {
        let Some(ta) = Worker::instance_type_arg(v, i) else {
            return false;
        };
        if unsafe { value_layout(ta) } != Some(ObjectLayout::Type) {
            return false;
        }
        // SAFETY: `ta` is a live `TypeObject` whose `ty` is immutable.
        let actual = unsafe { &(*value_as_raw_ptr(ta).cast::<TypeObject>()).ty };
        let Some(actual_ty) = ty_of_realized(program, actual, 0) else {
            continue;
        };
        if !ty_matches(&actual_ty, want, 0) {
            return false;
        }
    }
    true
}

/// Structural compatibility between a runtime type converted via [`ty_of_realized`]
/// and a declared [`Ty`] (unwrapping aliases, accepting erased recursive
/// self-references [`Ty::AliasRef`], and matching flattened unions
/// order-independently).
fn ty_matches(actual: &Ty, want: &Ty, depth: usize) -> bool {
    if depth > 64 {
        return false;
    }
    match (actual, want) {
        (_, Ty::Alias(_, body)) => ty_matches(actual, body, depth + 1),
        (Ty::Alias(_, body), _) => ty_matches(body, want, depth + 1),
        // Recursive alias self-references erase to `Unknown` in `RealizedTy`,
        // and type parameters / projections are statically erased.
        (_, Ty::AliasRef(_) | Ty::Erased | Ty::TypeParam(_) | Ty::Projection(..))
        | (Ty::AliasRef(_), _) => true,
        (Ty::List(a), Ty::List(b)) => ty_matches(a, b, depth + 1),
        (Ty::Map(ak, av), Ty::Map(bk, bv)) => {
            ty_matches(ak, bk, depth + 1) && ty_matches(av, bv, depth + 1)
        }
        (Ty::Tuple(a), Ty::Tuple(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| ty_matches(x, y, depth + 1))
        }
        (Ty::Generic(id1, a), Ty::Generic(id2, b)) => {
            id1 == id2
                && a.len() == b.len()
                && a.iter().zip(b).all(|(x, y)| ty_matches(x, y, depth + 1))
        }
        (Ty::Optional(_) | Ty::Union(_), Ty::Optional(_) | Ty::Union(_)) => {
            let (am, an) = flat_view(actual);
            let (wm, wn) = flat_view(want);
            if an != wn || am.len() != wm.len() {
                return false;
            }
            let mut used = vec![false; am.len()];
            for w in wm {
                let Some(pos) = am
                    .iter()
                    .enumerate()
                    .position(|(idx, a)| !used[idx] && ty_matches(a, w, depth + 1))
                else {
                    return false;
                };
                used[pos] = true;
            }
            true
        }
        _ => actual == want,
    }
}

/// Whether run-time type `r` is the declared type `t`.
fn realized_is(program: &Program, r: &RealizedTy<TypeHead>, t: &Ty, depth: usize) -> bool {
    if depth > 64 {
        return false;
    }
    match ty_of_realized(program, r, depth) {
        Some(x) => &x == t,
        None => false,
    }
}

/// A run-time type as a declared type, where the program lists what it
/// names (`None` otherwise).
fn ty_of_realized(program: &Program, r: &RealizedTy<TypeHead>, depth: usize) -> Option<Ty> {
    if depth > 64 {
        return None;
    }
    let rec = |x: &RealizedTy<TypeHead>| ty_of_realized(program, x, depth + 1);
    let class_id = |head: &TypeHead| {
        program
            .types
            .iter()
            .enumerate()
            .find(|(i, _)| head_is(program, head, *i as TypeId))
            .map(|(i, _)| i as TypeId)
    };
    Some(match r {
        RealizedTy::Null => Ty::Null,
        RealizedTy::Bool => Ty::Bool,
        RealizedTy::Int => Ty::Int,
        RealizedTy::Float => Ty::Float,
        RealizedTy::String => Ty::String,
        RealizedTy::Uint8Array => Ty::Bytes,
        RealizedTy::Bigint => Ty::Bigint,
        RealizedTy::Literal(lit, _) => Ty::Literal(match lit {
            Literal::Int(i) => Lit::Int(*i),
            Literal::Bigint(b) => Lit::Bigint(b.to_string()),
            Literal::Float(f) => Lit::Float(f.clone()),
            Literal::String(s) => Lit::String(s.as_str().into()),
            Literal::Bool(b) => Lit::Bool(*b),
        }),
        RealizedTy::Class(head, args) => {
            let id = class_id(head)?;
            let def = program.type_def(id);
            if args.is_empty() || def.type_params == 0 {
                match def.kind {
                    TypeKind::Opaque => Ty::Opaque(id),
                    _ => Ty::Class(id),
                }
            } else {
                Ty::Generic(id, args.iter().map(rec).collect::<Option<Vec<_>>>()?)
            }
        }
        RealizedTy::Enum(head) => Ty::Enum(class_id(head)?),
        RealizedTy::List(e) => Ty::List(Box::new(rec(e)?)),
        RealizedTy::Map { key, value } => Ty::Map(Box::new(rec(key)?), Box::new(rec(value)?)),
        RealizedTy::Tuple(ts) => Ty::Tuple(ts.iter().map(rec).collect::<Option<Vec<_>>>()?),
        RealizedTy::Union(ms) => {
            crate::program::flatten(ms.iter().map(rec).collect::<Option<Vec<_>>>()?)
        }
        RealizedTy::Unknown => Ty::Unknown,
        RealizedTy::Never => Ty::Never,
        _ => return None,
    })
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
        Some(ObjectLayout::Bytes) => Some(handle_kind::BYTES),
        Some(ObjectLayout::String | ObjectLayout::SmallString | ObjectLayout::StringSlice) => {
            Some(handle_kind::STRING)
        }
        Some(ObjectLayout::BigInt) => Some(handle_kind::BIGINT),
        Some(ObjectLayout::Tuple) => Some(handle_kind::TUPLE),
        _ => None,
    }
}

/// Returns the listed `TypeId` for a `Class`/`Opaque` handle value, or `u32::MAX`
/// for non-named handles (`List`, `Map`, `Bytes`, `String`, `BigInt`, `Tuple`,
/// `Function`, `Future`, or unlisted classes).
pub fn handle_type_id_of_value(program: &Program, v: Value) -> u32 {
    class_of(v)
        .and_then(|c| program.class_id(c))
        .unwrap_or(u32::MAX)
}

fn resolve_ref_origin(kind: u8, declared: Option<&Ty>) -> Origin {
    if let Some(mut ty) = declared {
        loop {
            match ty {
                Ty::Alias(_, body) => ty = body,
                Ty::Optional(inner) => ty = inner,
                _ => break,
            }
        }
        match (kind, ty) {
            (handle_kind::FUNCTION, Ty::Function(_)) | (handle_kind::FUTURE, Ty::Future(..)) => {
                return Origin::Typed(ty.clone());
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
    // SAFETY: header read of a live value.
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

fn mismatch(expected: &str, found: Value) -> String {
    format!("expected {expected}, found a {}", value_kind_name(found))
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
