//! A read-only walk over accepted bytes that finds what they name without
//! building anything: handles (to pin), host value tokens and host function
//! ids (to report dropped exactly once, README "Host values").
//!
//! It walks bytes by type exactly as the decoder does, and must stay in step
//! with it: same tags, same union rule. The library consumes [`Found`] and
//! [`ScanPlan`]; types are read through `program.rs` only.
//!
//! It touches no BAML memory and needs no worker, so it runs on any thread.
//! It follows the decoder's layout exactly but is lenient where the decoder
//! checks values (a bool byte of 2, an enum index out of range, invalid
//! UTF-8, an unknown handle): it only needs the structure. It stops where
//! the structure itself is broken (a length past the end, an unknown tag, a
//! member index that does not exist), and the ids after that point are not
//! found: the one exception in the counting rule.

use std::collections::HashSet;

use crate::{
    format::{
        ARG_HANDLE, ARG_MIXED, ARG_OMITTED, ARG_PRESENT, FUNCTION_ARG_HOST, MAX_DEPTH, Reader,
        VALUE_HANDLE, VALUE_INLINE, dyn_tag,
    },
    hostfn::{REPLY_HOST_ERROR, REPLY_PANIC, REPLY_RETURNED, REPLY_THREW},
    program::{FnTy, FuncId, Program, Ty, TypeId, TypeKind},
};

/// What a walk found, in byte order. Ids after the point where the bytes
/// stopped parsing are not reported.
#[derive(Default, Debug)]
pub struct Found {
    pub handles: Vec<u64>,
    pub host_values: Vec<u64>,
    pub host_fns: Vec<u64>,
}

impl Found {
    pub fn is_empty(&self) -> bool {
        self.handles.is_empty() && self.host_values.is_empty() && self.host_fns.is_empty()
    }
}

/// The argument bytes of export `func` (a presence byte, then the typed,
/// handle, or mixed form, per parameter). An unknown function has no known
/// layout: nothing.
pub fn export_args(program: &Program, func: FuncId, bytes: &[u8]) -> Found {
    if crate::decode::needs_deep_stack(bytes) {
        return crate::decode::on_deep_stack(|| export_args(program, func, bytes));
    }
    let mut s = Scan::new(program, bytes);
    if let Some(f) = program.function(func) {
        for p in &f.params {
            let ok = match s.r.u8() {
                Ok(ARG_OMITTED) => Ok(()),
                Ok(ARG_PRESENT) => s.typed(&p.ty, 0, false),
                Ok(ARG_HANDLE) => s.handle(),
                Ok(ARG_MIXED) => s.typed(&p.ty, 0, true),
                _ => Err(()),
            };
            if ok.is_err() {
                break;
            }
        }
    }
    s.found
}

/// The argument bytes of a call through a function value of type `fn_ty`
/// (`u32` count, then self-describing values read against the parameters).
pub fn callable_args(program: &Program, fn_ty: &FnTy, bytes: &[u8]) -> Found {
    if crate::decode::needs_deep_stack(bytes) {
        return crate::decode::on_deep_stack(|| callable_args(program, fn_ty, bytes));
    }
    let mut s = Scan::new(program, bytes);
    if let Ok(n) = s.r.u32() {
        for i in 0..n as usize {
            let ty = fn_ty.params.get(i).unwrap_or(&Ty::Unknown);
            if s.dynamic_as(ty, 0).is_err() {
                break;
            }
        }
    }
    s.found
}

/// A host reply with `status` to a host function of type `fn_ty`. An
/// unknown status has no known layout: nothing.
pub fn reply(program: &Program, fn_ty: &FnTy, status: u32, bytes: &[u8]) -> Found {
    reply_mode(program, fn_ty, status, bytes, false)
}

