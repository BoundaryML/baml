//! Flat Format v7 wire slots → BAML values (host to library).
//!
//! No composite values (`Class`, `List`, `Map`, `Tuple`) ever cross the wire as
//! nested trees: every wire value is one flat `Slot` (scalar/leaf immediate or
//! live heap handle id). Container allocations (`baml_lib_alloc` /
//! `baml_lib_alloc_typed`) accept flat arrays of child slots and allocate the
//! container in a single worker pass.
//!
//! Because there is no recursion, there is no intermediate `Dyn` AST, no deep
//! stack switcher, no union-coercion ranker, and no schema-guided scanner.

use std::borrow::Cow;

use baml_type::RealizedTy;
use bex2_abi::{OSWorker, TAG_OBJ_ARRAY, TAG_OBJ_TUPLE, TAG_OBJ_TYPE, value_layout};
use bex2_embed::heap::Worker;
use bex2_heap::instance_to_value;
use bex2_heap_types::{ClassKind, ClassObject, Object, ObjectLayout, ThinPtr, TypeObject, Value};

use crate::{
    encode::{class_of, runtime_panic_message, str_of},
    engine::Cx,
    format::{Reader, slot_tag},
    handles::{CapturedHandles, HandleTable},
    hostfn::{REPLY_HOST_ERROR, REPLY_PANIC, REPLY_RETURNED, REPLY_THREW},
    hostvalue::{self, CallHostValues, SyncDecodeTx},
    program::{FnTy, FuncId, Lit, Program, RuntimeType, Ty, TypeId, TypeKind},
    scan::{self, flat_view, host_callable, is_host_value_type, substitute},
};

/// Context for decoding one call or handle operation.
pub struct Inputs<'a> {
    pub program: &'a Program,
    pub handles: &'a HandleTable,
    pub call_host_values: &'a CallHostValues,
    pub call: u64,
    pub captured: Option<&'a CapturedHandles>,
}

/// What a host function's reply turned into.
pub enum Reply {
    /// Return this value to BAML code.
    Returned(Value),
    /// Throw this value in BAML code (a panic when `Value::is_panic`).
    Threw(Value),
}

/// Decodes export `func`'s arguments (`u32 count` + `count` flat slots) into `args`.
pub fn decode_arguments(
    inputs: &Inputs<'_>,
    cx: &mut Cx,
    func: FuncId,
    bytes: &[u8],
    args: &mut Vec<Value>,
) -> Result<(), String> {
    crate::hostfn::tag_running_call(cx, inputs.call);
    let Some(f) = inputs.program.function(func) else {
        return Err(format!("no function with id {func}"));
    };
    inputs.call_host_values.open(inputs.call);
    let mut d = Decoder::new(inputs, cx, bytes, true, ScanMode::SlotSeq, None);
    let mark = d.w().root_mark();
    let r = (|| {
        let count = d.r.slot_count()?;
        if count != f.params.len() {
            return Err(format!(
                "function `{}` takes {} arguments, got {count}",
                f.name,
                f.params.len()
            ));
        }
        let mut slots: Vec<Option<usize>> = Vec::with_capacity(count);
        for p in &f.params {
            let name = &p.name;
            if d.r.peek_u8() == Some(slot_tag::OMITTED) {
                d.r.u8()?;
                if p.has_default {
                    slots.push(None);
                    continue;
                }
                return Err(format!("missing required argument `{name}`"));
            }
            let v = d
                .decode_slot(&p.ty)
                .map_err(|e| format!("argument `{name}`: {e}"))?;
            slots.push(Some(d.w().push_root(v)));
        }
        if d.r.remaining() != 0 {
            return Err(format!(
                "{} trailing bytes after the last argument",
                d.r.remaining()
            ));
        }
        let w = d.w();
        args.clear();
        args.extend(slots.iter().map(|s| match s {
            Some(i) => w.get_root(*i),
            None => Value::OMITTED,
        }));
        Ok(())
    })();
    d.w().pop_roots_to(mark);
    d.report_unkept(r.is_err());
    r
}

/// Decodes a callable handle's arguments (`u32 count` + `count` flat slots) into `args`.
pub fn decode_callable_arguments(
    inputs: &Inputs<'_>,
    cx: &mut Cx,
    fn_ty: &FnTy,
    bytes: &[u8],
    args: &mut Vec<Value>,
) -> Result<(), String> {
    crate::hostfn::tag_running_call(cx, inputs.call);
    inputs.call_host_values.open(inputs.call);
    let mut d = Decoder::new(inputs, cx, bytes, true, ScanMode::SlotSeq, None);
    let mark = d.w().root_mark();
    let r = (|| {
        let count = d.r.slot_count()?;
        if count != fn_ty.params.len() {
            return Err(format!(
                "this function value takes {} arguments, got {count}",
                fn_ty.params.len()
            ));
        }
        let mut slots: Vec<Option<usize>> = Vec::with_capacity(count);
        for (i, ty) in fn_ty.params.iter().enumerate() {
            if d.r.peek_u8() == Some(slot_tag::OMITTED) {
                d.r.u8()?;
                if fn_ty.param_layout.get(i).is_some_and(Option::is_some) {
                    slots.push(None);
                    continue;
                }
                return Err(format!("missing required argument {i}"));
            }
            let v = d
                .decode_slot(ty)
                .map_err(|e| format!("argument {i}: {e}"))?;
            slots.push(Some(d.w().push_root(v)));
        }
        if d.r.remaining() != 0 {
            return Err(format!(
                "{} trailing bytes after the last argument",
                d.r.remaining()
            ));
        }
        let w = d.w();
        args.clear();
        args.extend(slots.iter().map(|s| match s {
            Some(i) => w.get_root(*i),
            None => Value::OMITTED,
        }));
        Ok(())
    })();
    d.w().pop_roots_to(mark);
    d.report_unkept(r.is_err());
    r
}

/// Decodes a single flat slot against `ty` (used by `field_set`, `list_{set,insert,push}`,
/// `map_{has,get,set,delete}`).
///
/// Tracks newly allocated host value / host function notices in `tx` so a failed
/// synchronous op disarms them (letting the host's synchronous rollback be the
/// sole cleanup owner) and defers any duplicate-token unkept reports until
/// `tx.commit()`.
pub fn decode_slot_value(
    inputs: &Inputs<'_>,
    cx: &mut Cx,
    ty: &Ty,
    bytes: &[u8],
    tx: &mut SyncDecodeTx,
) -> Result<Value, String> {
    let mut d = Decoder::new(inputs, cx, bytes, true, ScanMode::None, Some(tx));
    let r = (|| {
        let v = d.decode_slot(ty)?;
        if d.r.remaining() != 0 {
            return Err(format!("{} trailing bytes after value", d.r.remaining()));
        }
        Ok(v)
    })();
    d.report_unkept(r.is_err());
    r
}

/// Allocates a heap container (`Class`, `Generic`, `List`, `Map`, `Tuple`) from
/// a flat Format v7 slot payload.
///
/// Layouts:
/// - `Class(id)` / `Generic(id, args)`: `u32 field_count` + `field_count` flat slots
/// - `List(elem)`: `u32 elem_count` + `elem_count` flat slots
/// - `Map(k, v)`: `u32 entry_count` + `entry_count` `(key_slot, val_slot)` pairs
/// - `Tuple(items)`: `u32 elem_count` + `elem_count` flat slots
///
/// Tracks newly allocated host value / host function notices in `tx` so a failed
/// allocation disarms them (letting the host's synchronous rollback be the sole
/// cleanup owner) and defers duplicate-token unkept reports until `tx.commit()`.
pub fn decode_alloc_slots(
    inputs: &Inputs<'_>,
    cx: &mut Cx,
    ty: &Ty,
    bytes: &[u8],
    tx: &mut SyncDecodeTx,
) -> Result<Value, String> {
    static NEXT_ALLOC_SCOPE: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(1 << 63);
    let hv_scope = NEXT_ALLOC_SCOPE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    inputs.call_host_values.open(hv_scope);
    let mut d = Decoder::new(inputs, cx, bytes, true, ScanMode::None, Some(tx));
    d.hv_scope = hv_scope;
    let r = (|| {
        let v = d.alloc_from_flat_slots(ty)?;
        if d.r.remaining() != 0 {
            return Err(format!(
                "{} trailing bytes after allocation payload",
                d.r.remaining()
            ));
        }
        Ok(v)
    })();
    d.report_unkept(r.is_err());
    inputs.call_host_values.forget(hv_scope);
    r
}

