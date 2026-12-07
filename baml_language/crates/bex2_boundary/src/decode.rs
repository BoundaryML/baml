//! Bytes → BAML values (host to library).
//!
//! **Seam (frozen for phase 1).** Track C owns this file. The library calls
//! only [`decode_arguments`], [`decode_callable_arguments`] and
//! [`decode_reply`]; everything below them is track C's to replace.
//!
//! Heap access goes through `baml_native_rt` (`__glue` allocation and root
//! functions, with the worker as its `BamlCtx`) plus read-only object
//! layouts of `bex2_heap_types`. Every value made here stays on the
//! worker's root stack until the whole argument list is built.
//!
//! Skeleton coverage: null, bool, int, float, string, bytes, classes,
//! enums, lists, maps, tuples, optionals, unions (tag 16, or a
//! self-describing scalar or instance that names one member), host
//! functions (kind 1). The rest returns a refusal naming the gap.

use baml_native_rt::__glue as glue;
use bex2_heap_types::Value;

use crate::{
    engine::Cx,
    format::{ARG_OMITTED, ARG_PRESENT, FUNCTION_ARG_HOST, MAX_DEPTH, Reader, dyn_tag},
    handles::HandleTable,
    program::{FnTy, FuncId, Program, RuntimeType, Ty, TypeKind},
};

/// What every decode of one call reads: the program, the handle table,
/// and the call the bytes belong to (host closures and host values made
/// from them record it, for host calls and drop events).
pub struct Inputs<'a> {
    pub program: &'a Program,
    pub handles: &'a HandleTable,
    pub call: u64,
}

/// What a host function's reply turned into.
pub enum Reply {
    /// Return this value to BAML code.
    Returned(Value),
    /// Throw this value in BAML code (a panic when `Value::is_panic`).
    Threw(Value),
}

/// Decodes the argument bytes of export `func` into `args` (one slot per
/// parameter, `Value::OMITTED` where omitted). The values are written to
/// `args` with no allocation after the last one.
pub fn decode_arguments(
    inputs: &Inputs<'_>,
    cx: &mut Cx,
    func: FuncId,
    bytes: &[u8],
    args: &mut Vec<Value>,
) -> Result<(), String> {
    let program = inputs.program;
    let f = program
        .function(func)
        .ok_or_else(|| format!("unknown function id {func}"))?;
    let ctx = cx.ctx();
    let mark = glue::root_mark(ctx);
    let mut d = Decoder { inputs, cx };
    let mut r = Reader::new(bytes);
    let mut slots = Vec::with_capacity(f.params.len());
    let result = (|| {
        for p in &f.params {
            match r.u8()? {
                ARG_PRESENT => {
                    let v = d.typed(&mut r, &p.ty, 0)?;
                    slots.push(Some(glue::push_root_raw(ctx, v)));
                }
                ARG_OMITTED if p.has_default => slots.push(None),
                ARG_OMITTED => return Err(format!("argument `{}` has no default", p.name)),
                other => return Err(format!("bad presence byte {other} for `{}`", p.name)),
            }
        }
        if r.remaining() != 0 {
            return Err(format!(
                "{} bytes left after the last argument",
                r.remaining()
            ));
        }
        Ok(())
    })();
    if result.is_ok() {
        args.clear();
        args.extend(slots.iter().map(|s| match s {
            Some(slot) => glue::get_root_raw(ctx, *slot),
            None => Value::OMITTED,
        }));
    }
    glue::pop_roots_to(ctx, mark);
    result
}

/// Decodes the arguments of a call through a function value (target kind
/// 1): a `u32` count, then self-describing values checked against `fn_ty`.
pub fn decode_callable_arguments(
    _inputs: &Inputs<'_>,
    _cx: &mut Cx,
    _fn_ty: &FnTy,
    _bytes: &[u8],
    _args: &mut Vec<Value>,
) -> Result<(), String> {
    Err("calls through a function value are not in the phase 0 skeleton".to_string())
}

/// Decodes a host function's reply (`status`, `bytes`) against the
/// function type BAML code declared.
pub fn decode_reply(
    inputs: &Inputs<'_>,
    cx: &mut Cx,
    fn_ty: &FnTy,
    status: u32,
    bytes: &[u8],
) -> Result<Reply, String> {
    let mut d = Decoder { inputs, cx };
    let mut r = Reader::new(bytes);
    let v = match status {
        crate::hostfn::REPLY_RETURNED => Reply::Returned(d.dyn_as(&mut r, &fn_ty.ret, 0)?),
        crate::hostfn::REPLY_THREW => Reply::Threw(d.dyn_as(&mut r, &fn_ty.throws, 0)?),
        other => {
            return Err(format!(
                "reply status {other} is not in the phase 0 skeleton"
            ));
        }
    };
    if r.remaining() != 0 {
        return Err(format!(
            "{} bytes left after the reply value",
            r.remaining()
        ));
    }
    Ok(v)
}