/// Like [`reply`], with explicit `ref_mode` (when `true`, union `MEMBER` arms
/// use mixed value/handle framing).
pub fn reply_mode(
    program: &Program,
    fn_ty: &FnTy,
    status: u32,
    bytes: &[u8],
    ref_mode: bool,
) -> Found {
    if crate::decode::needs_deep_stack(bytes) {
        return crate::decode::on_deep_stack(|| {
            reply_mode(program, fn_ty, status, bytes, ref_mode)
        });
    }
    let mut s = Scan::new(program, bytes);
    s.mixed_member = ref_mode;
    let _ = match status {
        REPLY_RETURNED => s.dynamic_as(&fn_ty.ret, 0),
        REPLY_THREW => s.dynamic_as(&fn_ty.throws, 0),
        REPLY_PANIC => {
            let ok = s.dynamic(0).is_ok() && s.r.remaining() == 0;
            if !ok && bytes.first() == Some(&dyn_tag::INSTANCE) {
                let mut retry = Scan::new(program, bytes);
                retry.output_unions = true;
                if retry.dynamic(0).is_ok() && retry.r.remaining() == 0 {
                    return retry.found;
                }
            }
            Ok(())
        }
        REPLY_HOST_ERROR => match host_callable(program) {
            Some(id) => s.charge(0).and_then(|()| s.class(id, &[], 0, false)),
            None => Ok(()),
        },
        _ => Ok(()),
    };
    s.found
}

/// The type id of `baml.errors.HostCallable`, if the program lists it.
pub fn host_callable(program: &Program) -> Option<TypeId> {
    program
        .types
        .iter()
        .position(|t| t.qualified_name == "baml.errors.HostCallable")
        .map(|i| i as TypeId)
}

/// Whether a listed type is `baml.host.Value`.
pub fn is_host_value_type(program: &Program, id: TypeId) -> bool {
    let t = program.type_def(id);
    matches!(t.kind, TypeKind::HostValue) || t.qualified_name == "baml.host.Value"
}

/// Per export: whether its argument bytes can name a handle, a host value
/// or a host function (so they must be scanned when accepted). Built once
/// per program; calls whose types cannot hold any are not scanned.
pub struct ScanPlan {
    exports: Vec<bool>,
}

impl ScanPlan {
    pub fn new(program: &Program) -> Self {
        Self {
            exports: program
                .functions
                .iter()
                .map(|f| f.params.iter().any(|p| can_hold_ids(program, &p.ty)))
                .collect(),
        }
    }

    /// Whether the argument bytes of `func` need a scan (true for an unknown id).
    pub fn export_needs_scan(&self, func: FuncId) -> bool {
        self.exports.get(func as usize).copied().unwrap_or(true)
    }
}

/// Whether a type `ty` is handle-bearing in mixed mode (`VALUE_INLINE` / `VALUE_HANDLE`).
pub fn is_mixed_handle_bearing(program: &Program, ty: &Ty) -> bool {
    match ty {
        Ty::Class(id) | Ty::Generic(id, _) => {
            !is_host_value_type(program, *id)
                && matches!(program.type_def(*id).kind, TypeKind::Class { .. })
        }
        Ty::List(_) | Ty::Map(_, _) | Ty::Bytes | Ty::String | Ty::Bigint | Ty::Tuple(_) => true,
        _ => false,
    }
}

/// Whether bytes of declared type `ty` can name a handle, a host value or a
/// host function: any handle-bearing type (`Class`, `Generic`, `List`, `Map`,
/// `Bytes`, `String`, `Bigint`, `Tuple`, `Opaque`, `Function`, `Future`),
/// `unknown`, an interface, a host value, or anything holding one.
pub fn can_hold_ids(program: &Program, ty: &Ty) -> bool {
    fn walk(program: &Program, ty: &Ty, seen: &mut HashSet<TypeId>) -> bool {
        match ty {
            Ty::Opaque(_)
            | Ty::Function(_)
            | Ty::Future(..)
            | Ty::Unknown
            | Ty::Erased
            | Ty::Projection(..)
            | Ty::TypeParam(_)
            | Ty::Interface(_)
            | Ty::HostValue
            | Ty::Class(_)
            | Ty::Generic(..)
            | Ty::List(_)
            | Ty::Map(..)
            | Ty::Bytes
            | Ty::String
            | Ty::Bigint
            | Ty::Tuple(_) => true,
            Ty::Optional(t) | Ty::Alias(_, t) => walk(program, t, seen),
            // Its body is walked where the alias is unrolled.
            Ty::AliasRef(_) => false,
            Ty::Union(ts) => ts.iter().any(|t| walk(program, t, seen)),
            _ => false,
        }
    }
    walk(program, ty, &mut HashSet::new())
}