/// Decodes a host function's reply (`status`, `bytes`).
pub fn decode_reply(
    inputs: &Inputs<'_>,
    cx: &mut Cx,
    fn_ty: &FnTy,
    status: u32,
    bytes: &[u8],
) -> Result<Reply, String> {
    let mut d = Decoder::new(inputs, cx, bytes, true, ScanMode::Reply(status), None);
    let r = (|| match status {
        REPLY_RETURNED => {
            let v = d.decode_slot(&fn_ty.ret)?;
            if d.r.remaining() != 0 {
                return Err(format!("{} trailing bytes", d.r.remaining()));
            }
            Ok(Reply::Returned(v))
        }
        REPLY_THREW => {
            if fn_ty.throws == Ty::Never {
                return Err("the function type declares `throws never`".to_string());
            }
            let v = d.decode_slot(&fn_ty.throws)?;
            if d.r.remaining() != 0 {
                return Err(format!("{} trailing bytes", d.r.remaining()));
            }
            Ok(Reply::Threw(v))
        }
        REPLY_HOST_ERROR => d.decode_host_error(&fn_ty.throws).map(Reply::Threw),
        REPLY_PANIC => d.decode_panic_reply().map(Reply::Threw),
        other => Err(format!("unknown reply status {other}")),
    })();
    d.report_unkept(r.is_err());
    r
}

#[derive(Clone, Copy)]
enum ScanMode {
    SlotSeq,
    Reply(u32),
    None,
}

/// Reified handle kind used for exact-type invariance validation (H8).
enum HKind {
    Function(Option<RealizedTy<bex2_heap_types::TypeHead>>),
    Future(Option<RealizedTy<bex2_heap_types::TypeHead>>),
    Instance(usize, Vec<RealizedTy<bex2_heap_types::TypeHead>>),
    List(RealizedTy<bex2_heap_types::TypeHead>),
    Map(
        RealizedTy<bex2_heap_types::TypeHead>,
        RealizedTy<bex2_heap_types::TypeHead>,
    ),
    Tuple(Vec<RealizedTy<bex2_heap_types::TypeHead>>),
    Other,
}

struct TypeCache {
    keys: Vec<Ty>,
    slots: Option<Box<[Value; Self::SLOTS]>>,
    mark: Option<usize>,
}

impl TypeCache {
    const SLOTS: usize = 32;
    fn new() -> Self {
        Self {
            keys: Vec::new(),
            slots: None,
            mark: None,
        }
    }
}

struct Decoder<'a, 'c, 'tx> {
    program: &'a Program,
    handles: &'a HandleTable,
    call_host_values: &'a CallHostValues,
    call: u64,
    hv_scope: u64,
    captured: Option<&'a CapturedHandles>,
    cx: &'c mut Cx,
    bytes: &'a [u8],
    r: Reader<'a>,
    host_fns: bool,
    tokens: Vec<(u64, bool)>,
    fns: Vec<(u64, bool)>,
    scan_mode: ScanMode,
    sync_tx: Option<&'tx mut SyncDecodeTx>,
    reported: bool,
    scratch: Vec<Value>,
    types: TypeCache,
}

impl Drop for Decoder<'_, '_, '_> {
    fn drop(&mut self) {
        if let Some(m) = self.types.mark {
            self.cx.worker().pop_external_roots_to(m);
        }
    }
}

impl<'a, 'c, 'tx> Decoder<'a, 'c, 'tx> {
    fn new(
        inputs: &Inputs<'a>,
        cx: &'c mut Cx,
        bytes: &'a [u8],
        host_fns: bool,
        scan_mode: ScanMode,
        sync_tx: Option<&'tx mut SyncDecodeTx>,
    ) -> Self {
        Self {
            program: inputs.program,
            handles: inputs.handles,
            call_host_values: inputs.call_host_values,
            call: inputs.call,
            hv_scope: inputs.call,
            captured: inputs.captured,
            cx,
            bytes,
            r: Reader::new(bytes),
            host_fns,
            tokens: Vec::new(),
            fns: Vec::new(),
            scan_mode,
            sync_tx,
            reported: false,
            scratch: Vec::new(),
            types: TypeCache::new(),
        }
    }

    fn w(&mut self) -> &mut OSWorker {
        self.cx.worker()
    }

    fn resolve_handle(&mut self, id: u64) -> Option<Value> {
        let gc_handle = match self.captured {
            Some(cap) => cap.get(id)?.clone(),
            None => self.handles.resolve(id)?,
        };
        let val = self.w().resolve_root(&gc_handle);
        drop(gc_handle);
        Some(val)
    }

    fn root_values(&mut self, start: usize, n: usize) -> Vec<Value> {
        let mut buf = std::mem::take(&mut self.scratch);
        buf.clear();
        let w = self.w();
        buf.extend((start..start + n).map(|i| w.get_root(i)));
        buf
    }

    fn report_unkept(&mut self, failed: bool) {
        if std::mem::replace(&mut self.reported, true) {
            return;
        }
        let call = self.call;
        if let Some(tx) = self.sync_tx.as_deref_mut() {
            // For synchronous handle ops, a non-OK return transfers cleanup of
            // every token/callback in the payload back to the host's synchronous
            // rollback (`Sent::undo` / `frame.rollback`), and dropping the
            // uncommitted `SyncDecodeTx` disarms all created heap payloads.
            // On decode success, defer duplicate-token unkept notices until the
            // enclosing op commits (returning OK).
            if !failed {
                for &(token, kept) in &self.tokens {
                    if !kept {
                        tx.defer_unkept_value(call, token);
                    }
                }
                for &(id, made) in &self.fns {
                    if !made {
                        tx.defer_unkept_fn(call, id);
                    }
                }
            }
            self.tokens.clear();
            self.fns.clear();
            return;
        }
        let found = if failed {
            match self.scan_mode {
                ScanMode::SlotSeq => scan::slot_seq(self.bytes),
                ScanMode::Reply(status) => scan::reply(status, self.bytes),
                ScanMode::None => scan::Found::default(),
            }
        } else {
            scan::Found::default()
        };
        for &(token, kept) in &self.tokens {
            if !kept {
                hostvalue::report_unkept_value(call, token);
            }
        }
        for &token in found.host_values.iter().skip(self.tokens.len()) {
            hostvalue::report_unkept_value(call, token);
        }
        for &(id, made) in &self.fns {
            if !made {
                hostvalue::report_unkept_fn(call, id);
            }
        }
        for &id in found.host_fns.iter().skip(self.fns.len()) {
            hostvalue::report_unkept_fn(call, id);
        }
        self.tokens.clear();
        self.fns.clear();
    }

    // ------------------------------------------------------------------------
    // Flat slot decoding (Host -> Library)
    // ------------------------------------------------------------------------

