//! Finds the host value tokens (and host function ids) in bytes the library
//! accepted but does not
//! decode (or stopped decoding): a host reply dropped because its call was
//! cancelled, arguments of a call that never started, the rest of bytes the
//! decoder refused. Every such token is then reported dropped, so the host's
//! count for it balances (see the crate README, "Host values").
//!
//! A read-only walk of the bytes against the declared types: it builds
//! nothing, touches no BAML memory and needs no worker, so it runs on any
//! thread. It follows the decoder's layout exactly but is lenient where the
//! decoder checks values (a bool byte of 2, an enum index out of range,
//! invalid UTF-8, an unknown handle): it only needs the structure. It stops
//! where the structure itself is broken (a length past the end, an unknown
//! tag, a member index that does not exist), and the tokens after that
//! point are not found: the one exception in the counting rule.

use bex2_heap_types::object::{ClassObject, TypeKind, TypeObject};

use crate::{
    format::{ARG_OMITTED, ARG_PRESENT, FUNCTION_ARG_HOST, MAX_DEPTH, Reader, dyn_tag},
    program::{Program, class_fields, flatten, is_host_value_class, is_opaque_class, type_args},
};

/// Reply statuses (see `hostfn`).
const REPLY_RETURNED: u32 = 0;
const REPLY_THREW: u32 = 1;
const REPLY_HOST_ERROR: u32 = 2;
const REPLY_PANIC: u32 = 3;

/// The tokens in a host reply with status `status`, in byte order. `ty` is
/// the declared type the value is read against (the result type for status
/// 0, the throws type for 1; null when not known). An unknown status has no
/// known layout: none.
pub fn reply_tokens(program: &Program, status: u32, ty: *const TypeObject, bytes: &[u8]) -> Found {
    let mut s = Scan::new(program, bytes);
    let _ = match status {
        REPLY_RETURNED | REPLY_THREW => s.dynamic_as(ty, 0),
        REPLY_PANIC => s.dynamic(0),
        REPLY_HOST_ERROR if !program.host_callable.is_null() => {
            s.charge(0).and_then(|()| s.class(program.host_callable, 0))
        }
        _ => Ok(()),
    };
    Found {
        tokens: s.tokens,
        fns: s.fns,
        handles: s.handles,
    }
}

/// The tokens in the argument bytes of exported function `func_id` (a
/// presence byte, then the typed form, per parameter). An unknown function
/// has no known layout: none.
pub fn export_arg_tokens(program: &Program, func_id: u32, bytes: &[u8]) -> Found {
    let mut s = Scan::new(program, bytes);
    if let Some(f) = program.func(func_id) {
        for p in Program::params(f) {
            let ok = match s.r.u8() {
                Ok(ARG_OMITTED) => Ok(()),
                Ok(ARG_PRESENT) => s.typed(p.ty, 0),
                _ => Err(()),
            };
            if ok.is_err() {
                break;
            }
        }
    }
    Found {
        tokens: s.tokens,
        fns: s.fns,
        handles: s.handles,
    }
}

/// The tokens in the arguments of a call through a function value (`u32`
/// count, then self-describing values, read against `params` when known).
pub fn callable_arg_tokens(
    program: &Program,
    params: Option<&[*const TypeObject]>,
    bytes: &[u8],
) -> Found {
    let mut s = Scan::new(program, bytes);
    if let Ok(n) = s.r.u32() {
        for i in 0..n as usize {
            let ty = params
                .and_then(|p| p.get(i).copied())
                .unwrap_or(std::ptr::null());
            if s.dynamic_as(ty, 0).is_err() {
                break;
            }
        }
    }
    Found {
        tokens: s.tokens,
        fns: s.fns,
        handles: s.handles,
    }
}

/// What a scan found, each in byte order: host value tokens and host
/// function ids.
#[derive(Default)]
pub struct Found {
    pub tokens: Vec<u64>,
    pub fns: Vec<u64>,
    /// Handle ids (any kind), so the library can pin them while it holds
    /// the bytes.
    pub handles: Vec<u64>,
}

struct Scan<'p, 'a> {
    program: &'p Program,
    r: Reader<'a>,
    tokens: Vec<u64>,
    fns: Vec<u64>,
    handles: Vec<u64>,
}

type Step = Result<(), ()>;