/// `ty` with every `TypeParam(i)` replaced by `args[i]`: the one
/// substitution of the library ([`Program::substitute`]), which normalises
/// as the README's flat rules say (an optional of an optional is one
/// optional, a union that collapses to one member is that member), so the
/// codec and the scanner read an instantiated type exactly as `describe`
/// and derived functions state it.
pub fn substitute(ty: &Ty, args: &[Ty]) -> Ty {
    if args.is_empty() {
        return ty.clone();
    }
    Program::substitute(ty, args)
}

struct Scan<'p, 'a> {
    program: &'p Program,
    r: Reader<'a>,
    found: Found,
    output_unions: bool,
    mixed_member: bool,
}

type Step = Result<(), ()>;

impl<'p, 'a> Scan<'p, 'a> {
    fn new(program: &'p Program, bytes: &'a [u8]) -> Self {
        Self {
            program,
            r: Reader::new(bytes),
            found: Found::default(),
            output_unions: false,
            mixed_member: false,
        }
    }

    /// One value more, at `depth` (the decoder's limits).
    fn charge(&mut self, depth: usize) -> Step {
        if depth >= MAX_DEPTH {
            return Err(());
        }
        self.r.charge().map_err(|_| ())
    }

    fn u8(&mut self) -> Result<u8, ()> {
        self.r.u8().map_err(|_| ())
    }

    fn u32(&mut self) -> Result<u32, ()> {
        self.r.u32().map_err(|_| ())
    }

    fn u64(&mut self) -> Result<u64, ()> {
        self.r.u64().map_err(|_| ())
    }

    fn skip(&mut self, n: usize) -> Step {
        self.r.take(n).map(|_| ()).map_err(|_| ())
    }

    fn blob(&mut self) -> Step {
        self.r.blob().map(|_| ()).map_err(|_| ())
    }

    fn count(&mut self) -> Result<usize, ()> {
        self.r.count().map(|(n, _)| n).map_err(|_| ())
    }

    fn handle(&mut self) -> Step {
        let h = self.u64()?;
        self.found.handles.push(h);
        Ok(())
    }

    fn token(&mut self) -> Step {
        let t = self.u64()?;
        self.found.host_values.push(t);
        Ok(())
    }

    fn host_value(&mut self) -> Step {
        match self.u8()? {
            dyn_tag::HOST_VALUE => self.token(),
            _ => Err(()),
        }
    }

    /// A self-describing value of declared type `ty`: the member form (tag
    /// 16) is taken wherever `ty` is a union of two or more flat members, at
    /// any depth the self-describing form reaches (the decoder's `read_dyn_as`).
    fn dynamic_as(&mut self, ty: &Ty, depth: usize) -> Step {
        match ty {
            Ty::Alias(_, body) => return self.dynamic_as(body, depth),
            Ty::AliasRef(_) => return self.dynamic(depth),
            _ => {}
        }
        let next = self.r.peek_u8();
        let (members, _nullable) = flat_view(ty);
        match ty {
            Ty::Optional(_) | Ty::Union(_) => match members {
                ms @ [_, _, ..] if next == Some(dyn_tag::MEMBER) => {
                    self.charge(depth)?;
                    let _ = self.u8()?;
                    let idx = self.u32()? as usize;
                    let written = *self.program.canonical_order(ms).get(idx).ok_or(())?;
                    self.typed(&ms[written], depth + 1, self.mixed_member)
                }
                [only] if next != Some(dyn_tag::NULL) => self.dynamic_as(only, depth),
                _ => self.dynamic(depth),
            },
            Ty::List(elem) if matches!(next, Some(dyn_tag::LIST | dyn_tag::TUPLE)) => {
                self.charge(depth)?;
                let _ = self.u8()?;
                let n = self.count()?;
                for _ in 0..n {
                    self.dynamic_as(elem, depth + 1)?;
                }
                Ok(())
            }
            Ty::Tuple(items) if matches!(next, Some(dyn_tag::LIST | dyn_tag::TUPLE)) => {
                self.charge(depth)?;
                let _ = self.u8()?;
                let n = self.count()?;
                for i in 0..n {
                    self.dynamic_as(items.get(i).unwrap_or(&Ty::Unknown), depth + 1)?;
                }
                Ok(())
            }
            Ty::Map(k, v) if next == Some(dyn_tag::MAP) => {
                self.charge(depth)?;
                let _ = self.u8()?;
                let n = self.count()?;
                for _ in 0..n {
                    self.dynamic_as(k, depth + 1)?;
                    self.dynamic_as(v, depth + 1)?;
                }
                Ok(())
            }
            _ => self.dynamic(depth),
        }
    }