    fn decode_slot(&mut self, ty: &Ty) -> Result<Value, String> {
        let mut ty = ty;
        while let Ty::Alias(_, body) = ty {
            ty = body;
        }
        if matches!(ty, Ty::Erased | Ty::TypeParam(_) | Ty::Projection(..)) {
            return Err(
                "this position has a type the compiled code does not know at run time (a type \
                 parameter, a recursive type alias, or a resource, prompt or associated type), so the \
                 library cannot check a value for it"
                    .to_string(),
            );
        }
        let tag = self.r.u8()?;
        match tag {
            slot_tag::NULL => {
                if accepts_null(ty) {
                    Ok(Value::NULL)
                } else if let Some(v) = self.try_decode_interface_value(Value::NULL, ty)? {
                    Ok(v)
                } else {
                    Err(format!(
                        "expected {}, found null",
                        type_text(self.program, ty, 0)
                    ))
                }
            }
            slot_tag::BOOL => {
                let b = self.r.bool()?;
                let val = Value::boolean(b);
                if ty_accepts_bool(ty, b) {
                    Ok(val)
                } else if let Some(v) = self.try_decode_interface_value(val, ty)? {
                    Ok(v)
                } else {
                    Err(format!(
                        "expected {}, found bool `{b}`",
                        type_text(self.program, ty, 0)
                    ))
                }
            }
            slot_tag::INT => {
                let i = self.r.i64()?;
                self.build_int_for_ty(i, ty)
            }
            slot_tag::FLOAT => {
                let f = self.r.f64()?;
                let val = Value::float(f);
                if ty_accepts_float(ty, f) {
                    Ok(val)
                } else if let Some(v) = self.try_decode_interface_value(val, ty)? {
                    Ok(v)
                } else {
                    Err(format!(
                        "expected {}, found float `{f}`",
                        type_text(self.program, ty, 0)
                    ))
                }
            }
            slot_tag::STRING => {
                let s = self.r.str()?;
                self.build_string_for_ty(s, ty)
            }
            slot_tag::BYTES => {
                let b = self.r.blob()?;
                if ty_accepts_bytes(ty) {
                    Ok(self.w().alloc_bytes_val(b))
                } else if ty_mentions_interface(ty) {
                    let val = self.w().alloc_bytes_val(b);
                    if let Some(v) = self.try_decode_interface_value(val, ty)? {
                        Ok(v)
                    } else {
                        Err(format!(
                            "expected {}, found bytes",
                            type_text(self.program, ty, 0)
                        ))
                    }
                } else {
                    Err(format!(
                        "expected {}, found bytes",
                        type_text(self.program, ty, 0)
                    ))
                }
            }
            slot_tag::BIGINT => {
                let (neg, limbs) = self.r.bigint()?;
                if ty_accepts_bigint(ty, neg, &limbs) {
                    Ok(self.alloc_bigint(neg, &limbs))
                } else if ty_mentions_interface(ty) {
                    let val = self.alloc_bigint(neg, &limbs);
                    if let Some(v) = self.try_decode_interface_value(val, ty)? {
                        Ok(v)
                    } else {
                        Err(format!(
                            "expected {}, found bigint",
                            type_text(self.program, ty, 0)
                        ))
                    }
                } else {
                    Err(format!(
                        "expected {}, found bigint",
                        type_text(self.program, ty, 0)
                    ))
                }
            }
            slot_tag::ENUM => {
                let id = self.r.u32()?;
                let variant = self.r.u32()?;
                self.check_variant(id, variant)?;
                if ty_accepts_enum(ty, id, variant) {
                    self.enum_value(id, variant)
                } else if ty_mentions_interface(ty) {
                    let val = self.enum_value(id, variant)?;
                    if let Some(v) = self.try_decode_interface_value(val, ty)? {
                        Ok(v)
                    } else {
                        Err(format!(
                            "expected {}, found `{}`",
                            type_text(self.program, ty, 0),
                            self.program.type_def(id).qualified_name
                        ))
                    }
                } else {
                    Err(format!(
                        "expected {}, found `{}`",
                        type_text(self.program, ty, 0),
                        self.program.type_def(id).qualified_name
                    ))
                }
            }
            slot_tag::UNLISTED_ENUM => {
                let enum_name = self.r.str()?;
                let variant_name = self.r.str()?;
                let Some(id) = self
                    .program
                    .types
                    .iter()
                    .position(|t| t.qualified_name == enum_name)
                    .map(|i| i as TypeId)
                else {
                    return Err(format!("unknown enum `{enum_name}`"));
                };
                let variant = enum_by_name(self.program, id, variant_name)?;
                if ty_accepts_enum(ty, id, variant) {
                    self.enum_value(id, variant)
                } else if ty_mentions_interface(ty) {
                    let val = self.enum_value(id, variant)?;
                    if let Some(v) = self.try_decode_interface_value(val, ty)? {
                        Ok(v)
                    } else {
                        Err(format!(
                            "expected {}, found `{enum_name}.{variant_name}`",
                            type_text(self.program, ty, 0)
                        ))
                    }
                } else {
                    Err(format!(
                        "expected {}, found `{enum_name}.{variant_name}`",
                        type_text(self.program, ty, 0)
                    ))
                }
            }
            slot_tag::HANDLE => {
                let id = self.r.u64()?;
                self.decode_handle_for_ty(id, ty)
            }
            slot_tag::HOST_FUNCTION => {
                let id = self.r.u64()?;
                let idx = self.fns.len();
                self.fns.push((id, false));
                if !self.host_fns {
                    return Err("host functions are not allowed in this position".to_string());
                }
                let Some(fn_ty) = pick_host_fn_ty(ty) else {
                    return Err(format!(
                        "expected {}, found host function",
                        type_text(self.program, ty, 0)
                    ));
                };
                if !fn_ty.exact() {
                    return Err("this function type cannot accept a host function".to_string());
                }
                let call = self.call;
                let fn_ty = fn_ty.clone();
                let v = crate::hostfn::new_host_closure(
                    self.cx,
                    call,
                    id,
                    &fn_ty,
                    self.sync_tx.as_deref_mut(),
                )?;
                self.fns[idx].1 = true;
                Ok(v)
            }
            slot_tag::HOST_VALUE => {
                let tok = self.r.u64()?;
                let idx = self.tokens.len();
                self.tokens.push((tok, false));
                if ty_accepts_host_value(self.program, ty) {
                    self.make_host_value(idx)
                } else {
                    Err(format!(
                        "expected {}, found host value",
                        type_text(self.program, ty, 0)
                    ))
                }
            }
            slot_tag::TYPE => {
                let desc = self.r.str()?;
                if !ty_accepts_type(ty) {
                    return Err(format!(
                        "expected {}, found type",
                        type_text(self.program, ty, 0)
                    ));
                }
                let json: serde_json::Value = serde_json::from_str(desc)
                    .map_err(|e| format!("invalid type description JSON: {e}"))?;
                let parsed = self
                    .program
                    .ty_from_describe(&json)
                    .map_err(|e| format!("invalid type description: {e}"))?;
                let Some(realized) = self.program.realized(&parsed) else {
                    return Err("type has no run-time form".to_string());
                };
                let ptr = self.w().alloc_type(None, realized);
                Ok(unsafe { Value::object(TAG_OBJ_TYPE, ptr.cast::<Object>()) })
            }
            slot_tag::OMITTED => {
                Err("omitted slot is only valid for optional export arguments".to_string())
            }
            other => Err(format!("unexpected wire slot tag {other}")),
        }
    }

    fn build_int_for_ty(&mut self, i: i64, ty: &Ty) -> Result<Value, String> {
        let (members, _) = flat_view(ty);
        for m in members {
            let m = unwrap_alias(m);
            match m {
                Ty::Int | Ty::Unknown => {
                    return Ok(Value::int(i));
                }
                Ty::Literal(Lit::Int(lit)) if *lit == i => return Ok(Value::int(i)),
                _ => {}
            }
        }
        // Fallback conversions: int -> float (if exact) or int -> bigint.
        for m in members {
            let m = unwrap_alias(m);
            match m {
                Ty::Float => {
                    let Some(f) = exact_float(i) else {
                        return Err(format!("int {i} cannot be represented exactly as float"));
                    };
                    return Ok(Value::float(f));
                }
                Ty::Bigint => return Ok(self.alloc_bigint(i < 0, &[i.unsigned_abs()])),
                Ty::Literal(Lit::Bigint(lit))
                    if bigint_is_literal(lit, i < 0, &[i.unsigned_abs()]) =>
                {
                    return Ok(self.alloc_bigint(i < 0, &[i.unsigned_abs()]));
                }
                _ => {}
            }
        }
        if let Some(v) = self.try_decode_interface_value(Value::int(i), ty)? {
            return Ok(v);
        }
        Err(format!(
            "expected {}, found int `{i}`",
            type_text(self.program, ty, 0)
        ))
    }