struct Decoder<'p, 'c> {
    inputs: &'p Inputs<'p>,
    cx: &'c mut Cx,
}

impl Decoder<'_, '_> {
    fn ctx(&self) -> *mut baml_native_rt::BamlCtx {
        self.cx.ctx()
    }

    /// One value in its typed form.
    fn typed(&mut self, r: &mut Reader<'_>, ty: &Ty, depth: usize) -> Result<Value, String> {
        if depth > MAX_DEPTH {
            return Err("value nested deeper than 256 levels".to_string());
        }
        r.charge()?;
        Ok(match ty {
            Ty::Null | Ty::Literal(_) => Self::literal(ty),
            Ty::Bool => Value::boolean(r.bool()?),
            Ty::Int => Value::int(r.i64()?),
            Ty::Float => Value::float(r.f64()?),
            Ty::String => {
                let s = r.str()?;
                let mut out = Value::NULL;
                // SAFETY: the worker of this call.
                unsafe {
                    baml_native_rt_alloc_string(self.ctx(), s.as_ptr(), s.len(), &raw mut out);
                };
                out
            }
            Ty::Bytes => {
                let b = r.blob()?;
                let mut out = Value::NULL;
                unsafe {
                    baml_native_rt_alloc_bytes(self.ctx(), b.as_ptr(), b.len(), &raw mut out);
                };
                out
            }
            Ty::Class(id) => {
                let fields = self.inputs.program.fields(*id);
                let ctx = self.ctx();
                let mark = glue::root_mark(ctx);
                let mut slots = Vec::with_capacity(fields.len());
                for f in fields {
                    let v = self.typed(r, &f.ty, depth + 1)?;
                    slots.push(glue::push_root_raw(ctx, v));
                }
                let vals: Vec<Value> = slots.iter().map(|s| glue::get_root_raw(ctx, *s)).collect();
                let RuntimeType::Class(class) = self.inputs.program.type_def(*id).runtime else {
                    glue::pop_roots_to(ctx, mark);
                    return Err("class without a run-time object".to_string());
                };
                let v = glue::alloc_instance_by_class(ctx, class.addr().as_ptr().cast(), &vals);
                glue::pop_roots_to(ctx, mark);
                v
            }
            Ty::Enum(id) => {
                let idx = r.u32()?;
                let def = self.inputs.program.type_def(*id);
                let n = match &def.kind {
                    TypeKind::Enum { variants } => variants.len(),
                    _ => 0,
                };
                if idx as usize >= n {
                    return Err(format!(
                        "variant {idx} out of range for `{}`",
                        def.qualified_name
                    ));
                }
                let RuntimeType::Enum(en) = def.runtime else {
                    return Err("enum without a run-time object".to_string());
                };
                glue::alloc_enum_by_ptr(en.addr().as_ptr().cast(), i64::from(idx))
            }
            Ty::List(elem) => {
                let (n, _) = r.count()?;
                let ctx = self.ctx();
                let mark = glue::root_mark(ctx);
                let mut slots = Vec::with_capacity(n.min(r.remaining() + 1));
                for _ in 0..n {
                    let v = self.typed(r, elem, depth + 1)?;
                    slots.push(glue::push_root_raw(ctx, v));
                }
                let vals: Vec<Value> = slots.iter().map(|s| glue::get_root_raw(ctx, *s)).collect();
                let mut out = Value::NULL;
                unsafe { baml_native_rt_alloc_array(ctx, vals.as_ptr(), vals.len(), &raw mut out) };
                glue::pop_roots_to(ctx, mark);
                out
            }
            Ty::Map(k, v) => {
                let (n, _) = r.count()?;
                let ctx = self.ctx();
                let mark = glue::root_mark(ctx);
                let mut slots = Vec::new();
                for _ in 0..n {
                    let kv = self.typed(r, k, depth + 1)?;
                    let ks = glue::push_root_raw(ctx, kv);
                    let vv = self.typed(r, v, depth + 1)?;
                    let vs = glue::push_root_raw(ctx, vv);
                    slots.push((ks, vs));
                }
                let keys: Vec<Value> = slots.iter().map(|s| glue::get_root_raw(ctx, s.0)).collect();
                let vals: Vec<Value> = slots.iter().map(|s| glue::get_root_raw(ctx, s.1)).collect();
                let mut out = Value::NULL;
                unsafe {
                    baml_native_rt_alloc_map(
                        ctx,
                        keys.as_ptr(),
                        vals.as_ptr(),
                        keys.len(),
                        &raw mut out,
                    );
                };
                glue::pop_roots_to(ctx, mark);
                out
            }
            Ty::Tuple(items) => {
                let ctx = self.ctx();
                let mark = glue::root_mark(ctx);
                let mut slots = Vec::with_capacity(items.len());
                for t in items {
                    let v = self.typed(r, t, depth + 1)?;
                    slots.push(glue::push_root_raw(ctx, v));
                }
                let vals: Vec<Value> = slots.iter().map(|s| glue::get_root_raw(ctx, *s)).collect();
                let v = glue::alloc_tuple(ctx, &vals);
                glue::pop_roots_to(ctx, mark);
                v
            }
            Ty::Optional(inner) => {
                if r.present()? {
                    self.typed(r, inner, depth + 1)?
                } else {
                    Value::NULL
                }
            }
            Ty::Union(members) => self.union(r, members, depth)?,
            Ty::Function(fn_ty) => match r.u8()? {
                FUNCTION_ARG_HOST => {
                    let id = r.u64()?;
                    crate::hostfn::new_host_closure(self.cx, self.inputs.call, id, fn_ty)?
                }
                _ => return Err("function handles are not in the phase 0 skeleton".to_string()),
            },
            Ty::Unknown => self.dyn_any(r, depth)?,
            other => return Err(format!("type {other:?} is not in the phase 0 skeleton")),
        })
    }