    /// A self-describing value.
    fn dynamic(&mut self, depth: usize) -> Step {
        self.charge(depth)?;
        match self.u8()? {
            dyn_tag::NULL => Ok(()),
            dyn_tag::BOOL => self.skip(1),
            dyn_tag::INT | dyn_tag::FLOAT => self.skip(8),
            dyn_tag::STRING | dyn_tag::BYTES => self.blob(),
            dyn_tag::BIGINT => {
                self.skip(1)?;
                self.blob()
            }
            dyn_tag::LIST | dyn_tag::TUPLE => {
                let n = self.count()?;
                for _ in 0..n {
                    self.dynamic(depth + 1)?;
                }
                Ok(())
            }
            dyn_tag::MAP => {
                let n = self.count()?;
                for _ in 0..n {
                    self.dynamic(depth + 1)?;
                    self.dynamic(depth + 1)?;
                }
                Ok(())
            }
            dyn_tag::INSTANCE => {
                let id = self.u32()?;
                if id as usize >= self.program.types.len() {
                    return Err(());
                }
                if is_host_value_type(self.program, id) {
                    return Err(());
                }
                match self.program.type_def(id).kind {
                    TypeKind::Class { .. } | TypeKind::Opaque => self.class(id, &[], depth, false),
                    _ => Err(()),
                }
            }
            dyn_tag::ENUM => self.skip(8),
            dyn_tag::HANDLE => {
                self.handle()?;
                self.skip(1)
            }
            dyn_tag::REF_HANDLE => {
                self.handle()?;
                self.skip(5)
            }
            dyn_tag::HOST_FUNCTION => {
                let id = self.u64()?;
                self.found.host_fns.push(id);
                Ok(())
            }
            dyn_tag::HOST_VALUE => self.token(),
            dyn_tag::TYPE => self.blob(),
            // Library → host only, or only in a typed union position.
            _ => Err(()),
        }
    }

    /// The typed form of an instance of listed type `id` (its value already
    /// charged), with type arguments `args` for a generic class.
    fn class(&mut self, id: TypeId, args: &[Ty], depth: usize, mixed: bool) -> Step {
        if is_host_value_type(self.program, id) {
            return self.host_value();
        }
        match &self.program.type_def(id).kind {
            TypeKind::Opaque => self.handle(),
            TypeKind::Class { fields } => {
                for f in fields {
                    let fty = substitute(&f.ty, args);
                    self.typed(&fty, depth + 1, mixed)?;
                }
                Ok(())
            }
            TypeKind::HostValue => self.host_value(),
            _ => Err(()),
        }
    }