    fn build_string_for_ty(&mut self, s: &str, ty: &Ty) -> Result<Value, String> {
        let (members, _) = flat_view(ty);
        for m in members {
            let m = unwrap_alias(m);
            match m {
                Ty::String | Ty::Unknown => {
                    return Ok(self.w().alloc_string_val(s));
                }
                Ty::Literal(Lit::String(lit)) if lit.as_ref() == s => {
                    return Ok(self.w().alloc_string_val(s));
                }
                _ => {}
            }
        }
        // String -> enum variant name fallback.
        for m in members {
            let m = unwrap_alias(m);
            match m {
                Ty::Enum(id) => {
                    if let Ok(variant) = enum_by_name(self.program, *id, s) {
                        return self.enum_value(*id, variant);
                    }
                }
                Ty::EnumVariant(id, idx) => {
                    if let Ok(variant) = enum_by_name(self.program, *id, s)
                        && variant == *idx
                    {
                        return self.enum_value(*id, variant);
                    }
                }
                _ => {}
            }
        }
        if ty_mentions_interface(ty) {
            let val = self.w().alloc_string_val(s);
            if let Some(v) = self.try_decode_interface_value(val, ty)? {
                return Ok(v);
            }
        }
        Err(format!(
            "expected {}, found string",
            type_text(self.program, ty, 0)
        ))
    }

    fn decode_handle_for_ty(&mut self, id: u64, ty: &Ty) -> Result<Value, String> {
        let val = self
            .resolve_handle(id)
            .ok_or_else(|| format!("handle {id:#x} is unknown or was released"))?;
        let hk = handle_kind_of(self.w(), val);
        let (members, _) = flat_view(ty);
        for m in members {
            let m = unwrap_alias(m);
            match m {
                Ty::Unknown => return Ok(val),
                Ty::Interface(..) => {
                    if self.check_implements_interface(val, m)? {
                        return Ok(val);
                    }
                }
                other => {
                    if handle_matches_ty(self.program, &hk, other) {
                        return Ok(val);
                    }
                }
            }
        }
        Err(format!(
            "handle {id:#x} does not match expected type {}",
            type_text(self.program, ty, 0)
        ))
    }

    fn try_decode_interface_value(&mut self, val: Value, ty: &Ty) -> Result<Option<Value>, String> {
        let (members, _) = flat_view(ty);
        for m in members {
            let m = unwrap_alias(m);
            if matches!(m, Ty::Interface(..)) && self.check_implements_interface(val, m)? {
                return Ok(Some(val));
            }
        }
        Ok(None)
    }

    fn check_implements_interface(&mut self, val: Value, iface_ty: &Ty) -> Result<bool, String> {
        let Some(realized) = self.program.realized(iface_ty) else {
            return Err("interface has no run-time form".to_string());
        };
        let w = self.w();
        let mark = w.root_mark();
        let r = w.push_root(val);
        let t = w.alloc_type(None, realized);
        let live_v = w.get_root(r);
        let ok = unsafe {
            bex2_runtime::ops::is_type(w, live_v, t.addr().as_ptr().cast::<TypeObject>())
        };
        w.pop_roots_to(mark);
        Ok(ok)
    }

    // ------------------------------------------------------------------------
    // Flat container allocation (`baml_lib_alloc` / `baml_lib_alloc_typed`)
    // ------------------------------------------------------------------------

    fn alloc_from_flat_slots(&mut self, ty: &Ty) -> Result<Value, String> {
        let ty = unwrap_alias(ty);
        match ty {
            Ty::Class(id) => self.alloc_instance_from_slots(*id, &[]),
            Ty::Generic(id, args) => self.alloc_instance_from_slots(*id, args),
            Ty::List(elem) => self.alloc_list_from_slots(elem),
            Ty::Map(k, v) => self.alloc_map_from_slots(k, v),
            Ty::Tuple(items) => self.alloc_tuple_from_slots(items),
            _ => Err(format!(
                "cannot allocate `{}` via flat slot allocator",
                type_text(self.program, ty, 0)
            )),
        }
    }