impl<'p, 'a> Scan<'p, 'a> {
    fn new(program: &'p Program, bytes: &'a [u8]) -> Self {
        Self {
            program,
            r: Reader::new(bytes),
            tokens: Vec::new(),
            fns: Vec::new(),
            handles: Vec::new(),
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
        let h = self.r.u64().map_err(|_| ())?;
        self.handles.push(h);
        Ok(())
    }

    fn token(&mut self) -> Step {
        let t = self.r.u64().map_err(|_| ())?;
        self.tokens.push(t);
        Ok(())
    }

    /// A self-describing value of declared type `ty`: the member form (tag
    /// 16) is taken wherever `ty` is a union of two or more flat members, at
    /// any depth the self-describing form reaches (the decoder's
    /// `read_dyn_as`).
    fn dynamic_as(&mut self, ty: *const TypeObject, depth: usize) -> Step {
        // SAFETY: a non-null type pointer is a static type object.
        let Some(t) = (unsafe { ty.as_ref() }) else {
            return self.dynamic(depth);
        };
        let next = self.r.peek_u8();
        match t.kind {
            TypeKind::Optional | TypeKind::Union => {
                let flat = flatten(t);
                match flat.members.as_slice() {
                    ms @ [_, _, ..] if next == Some(dyn_tag::MEMBER) => {
                        self.charge(depth)?;
                        let _ = self.u8()?;
                        let idx = self.u32()? as usize;
                        let member = ms.get(idx).copied().ok_or(())?;
                        self.typed(member, depth + 1)
                    }
                    [only] if next != Some(dyn_tag::NULL) => self.dynamic_as(*only, depth),
                    _ => self.dynamic(depth),
                }
            }
            TypeKind::Array | TypeKind::Tuple
                if matches!(next, Some(dyn_tag::LIST | dyn_tag::TUPLE)) =>
            {
                self.charge(depth)?;
                let _ = self.u8()?;
                let types = type_args(t);
                let n = self.count()?;
                for i in 0..n {
                    let ty = if t.kind == TypeKind::Array {
                        types.first().copied()
                    } else {
                        types.get(i).copied()
                    };
                    self.dynamic_as(ty.unwrap_or(std::ptr::null()), depth + 1)?;
                }
                Ok(())
            }
            TypeKind::Map if next == Some(dyn_tag::MAP) => {
                self.charge(depth)?;
                let _ = self.u8()?;
                let types = type_args(t);
                let k = types.first().copied().unwrap_or(std::ptr::null());
                let v = types.get(1).copied().unwrap_or(std::ptr::null());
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
                let class = self.program.class_of(id).ok_or(())?;
                // SAFETY: a static class object of the program.
                if unsafe { (*class).is_enum } != 0 || is_host_value_class(class) {
                    return Err(());
                }
                self.class(class, depth)
            }
            dyn_tag::ENUM => self.skip(8),
            dyn_tag::HANDLE => {
                self.handle()?;
                self.skip(1)
            }
            dyn_tag::HOST_FUNCTION => {
                let id = self.r.u64().map_err(|_| ())?;
                self.fns.push(id);
                Ok(())
            }
            dyn_tag::HOST_VALUE => self.token(),
            // Library → host only, or only in a typed union position.
            _ => Err(()),
        }
    }

    /// The typed form of an instance of `class` (its value already charged).
    fn class(&mut self, class: *const ClassObject, depth: usize) -> Step {
        if class.is_null() {
            return Err(());
        }
        if is_host_value_class(class) {
            return match self.u8()? {
                dyn_tag::HOST_VALUE => self.token(),
                _ => Err(()),
            };
        }
        // SAFETY: a static class object of the program.
        let cls = unsafe { &*class };
        if is_opaque_class(cls) {
            return self.handle();
        }
        for fd in class_fields(cls) {
            self.typed(fd.ty, depth + 1)?;
        }
        Ok(())
    }

    /// A value of static type `ty` in the typed form (host → library).
    fn typed(&mut self, ty: *const TypeObject, depth: usize) -> Step {
        // SAFETY: a non-null type pointer is a static type object.
        let Some(t) = (unsafe { ty.as_ref() }) else {
            return self.dynamic(depth);
        };
        match t.kind {
            TypeKind::Unknown | TypeKind::Interface => return self.dynamic(depth),
            TypeKind::Optional | TypeKind::Union => {
                if depth >= MAX_DEPTH {
                    return Err(());
                }
                let flat = flatten(t);
                if flat.members.is_empty() {
                    return Ok(());
                }
                if flat.nullable && !self.r.present().map_err(|_| ())? {
                    return Ok(());
                }
                if let [only] = flat.members.as_slice() {
                    return self.typed(*only, depth + 1);
                }
                if self.r.peek_u8() == Some(dyn_tag::MEMBER) {
                    self.charge(depth)?;
                    let _ = self.u8()?;
                    let idx = self.u32()? as usize;
                    let member = flat.members.as_slice().get(idx).copied().ok_or(())?;
                    return self.typed(member, depth + 1);
                }
                return self.dynamic(depth);
            }
            _ => {}
        }
        self.charge(depth)?;
        match t.kind {
            TypeKind::Int | TypeKind::Float => self.skip(8),
            TypeKind::Bool => self.skip(1),
            TypeKind::Null
            | TypeKind::LiteralInt
            | TypeKind::LiteralBool
            | TypeKind::LiteralFloat
            | TypeKind::LiteralString => Ok(()),
            TypeKind::String | TypeKind::Bytes => self.blob(),
            TypeKind::Bigint => {
                self.skip(1)?;
                self.blob()
            }
            TypeKind::Class => self.class(t.class, depth),
            TypeKind::Enum => self.skip(4),
            TypeKind::Array => {
                let elem = type_args(t).first().copied().unwrap_or(std::ptr::null());
                let n = self.count()?;
                for _ in 0..n {
                    self.typed(elem, depth + 1)?;
                }
                Ok(())
            }
            TypeKind::Map => {
                let args = type_args(t);
                let k = args.first().copied().unwrap_or(std::ptr::null());
                let v = args.get(1).copied().unwrap_or(std::ptr::null());
                let n = self.count()?;
                for _ in 0..n {
                    self.typed(k, depth + 1)?;
                    self.typed(v, depth + 1)?;
                }
                Ok(())
            }
            TypeKind::Tuple => {
                for &it in type_args(t) {
                    self.typed(it, depth + 1)?;
                }
                Ok(())
            }
            TypeKind::Function => {
                let kind = self.u8()?;
                let id = self.r.u64().map_err(|_| ())?;
                if kind == FUNCTION_ARG_HOST {
                    self.fns.push(id);
                } else {
                    self.handles.push(id);
                }
                Ok(())
            }
            TypeKind::Future => self.handle(),
            TypeKind::Type
            | TypeKind::Never
            | TypeKind::Unknown
            | TypeKind::Interface
            | TypeKind::Optional
            | TypeKind::Union => Err(()),
        }
    }
}