    /// A value of declared type `ty` in the typed (or mixed) form (host → library).
    fn typed(&mut self, ty: &Ty, depth: usize, mixed: bool) -> Step {
        match ty {
            Ty::Alias(_, body) => return self.typed(body, depth, mixed),
            Ty::AliasRef(_) => return self.dynamic(depth),
            Ty::Unknown | Ty::Interface(_) | Ty::Erased | Ty::Projection(..) | Ty::TypeParam(_) => {
                return self.dynamic(depth);
            }
            Ty::Optional(_) | Ty::Union(_) => {
                if depth >= MAX_DEPTH {
                    return Err(());
                }
                let (members, nullable) = flat_view(ty);
                if members.is_empty() {
                    return Ok(());
                }
                if nullable && !self.r.present().map_err(|_| ())? {
                    return Ok(());
                }
                if let [only] = members {
                    return self.typed(only, depth + 1, mixed);
                }
                if self.output_unions {
                    self.charge(depth)?;
                    let idx = self.u32()? as usize;
                    let written = *self.program.canonical_order(members).get(idx).ok_or(())?;
                    return self.typed(&members[written], depth + 1, mixed);
                }
                if self.r.peek_u8() == Some(dyn_tag::MEMBER) {
                    self.charge(depth)?;
                    let _ = self.u8()?;
                    let idx = self.u32()? as usize;
                    let written = *self.program.canonical_order(members).get(idx).ok_or(())?;
                    return self.typed(&members[written], depth + 1, mixed);
                }
                return self.dynamic(depth);
            }
            _ => {}
        }
        self.charge(depth)?;
        if mixed && is_mixed_handle_bearing(self.program, ty) {
            match self.u8()? {
                VALUE_HANDLE => return self.handle(),
                VALUE_INLINE => {}
                _ => return Err(()),
            }
        }
        match ty {
            Ty::Int | Ty::Float => self.skip(8),
            Ty::Bool => self.skip(1),
            Ty::Literal(crate::program::Lit::Bigint(_)) | Ty::Bigint => {
                self.skip(1)?;
                self.blob()
            }
            Ty::Null | Ty::Literal(_) => Ok(()),
            Ty::String | Ty::Bytes => self.blob(),
            Ty::Class(id) => self.class(*id, &[], depth, mixed),
            Ty::Generic(id, args) => self.class(*id, args, depth, mixed),
            Ty::Opaque(id) => {
                if is_host_value_type(self.program, *id) {
                    self.host_value()
                } else {
                    self.handle()
                }
            }
            Ty::HostValue => self.host_value(),
            Ty::Enum(_) | Ty::EnumVariant(..) => self.skip(4),
            Ty::List(elem) => {
                let n = self.count()?;
                for _ in 0..n {
                    self.typed(elem, depth + 1, mixed)?;
                }
                Ok(())
            }
            Ty::Map(k, v) => {
                let n = self.count()?;
                for _ in 0..n {
                    self.typed(k, depth + 1, mixed)?;
                    self.typed(v, depth + 1, mixed)?;
                }
                Ok(())
            }
            Ty::Tuple(items) => {
                for it in items {
                    self.typed(it, depth + 1, mixed)?;
                }
                Ok(())
            }
            Ty::Function(_) => {
                let kind = self.u8()?;
                let id = self.u64()?;
                if kind == FUNCTION_ARG_HOST {
                    self.found.host_fns.push(id);
                } else {
                    self.found.handles.push(id);
                }
                Ok(())
            }
            Ty::Future(..) => self.handle(),
            // A `reflect.Type` value: its description, no ids.
            Ty::Type => self.blob(),
            _ => Err(()),
        }
    }
}

/// The flat members of a declared type and whether null is in it (the
/// README's flat view; `Ty` is already flat, so this only unwraps one
/// optional).
pub fn flat_view(ty: &Ty) -> (&[Ty], bool) {
    match ty {
        Ty::Optional(inner) => match &**inner {
            Ty::Union(ms) => (ms.as_slice(), true),
            other => (std::slice::from_ref(other), true),
        },
        Ty::Union(ms) => (ms.as_slice(), false),
        Ty::Null => (&[], true),
        other => (std::slice::from_ref(other), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The scanner's substitution is the library's: one presence byte for
    /// `T?` with T = `int?`, a collapsed union for `T | int` with T = `int`.
    #[test]
    fn substitution_normalises_like_the_type_model() {
        let opt = |t: Ty| Ty::Optional(Box::new(t));
        let t = opt(Ty::TypeParam(0));
        assert_eq!(substitute(&t, &[opt(Ty::Int)]), opt(Ty::Int));
        let u = Ty::Union(vec![Ty::TypeParam(0), Ty::Int]);
        assert_eq!(substitute(&u, &[Ty::Int]), Ty::Int);
        let l = Ty::List(Box::new(Ty::TypeParam(0)));
        let union = Ty::Union(vec![Ty::Int, Ty::String]);
        assert_eq!(
            substitute(&l, std::slice::from_ref(&union)),
            Ty::List(Box::new(union))
        );
        for ty in [t, u, l] {
            for arg in [opt(Ty::Int), Ty::Int, opt(opt(Ty::String))] {
                assert_eq!(
                    substitute(&ty, std::slice::from_ref(&arg)),
                    Program::substitute(&ty, &[arg])
                );
            }
        }
    }
}