    fn alloc_instance_from_slots(&mut self, id: TypeId, args: &[Ty]) -> Result<Value, String> {
        let program = self.program;
        let def = program.type_def(id);
        if matches!(
            def.kind,
            crate::program::TypeKind::Class {
                constructible: false,
                ..
            }
        ) {
            return Err(format!(
                "class `{}` cannot be constructed from host (contains hidden fields)",
                def.qualified_name
            ));
        }
        let RuntimeType::Class(class) = def.runtime else {
            return Err("class without a run-time object".to_string());
        };
        let descs = program.fields(id);
        let count = self.r.slot_count()?;
        if count != descs.len() {
            return Err(format!(
                "`{}` expects {} fields, got {count}",
                def.qualified_name,
                descs.len()
            ));
        }
        let mark = self.w().root_mark();
        let r = (|| {
            for a in args {
                let v = self
                    .type_object(a)
                    .unwrap_or_else(|| self.unknown_type_value());
                self.w().push_root(v);
            }
            for f in descs {
                let fty: Cow<'_, Ty> = if args.is_empty() {
                    Cow::Borrowed(&f.ty)
                } else {
                    Cow::Owned(substitute(&f.ty, args))
                };
                let v = self
                    .decode_slot(&fty)
                    .map_err(|e| format!("field `{}`: {e}", f.name))?;
                self.w().push_root(v);
            }
            self.alloc_instance_rooted(class, mark, args.len(), descs.len())
        })();
        self.w().pop_roots_to(mark);
        r
    }

    fn alloc_instance_rooted(
        &mut self,
        class: ThinPtr<ClassObject>,
        start: usize,
        n_ta: usize,
        n_fields: usize,
    ) -> Result<Value, String> {
        let (want_ta, want_fields) = unsafe {
            let c = class.as_ref();
            (usize::from(*c.type_args()), usize::from(*c.field_count()))
        };
        if want_ta != n_ta || want_fields != n_fields {
            return Err(format!(
                "class shape mismatch ({want_ta} type arguments and {want_fields} fields expected)"
            ));
        }
        let buf = self.root_values(start, n_ta + n_fields);
        let (ta, fs) = buf.split_at(n_ta);
        let inst = unsafe { self.w().alloc_instance(class, ta, fs) };
        self.scratch = buf;
        Ok(unsafe { instance_to_value(inst) })
    }

    fn alloc_list_from_slots(&mut self, elem: &Ty) -> Result<Value, String> {
        let count = self.r.slot_count()?;
        let mark = self.w().root_mark();
        let r = (|| {
            let ty = self.type_object(elem).map(|v| self.w().push_root(v));
            let first = self.w().root_mark();
            for i in 0..count {
                let v = self.decode_slot(elem).map_err(|e| format!("[{i}]: {e}"))?;
                self.w().push_root(v);
            }
            let values = self.root_values(first, count);
            let w = self.w();
            let ty_ptr = match ty {
                Some(r) => type_ptr(w.get_root(r)),
                None => w.sentinels().unknown_type,
            };
            let arr = w.alloc_array(ty_ptr, &values);
            self.scratch = values;
            Ok(unsafe { Value::object(TAG_OBJ_ARRAY, arr.cast::<Object>()) })
        })();
        self.w().pop_roots_to(mark);
        r
    }

    fn alloc_map_from_slots(&mut self, k_ty: &Ty, v_ty: &Ty) -> Result<Value, String> {
        let count = self.r.slot_count()?;
        let mark = self.w().root_mark();
        let r = (|| {
            let kr = self.type_object(k_ty).map(|x| self.w().push_root(x));
            let vr = self.type_object(v_ty).map(|x| self.w().push_root(x));
            let first = self.w().root_mark();
            for i in 0..count {
                let key = self
                    .decode_slot(k_ty)
                    .map_err(|e| format!("map key {i}: {e}"))?;
                self.w().push_root(key);
                let val = self
                    .decode_slot(v_ty)
                    .map_err(|e| format!("map value {i}: {e}"))?;
                self.w().push_root(val);
            }
            let w = self.w();
            let unknown = w.sentinels().unknown_type;
            let kp = kr.map_or(unknown, |r| type_ptr(w.get_root(r)));
            let vp = vr.map_or(unknown, |r| type_ptr(w.get_root(r)));
            let map = w.alloc_map_val(count, kp, vp);
            let r_map = w.push_root(map);
            for i in 0..count {
                let (rk, rv) = (first + 2 * i, first + 2 * i + 1);
                let (cur, k, v) = (w.get_root(r_map), w.get_root(rk), w.get_root(rv));
                unsafe { bex2_runtime::ops::map_set(w, cur, k, v) };
                if w.take_exception().is_some() {
                    return Err(format!("map entry {i}: the key cannot be used in a map"));
                }
            }
            Ok(w.get_root(r_map))
        })();
        self.w().pop_roots_to(mark);
        r
    }

    fn alloc_tuple_from_slots(&mut self, items: &[Ty]) -> Result<Value, String> {
        let count = self.r.slot_count()?;
        if count != items.len() {
            return Err(format!(
                "expected a tuple of {} items, found {count}",
                items.len()
            ));
        }
        let mark = self.w().root_mark();
        let r = (|| {
            let mut roots = Vec::with_capacity(count);
            for (i, t) in items.iter().enumerate() {
                let v = self
                    .decode_slot(t)
                    .map_err(|e| format!("tuple item {i}: {e}"))?;
                roots.push(self.w().push_root(v));
            }
            let mut slot_types = Vec::with_capacity(count);
            for (i, &rv) in roots.iter().enumerate() {
                let tv = match &items[i] {
                    Ty::Unknown => None,
                    t => match self.type_object(t) {
                        Some(v) => Some(v),
                        None => Some(self.type_of_value(rv)),
                    },
                };
                slot_types.push(tv.map(|v| self.w().push_root(v)));
            }
            let w = self.w();
            let unknown = w.sentinels().unknown_type;
            let elems: Vec<(ThinPtr<TypeObject>, Value)> = roots
                .iter()
                .zip(&slot_types)
                .map(|(&rv, rt)| {
                    let ty = rt.map_or(unknown, |r| type_ptr(w.get_root(r)));
                    (ty, w.get_root(rv))
                })
                .collect();
            let tup = w.alloc_tuple(&elems);
            Ok(unsafe { Value::object(TAG_OBJ_TUPLE, tup.cast::<Object>()) })
        })();
        self.w().pop_roots_to(mark);
        r
    }

    // ------------------------------------------------------------------------
    // Host error & panic replies
    // ------------------------------------------------------------------------

    fn decode_host_error(&mut self, throws: &Ty) -> Result<Value, String> {
        let Some(id) = host_callable(self.program) else {
            return Err(
                "the host replied with a host error, and this library has no \
                 `baml.errors.HostCallable`"
                    .to_string(),
            );
        };
        let accepts = match throws {
            Ty::Unknown => true,
            Ty::Class(c) => *c == id,
            Ty::Optional(_) | Ty::Union(_) => flat_view(throws).0.contains(&Ty::Class(id)),
            _ => false,
        };
        // Read field slots first so we can extract class_name/language for error messages.
        let descs = self.program.fields(id);
        let count = self.r.slot_count()?;
        if count != descs.len() {
            return Err(format!(
                "the host error does not parse: expected {} fields, got {count}",
                descs.len()
            ));
        }
        let mark = self.w().root_mark();
        let mut class_name: Option<String> = None;
        let mut language: Option<String> = None;
        let r = (|| {
            for f in descs {
                let v = self
                    .decode_slot(&f.ty)
                    .map_err(|e| format!("the host error field `{}`: {e}", f.name))?;
                if f.name == "class_name" {
                    class_name = str_of(v).map(str::to_string);
                } else if f.name == "language" {
                    language = str_of(v).map(str::to_string);
                }
                self.w().push_root(v);
            }
            if self.r.remaining() != 0 {
                return Err(format!(
                    "{} trailing bytes after the host error",
                    self.r.remaining()
                ));
            }
            if !accepts {
                return Err(format!(
                    "the host raised an error ({}{}), and the function type's throws type does not \
                     accept `baml.errors.HostCallable`",
                    class_name.as_deref().unwrap_or_default(),
                    language
                        .as_deref()
                        .map(|l| format!(", {l}"))
                        .unwrap_or_default(),
                ));
            }
            let RuntimeType::Class(class) = self.program.type_def(id).runtime else {
                return Err("`baml.errors.HostCallable` has no run-time object".to_string());
            };
            self.alloc_instance_rooted(class, mark, 0, descs.len())
        })();
        self.w().pop_roots_to(mark);
        r
    }

    fn decode_panic_reply(&mut self) -> Result<Value, String> {
        let tag = self.r.u8()?;
        let val = match tag {
            slot_tag::STRING => {
                let s = self.r.str()?;
                self.w().alloc_string_val(s).with_panic()
            }
            slot_tag::HANDLE => {
                let id = self.r.u64()?;
                let v = self
                    .resolve_handle(id)
                    .ok_or_else(|| format!("handle {id:#x} is unknown or was released"))?;
                if str_of(v).is_some()
                    || class_of(v)
                        .is_some_and(|c| unsafe { c.as_ref().kind().contains(ClassKind::PANIC) })
                {
                    v.with_panic()
                } else {
                    return Err(
                        "a panic handle must refer to a string or a `baml.panics` class"
                            .to_string(),
                    );
                }
            }
            slot_tag::PANIC_RECORD => {
                let class_name = self.r.str()?.to_string();
                let count = self.r.slot_count()?;
                let mut raw_fields: Vec<(String, String)> = Vec::with_capacity(count);
                let mut decoded_pairs: Vec<(String, usize)> = Vec::with_capacity(count);
                let mark = self.w().root_mark();
                let res = (|| {
                    for _ in 0..count {
                        let fname = self.r.str()?.to_string();
                        let fv = self.decode_slot(&Ty::Unknown)?;
                        let text = if let Some(s) = str_of(fv) {
                            s.to_string()
                        } else if let Some(i) = fv.as_int() {
                            i.to_string()
                        } else {
                            String::new()
                        };
                        raw_fields.push((fname.clone(), text));
                        decoded_pairs.push((fname, self.w().push_root(fv)));
                    }
                    let refs: Vec<(&str, &str)> = raw_fields
                        .iter()
                        .map(|(k, v)| (k.as_str(), v.as_str()))
                        .collect();
                    if let Some(msg) = runtime_panic_message(&class_name, &refs) {
                        return Ok(self.w().alloc_string_val(&msg).with_panic());
                    }
                    let listed = self
                        .program
                        .types
                        .iter()
                        .position(|t| t.qualified_name == class_name)
                        .map(|i| i as TypeId)
                        .filter(|&id| self.is_panic_class(id));
                    let Some(id) = listed else {
                        let fallback = raw_fields
                            .iter()
                            .find(|(k, _)| k == "message")
                            .map(|(_, v)| v.as_str())
                            .unwrap_or(&class_name);
                        return Ok(self.w().alloc_string_val(fallback).with_panic());
                    };
                    let RuntimeType::Class(class) = self.program.type_def(id).runtime else {
                        return Err("panic class has no run-time object".to_string());
                    };
                    let descs = self.program.fields(id);
                    let fmark = self.w().root_mark();
                    for f in descs {
                        let v = decoded_pairs
                            .iter()
                            .find(|(n, _)| n == &f.name)
                            .map(|(_, r)| self.w().get_root(*r))
                            .unwrap_or(Value::NULL);
                        self.w().push_root(v);
                    }
                    let inst = self.alloc_instance_rooted(class, fmark, 0, descs.len())?;
                    Ok(inst.with_panic())
                })();
                self.w().pop_roots_to(mark);
                res?
            }
            other => {
                return Err(format!(
                    "a panic must be a string, panic record, or panic handle (got slot tag {other})"
                ));
            }
        };
        if self.r.remaining() != 0 {
            return Err(format!("{} trailing bytes after panic", self.r.remaining()));
        }
        Ok(val)
    }

    fn is_panic_class(&self, id: TypeId) -> bool {
        match self.program.type_def(id).runtime {
            RuntimeType::Class(c) => unsafe { c.as_ref() }.kind().contains(ClassKind::PANIC),
            _ => false,
        }
    }

    // ------------------------------------------------------------------------
    // Primitive heap helpers
    // ------------------------------------------------------------------------

    fn make_host_value(&mut self, idx: usize) -> Result<Value, String> {
        let program = self.program;
        let class = program
            .types
            .iter()
            .enumerate()
            .find(|(i, _)| is_host_value_type(program, *i as TypeId))
            .and_then(|(_, t)| match t.runtime {
                RuntimeType::Class(c) => Some(c),
                _ => None,
            });
        let Some(class) = class else {
            return Err("this library has no `baml.host.Value`".to_string());
        };
        let (token, made) = self.tokens[idx];
        if made {
            return Err("a host value was used twice".to_string());
        }
        let call = self.call;
        let scope = self.hv_scope;
        if let Some(v) = self.call_host_values.get(self.w(), scope, token) {
            return Ok(v);
        }
        self.tokens[idx].1 = true;
        hostvalue::set_host_value_class(class);
        let (v, tracked) = hostvalue::new_host_value_of(
            self.cx,
            class.addr().as_ptr().cast::<u8>().cast_const(),
            call,
            token,
        );
        if let Some(tx) = self.sync_tx.as_deref_mut() {
            tx.track_value(tracked);
        }
        Ok(self.call_host_values.remember(self.w(), scope, token, v))
    }

    fn check_variant(&self, id: TypeId, idx: u32) -> Result<(), String> {
        if (id as usize) >= self.program.types.len() {
            return Err(format!("unknown enum type id {id}"));
        }
        let def = self.program.type_def(id);
        let TypeKind::Enum { variants } = &def.kind else {
            return Err(format!("type `{}` is not an enum", def.qualified_name));
        };
        if (idx as usize) >= variants.len() {
            return Err(format!(
                "enum `{}` has {} variants, got index {idx}",
                def.qualified_name,
                variants.len()
            ));
        }
        Ok(())
    }

    fn enum_value(&mut self, id: TypeId, idx: u32) -> Result<Value, String> {
        self.check_variant(id, idx)?;
        let RuntimeType::Enum(en) = self.program.type_def(id).runtime else {
            return Err("enum without a run-time object".to_string());
        };
        let v = Worker::new(self.w()).alloc_enum(en, idx);
        if v.is_null() {
            return Err(format!("enum variant {idx} has no run-time object"));
        }
        Ok(v)
    }

    fn alloc_bigint(&mut self, neg: bool, mag: &[u64]) -> Value {
        let limbs = twos_complement(neg, mag);
        self.w().alloc_bigint_val(&limbs)
    }

    fn unknown_type_value(&mut self) -> Value {
        let t = self.w().sentinels().unknown_type;
        unsafe { Value::object(TAG_OBJ_TYPE, t.cast::<Object>()) }
    }

    fn type_object(&mut self, ty: &Ty) -> Option<Value> {
        if let (Some(i), Some(slots)) = (
            self.types.keys.iter().position(|k| k == ty),
            self.types.slots.as_ref(),
        ) {
            return Some(slots[i]);
        }
        let realized = self.program.realized(ty)?;
        if matches!(realized, RealizedTy::Unknown) {
            return None;
        }
        let ptr = self.w().alloc_type(None, realized);
        let v = unsafe { Value::object(TAG_OBJ_TYPE, ptr.cast::<Object>()) };
        let i = self.types.keys.len();
        if i < TypeCache::SLOTS {
            let slots = self
                .types
                .slots
                .get_or_insert_with(|| Box::new([Value::NULL; TypeCache::SLOTS]));
            slots[i] = v;
            let slot: *mut Value = &raw mut slots[i];
            let w = self.cx.worker();
            self.types
                .mark
                .get_or_insert_with(|| w.external_root_mark());
            unsafe { w.push_external_value_root(slot) };
            self.types.keys.push(ty.clone());
        }
        Some(v)
    }

    fn type_of_value(&mut self, rv: usize) -> Value {
        let w = self.w();
        let v = w.get_root(rv);
        Worker::new(w).type_of_value(v)
    }
}