    fn literal(ty: &Ty) -> Value {
        match ty {
            Ty::Literal(crate::program::Lit::Int(i)) => Value::int(*i),
            Ty::Literal(crate::program::Lit::Bool(b)) => Value::boolean(*b),
            _ => Value::NULL,
        }
    }

    /// A union in a typed position: tag 16 and a member, or a
    /// self-describing value that names exactly one member.
    fn union(&mut self, r: &mut Reader<'_>, members: &[Ty], depth: usize) -> Result<Value, String> {
        let tag = r.peek_u8().ok_or("truncated union value")?;
        if tag == dyn_tag::MEMBER {
            r.u8()?;
            let idx = r.u32()? as usize;
            let m = members.get(idx).ok_or("union member index out of range")?;
            return self.typed(r, m, depth + 1);
        }
        let want = match tag {
            dyn_tag::BOOL => Ty::Bool,
            dyn_tag::INT => Ty::Int,
            dyn_tag::FLOAT => Ty::Float,
            dyn_tag::STRING => Ty::String,
            dyn_tag::BYTES => Ty::Bytes,
            _ => return Err("union value: send tag 16 (member form)".to_string()),
        };
        if !members.contains(&want) {
            return Err(format!("no union member takes a {want:?}"));
        }
        r.u8()?;
        self.typed(r, &want, depth + 1)
    }

    /// A self-describing value read against a declared type.
    fn dyn_as(&mut self, r: &mut Reader<'_>, ty: &Ty, depth: usize) -> Result<Value, String> {
        match ty {
            Ty::Union(members) => self.union(r, members, depth),
            Ty::Unknown | Ty::Erased => self.dyn_any(r, depth),
            Ty::Optional(inner) => {
                if r.peek_u8() == Some(dyn_tag::NULL) {
                    r.u8()?;
                    Ok(Value::NULL)
                } else {
                    self.dyn_as(r, inner, depth + 1)
                }
            }
            other => {
                let tag = r.u8()?;
                let ok = matches!(
                    (tag, other),
                    (dyn_tag::NULL, Ty::Null)
                        | (dyn_tag::BOOL, Ty::Bool)
                        | (dyn_tag::INT, Ty::Int)
                        | (dyn_tag::FLOAT, Ty::Float)
                        | (dyn_tag::STRING, Ty::String)
                        | (dyn_tag::BYTES, Ty::Bytes)
                );
                if !ok {
                    return Err(format!("tag {tag} does not fit {other:?}"));
                }
                self.typed(r, other, depth + 1)
            }
        }
    }

    fn dyn_any(&mut self, r: &mut Reader<'_>, depth: usize) -> Result<Value, String> {
        let tag = r.u8()?;
        let ty = match tag {
            dyn_tag::NULL => return Ok(Value::NULL),
            dyn_tag::BOOL => Ty::Bool,
            dyn_tag::INT => Ty::Int,
            dyn_tag::FLOAT => Ty::Float,
            dyn_tag::STRING => Ty::String,
            dyn_tag::BYTES => Ty::Bytes,
            other => {
                return Err(format!(
                    "self-describing tag {other} is not in the phase 0 skeleton"
                ));
            }
        };
        self.typed(r, &ty, depth + 1)
    }
}

// The allocation functions `bex2_runtime` exports for `baml_native_rt`
// (its own `ffi` module is private; the symbols are the public contract).
#[allow(improper_ctypes)]
unsafe extern "C" {
    fn baml_native_rt_alloc_string(
        ctx: *mut baml_native_rt::BamlCtx,
        p: *const u8,
        n: usize,
        out: *mut Value,
    );
    fn baml_native_rt_alloc_bytes(
        ctx: *mut baml_native_rt::BamlCtx,
        p: *const u8,
        n: usize,
        out: *mut Value,
    );
    fn baml_native_rt_alloc_array(
        ctx: *mut baml_native_rt::BamlCtx,
        e: *const Value,
        n: usize,
        out: *mut Value,
    );
    fn baml_native_rt_alloc_map(
        ctx: *mut baml_native_rt::BamlCtx,
        k: *const Value,
        v: *const Value,
        n: usize,
        out: *mut Value,
    );
}