// ----------------------------------------------------------------------------
// Type predicates & handle invariance validation
// ----------------------------------------------------------------------------

fn unwrap_alias(mut ty: &Ty) -> &Ty {
    while let Ty::Alias(_, body) = ty {
        ty = body;
    }
    ty
}

fn ty_mentions_interface(ty: &Ty) -> bool {
    let (members, _) = flat_view(ty);
    members
        .iter()
        .any(|m| matches!(unwrap_alias(m), Ty::Interface(..)))
}

fn accepts_null(ty: &Ty) -> bool {
    let (members, nullable) = flat_view(unwrap_alias(ty));
    nullable
        || members
            .iter()
            .any(|m| matches!(unwrap_alias(m), Ty::Null | Ty::Unknown))
}

fn ty_accepts_bool(ty: &Ty, b: bool) -> bool {
    flat_view(unwrap_alias(ty))
        .0
        .iter()
        .any(|m| match unwrap_alias(m) {
            Ty::Bool | Ty::Unknown => true,
            Ty::Literal(Lit::Bool(lit)) => *lit == b,
            _ => false,
        })
}

#[allow(clippy::float_cmp)]
fn ty_accepts_float(ty: &Ty, f: f64) -> bool {
    flat_view(unwrap_alias(ty))
        .0
        .iter()
        .any(|m| match unwrap_alias(m) {
            Ty::Float | Ty::Unknown => true,
            Ty::Literal(Lit::Float(s)) => s.parse::<f64>().is_ok_and(|lit| lit == f),
            _ => false,
        })
}

fn ty_accepts_bytes(ty: &Ty) -> bool {
    flat_view(unwrap_alias(ty))
        .0
        .iter()
        .any(|m| matches!(unwrap_alias(m), Ty::Bytes | Ty::Unknown))
}

fn ty_accepts_bigint(ty: &Ty, neg: bool, limbs: &[u64]) -> bool {
    flat_view(unwrap_alias(ty))
        .0
        .iter()
        .any(|m| match unwrap_alias(m) {
            Ty::Bigint | Ty::Unknown => true,
            Ty::Literal(Lit::Bigint(lit)) => bigint_is_literal(lit, neg, limbs),
            _ => false,
        })
}

fn ty_accepts_enum(ty: &Ty, id: TypeId, variant: u32) -> bool {
    flat_view(unwrap_alias(ty))
        .0
        .iter()
        .any(|m| match unwrap_alias(m) {
            Ty::Unknown => true,
            Ty::Enum(eid) => *eid == id,
            Ty::EnumVariant(eid, v) => *eid == id && *v == variant,
            _ => false,
        })
}

fn ty_accepts_host_value(program: &Program, ty: &Ty) -> bool {
    flat_view(unwrap_alias(ty))
        .0
        .iter()
        .any(|m| match unwrap_alias(m) {
            Ty::HostValue | Ty::Unknown => true,
            Ty::Class(id) => is_host_value_type(program, *id),
            _ => false,
        })
}

fn ty_accepts_type(ty: &Ty) -> bool {
    flat_view(unwrap_alias(ty))
        .0
        .iter()
        .any(|m| matches!(unwrap_alias(m), Ty::Type | Ty::Unknown))
}

fn pick_host_fn_ty(ty: &Ty) -> Option<&FnTy> {
    let mut found = flat_view(unwrap_alias(ty))
        .0
        .iter()
        .filter_map(|m| match unwrap_alias(m) {
            Ty::Function(f) => Some(f),
            _ => None,
        });
    let first = found.next()?;
    if found.next().is_some() {
        return None;
    }
    Some(first)
}

fn type_ptr(v: Value) -> ThinPtr<TypeObject> {
    unsafe { v.as_object().cast::<TypeObject>() }
}

fn class_addr(program: &Program, id: TypeId) -> usize {
    match program.type_def(id).runtime {
        RuntimeType::Class(c) => c.addr().as_ptr() as usize,
        _ => 0,
    }
}

fn throws_assignable_to(
    got: &RealizedTy<bex2_heap_types::TypeHead>,
    want: &RealizedTy<bex2_heap_types::TypeHead>,
    depth: usize,
) -> bool {
    matches!(got, RealizedTy::Never)
        || matches!(want, RealizedTy::Unknown)
        || realized_eq_canonical(got, want, depth)
}

fn realized_assignable_to(
    got: &RealizedTy<bex2_heap_types::TypeHead>,
    want: &RealizedTy<bex2_heap_types::TypeHead>,
    depth: usize,
) -> bool {
    match (got, want) {
        (
            RealizedTy::Function {
                params: pa,
                ret: ra,
                throws: ta,
            },
            RealizedTy::Function {
                params: pb,
                ret: rb,
                throws: tb,
            },
        ) => {
            pa.len() == pb.len()
                && pa.iter().zip(pb).all(|(x, y)| {
                    x.mode == y.mode && realized_eq_canonical(&x.ty, &y.ty, depth + 1)
                })
                && realized_eq_canonical(ra, rb, depth + 1)
                && throws_assignable_to(ta, tb, depth + 1)
        }
        (RealizedTy::Future(av, ae), RealizedTy::Future(bv, be)) => {
            realized_eq_canonical(av, bv, depth + 1) && throws_assignable_to(ae, be, depth + 1)
        }
        _ => realized_eq_canonical(got, want, depth),
    }
}

fn realized_eq_canonical(
    a: &RealizedTy<bex2_heap_types::TypeHead>,
    b: &RealizedTy<bex2_heap_types::TypeHead>,
    depth: usize,
) -> bool {
    fn flatten_realized<'t>(
        ty: &'t RealizedTy<bex2_heap_types::TypeHead>,
        out: &mut Vec<&'t RealizedTy<bex2_heap_types::TypeHead>>,
        has_null: &mut bool,
        depth: usize,
    ) {
        if depth > 64 {
            out.push(ty);
            return;
        }
        match ty {
            RealizedTy::Null => *has_null = true,
            RealizedTy::Union(ms) => {
                for m in ms {
                    flatten_realized(m, out, has_null, depth + 1);
                }
            }
            other => out.push(other),
        }
    }
    if depth > 64 {
        return false;
    }
    if a == b {
        return true;
    }
    match (a, b) {
        (RealizedTy::List(x), RealizedTy::List(y)) => realized_eq_canonical(x, y, depth + 1),
        (RealizedTy::Map { key: ak, value: av }, RealizedTy::Map { key: bk, value: bv }) => {
            realized_eq_canonical(ak, bk, depth + 1) && realized_eq_canonical(av, bv, depth + 1)
        }
        (RealizedTy::Tuple(xs), RealizedTy::Tuple(ys)) => {
            xs.len() == ys.len()
                && xs
                    .iter()
                    .zip(ys)
                    .all(|(x, y)| realized_eq_canonical(x, y, depth + 1))
        }
        (RealizedTy::Class(ha, xs), RealizedTy::Class(hb, ys)) => {
            ha == hb
                && xs.len() == ys.len()
                && xs
                    .iter()
                    .zip(ys)
                    .all(|(x, y)| realized_eq_canonical(x, y, depth + 1))
        }
        (
            RealizedTy::Function {
                params: pa,
                ret: ra,
                throws: ta,
            },
            RealizedTy::Function {
                params: pb,
                ret: rb,
                throws: tb,
            },
        ) => {
            pa.len() == pb.len()
                && pa.iter().zip(pb).all(|(x, y)| {
                    x.mode == y.mode && realized_eq_canonical(&x.ty, &y.ty, depth + 1)
                })
                && realized_eq_canonical(ra, rb, depth + 1)
                && realized_eq_canonical(ta, tb, depth + 1)
        }
        (RealizedTy::Future(av, ae), RealizedTy::Future(bv, be)) => {
            realized_eq_canonical(av, bv, depth + 1) && realized_eq_canonical(ae, be, depth + 1)
        }
        (RealizedTy::Union(_), _) | (_, RealizedTy::Union(_)) => {
            let (mut am, mut an) = (Vec::new(), false);
            let (mut bm, mut bn) = (Vec::new(), false);
            flatten_realized(a, &mut am, &mut an, depth + 1);
            flatten_realized(b, &mut bm, &mut bn, depth + 1);
            if an != bn || am.len() != bm.len() {
                return false;
            }
            let mut used = vec![false; bm.len()];
            for x in am {
                let Some(pos) = bm
                    .iter()
                    .enumerate()
                    .position(|(i, y)| !used[i] && realized_eq_canonical(x, y, depth + 1))
                else {
                    return false;
                };
                used[pos] = true;
            }
            true
        }
        _ => false,
    }
}

fn handle_kind_of(w: &OSWorker, v: Value) -> HKind {
    match unsafe { value_layout(v) } {
        Some(
            ObjectLayout::Closure
            | ObjectLayout::BoundMethod
            | ObjectLayout::RawFunction
            | ObjectLayout::RealizedFunction
            | ObjectLayout::HostClosure,
        ) => HKind::Function(bex2_runtime::reflect::callable_realized_ty(w, v)),
        Some(ObjectLayout::Future) => HKind::Future(bex2_runtime::reflect::value_concrete_ty(w, v)),
        Some(ObjectLayout::Instance) => {
            let Some(cls) = class_of(v) else {
                return HKind::Other;
            };
            let n_ta = unsafe { *cls.as_ref().type_args() } as usize;
            let mut ta = Vec::with_capacity(n_ta);
            for i in 0..n_ta {
                if let Some(tv) = Worker::instance_type_arg(v, i)
                    && let Some(tp) = Worker::value_as_type(tv)
                {
                    ta.push(unsafe { tp.as_ref().ty.clone() });
                } else {
                    ta.push(RealizedTy::Unknown);
                }
            }
            HKind::Instance(cls.addr().as_ptr() as usize, ta)
        }
        Some(ObjectLayout::RustInstance) => class_of(v).map_or(HKind::Other, |c| {
            HKind::Instance(c.addr().as_ptr() as usize, Vec::new())
        }),
        Some(ObjectLayout::Array) => Worker::list_elem_type(v).map_or(HKind::Other, |tp| {
            HKind::List(unsafe { tp.as_ref().ty.clone() })
        }),
        Some(ObjectLayout::Map) => Worker::map_types(v).map_or(HKind::Other, |(kt, vt)| {
            HKind::Map(unsafe { kt.as_ref().ty.clone() }, unsafe {
                vt.as_ref().ty.clone()
            })
        }),
        Some(ObjectLayout::Tuple) => Worker::tuple_elem_types(v).map_or(HKind::Other, |ts| {
            HKind::Tuple(
                ts.into_iter()
                    .map(|tp| unsafe { tp.as_ref().ty.clone() })
                    .collect(),
            )
        }),
        _ => HKind::Other,
    }
}

fn handle_matches_ty(program: &Program, hk: &HKind, ty: &Ty) -> bool {
    match (hk, ty) {
        (HKind::Instance(c, args), Ty::Class(id)) => {
            *c == class_addr(program, *id) && args.is_empty()
        }
        (HKind::Instance(c, got_args), Ty::Generic(id, want_args)) => {
            *c == class_addr(program, *id)
                && got_args.len() == want_args.len()
                && got_args.iter().zip(want_args).all(|(g, w)| {
                    program
                        .realized(w)
                        .is_some_and(|rw| realized_eq_canonical(g, &rw, 0))
                })
        }
        (HKind::Instance(c, _), Ty::Opaque(id)) => *c == class_addr(program, *id),
        (HKind::List(got_elem), Ty::List(want_elem)) => program
            .realized(want_elem)
            .is_some_and(|w| realized_eq_canonical(got_elem, &w, 0)),
        (HKind::Map(got_k, got_v), Ty::Map(want_k, want_v)) => {
            program
                .realized(want_k)
                .is_some_and(|wk| realized_eq_canonical(got_k, &wk, 0))
                && program
                    .realized(want_v)
                    .is_some_and(|wv| realized_eq_canonical(got_v, &wv, 0))
        }
        (HKind::Tuple(got_items), Ty::Tuple(want_items)) => {
            got_items.len() == want_items.len()
                && got_items.iter().zip(want_items).all(|(g, w)| {
                    program
                        .realized(w)
                        .is_some_and(|rw| realized_eq_canonical(g, &rw, 0))
                })
        }
        (HKind::Function(Some(got)), Ty::Function(_)) => program
            .realized(ty)
            .is_some_and(|want| realized_assignable_to(got, &want, 0)),
        (HKind::Future(Some(got)), Ty::Future(..)) => program
            .realized(ty)
            .is_some_and(|want| realized_assignable_to(got, &want, 0)),
        _ => false,
    }
}

fn enum_by_name(program: &Program, id: TypeId, name: &str) -> Result<u32, String> {
    let TypeKind::Enum { variants } = &program.type_def(id).kind else {
        return Err("not an enum".to_string());
    };
    variants
        .iter()
        .position(|v| v == name)
        .map(|i| i as u32)
        .ok_or_else(|| {
            format!(
                "`{name}` is not a variant of `{}`",
                program.type_def(id).qualified_name
            )
        })
}

#[allow(clippy::cast_precision_loss)]
fn exact_float(i: i64) -> Option<f64> {
    #[allow(clippy::cast_precision_loss)]
    const LIMIT: f64 = 9_223_372_036_854_775_808.0; // 2^63
    let f = i as f64;
    if (-LIMIT..LIMIT).contains(&f) && f as i64 == i {
        Some(f)
    } else {
        None
    }
}

fn twos_complement(neg: bool, mag: &[u64]) -> Vec<u64> {
    let mut m = mag.to_vec();
    while m.last() == Some(&0) {
        m.pop();
    }
    if m.is_empty() {
        return vec![0];
    }
    if !neg {
        if m.last().unwrap() >> 63 != 0 {
            m.push(0);
        }
        return m;
    }
    let mut carry = 1u128;
    for limb in &mut m {
        let sum = u128::from(!*limb) + carry;
        *limb = sum as u64;
        carry = sum >> 64;
    }
    if m.last().unwrap() >> 63 == 0 {
        m.push(u64::MAX);
    }
    m
}

pub fn parse_decimal(s: &str) -> Option<(bool, Vec<u64>)> {
    let (neg, rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut mag: Vec<u64> = Vec::new();
    for b in rest.bytes() {
        let mut carry = u128::from(b - b'0');
        for limb in &mut mag {
            let v = u128::from(*limb) * 10 + carry;
            *limb = v as u64;
            carry = v >> 64;
        }
        if carry != 0 {
            mag.push(carry as u64);
        }
    }
    while mag.last() == Some(&0) {
        mag.pop();
    }
    Some((neg && !mag.is_empty(), mag))
}

pub fn bigint_is_literal(lit: &str, neg: bool, mag: &[u64]) -> bool {
    let Some((lneg, lmag)) = parse_decimal(lit) else {
        return false;
    };
    let mut m = mag;
    while let Some((&0, rest)) = m.split_last() {
        m = rest;
    }
    let neg = neg && !m.is_empty();
    neg == lneg && m == lmag.as_slice()
}

pub fn type_text(program: &Program, ty: &Ty, depth: usize) -> String {
    if depth > 16 {
        return "...".to_string();
    }
    match ty {
        Ty::Int => "int".to_string(),
        Ty::Float => "float".to_string(),
        Ty::String => "string".to_string(),
        Ty::Bool => "bool".to_string(),
        Ty::Null => "null".to_string(),
        Ty::Bytes => "uint8array".to_string(),
        Ty::Bigint => "bigint".to_string(),
        Ty::Never => "never".to_string(),
        Ty::Unknown => "unknown".to_string(),
        Ty::HostValue => "baml.host.Value".to_string(),
        Ty::Type => "type".to_string(),
        Ty::Erased | Ty::TypeParam(_) | Ty::Projection(..) => "erased".to_string(),
        Ty::Class(id) | Ty::Enum(id) | Ty::Opaque(id) => {
            program.type_def(*id).qualified_name.clone()
        }
        Ty::Interface(id, args, assoc) => {
            if args.is_empty() && assoc.is_empty() {
                program.type_def(*id).qualified_name.clone()
            } else {
                let mut parts: Vec<String> = args
                    .iter()
                    .map(|a| type_text(program, a, depth + 1))
                    .collect();
                for (k, v) in assoc {
                    parts.push(format!("{k} = {}", type_text(program, v, depth + 1)));
                }
                format!(
                    "{}<{}>",
                    program.type_def(*id).qualified_name,
                    parts.join(", ")
                )
            }
        }
        Ty::Generic(id, args) => {
            let inner: Vec<_> = args
                .iter()
                .map(|a| type_text(program, a, depth + 1))
                .collect();
            format!(
                "{}<{}>",
                program.type_def(*id).qualified_name,
                inner.join(", ")
            )
        }
        Ty::EnumVariant(id, idx) => {
            let def = program.type_def(*id);
            let vname = match &def.kind {
                TypeKind::Enum { variants } => variants.get(*idx as usize).map(String::as_str),
                _ => None,
            }
            .unwrap_or("?");
            format!("{}.{vname}", def.qualified_name)
        }
        Ty::Literal(Lit::Int(i)) => i.to_string(),
        Ty::Literal(Lit::Float(f)) => f.clone(),
        Ty::Literal(Lit::String(s)) => format!("{s:?}"),
        Ty::Literal(Lit::Bool(b)) => b.to_string(),
        Ty::Literal(Lit::Bigint(s)) => format!("{s}n"),
        Ty::List(e) => format!("{}[]", type_text(program, e, depth + 1)),
        Ty::Map(k, v) => format!(
            "map<{}, {}>",
            type_text(program, k, depth + 1),
            type_text(program, v, depth + 1)
        ),
        Ty::Tuple(ts) => {
            let inner: Vec<_> = ts
                .iter()
                .map(|t| type_text(program, t, depth + 1))
                .collect();
            format!("({})", inner.join(", "))
        }
        Ty::Optional(t) => format!("{}?", type_text(program, t, depth + 1)),
        Ty::Union(ts) => ts
            .iter()
            .map(|t| type_text(program, t, depth + 1))
            .collect::<Vec<_>>()
            .join(" | "),
        Ty::Function(_) => "function".to_string(),
        Ty::Future(v, _) => format!("Future<{}>", type_text(program, v, depth + 1)),
        Ty::Alias(id, _) | Ty::AliasRef(id) => program.aliases[*id as usize].qualified_name.clone(),
    }
}
