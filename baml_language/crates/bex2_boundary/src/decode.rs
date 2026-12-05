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

use std::{ptr, sync::Arc};

use bex2_heap::OSWorker;
use bex2_heap_types::{
    exports::{ExportedFunc, FnSig},
    object::{ClassObject, FieldDesc, InstanceObject, TypeKind, TypeObject},
    value::{Value, atomic_store_value_pub, tag},
};
use bex2_runtime::ops::{array_push, is_type, map_set};

use crate::{
    format::{
        ARG_OMITTED, ARG_PRESENT, FUNCTION_ARG_HANDLE, FUNCTION_ARG_HOST, MAX_DEPTH, Reader,
        dyn_tag, handle_kind,
    },
    handles::{Accepted, HandleTable, Origin},
    hostvalue::{new_host_value, report_unkept, report_unkept_fn},
    library::EventSink,
    program::{
        Program, bigint_is_literal, bigint_literal, class_fields, class_name, enum_variants,
        flatten, is_erased, is_host_value_class, is_opaque_class, sig_params, static_str,
        type_args,
    },
    scan,
};

/// Decodes the argument bytes of exported function `func_id` into
/// `args[0..param_count]`.
///
/// Each parameter is preceded by a presence byte: [`ARG_PRESENT`] then the
/// value, or [`ARG_OMITTED`] (only for a parameter with a default).
///
/// # Safety
/// `args` must point to `param_count` GC-scanned slots, and `worker` must be
/// a registered `RUNNING_BAML` worker outside any task.
pub unsafe fn decode_arguments(
    program: &Program,
    handles: &HandleTable,
    host: &HostCtx,
    worker: &mut OSWorker,
    func_id: u32,
    bytes: &[u8],
    args: *mut Value,
) -> Result<(), String> {
    let func: &'static ExportedFunc = program
        .func(func_id)
        .ok_or_else(|| format!("no function with id {func_id}"))?;
    let mut d = Decoder::new(
        program,
        handles,
        host,
        true,
        worker,
        bytes,
        Shape::Export(func_id),
    );
    // SAFETY: forwarded contract.
    let r = unsafe { d.arguments(func_id, func, args) };
    d.report_unkept_tokens(r.is_err());
    r
}

impl Decoder<'_, '_, '_> {
    /// The body of [`decode_arguments`].
    unsafe fn arguments(
        &mut self,
        func_id: u32,
        func: &'static ExportedFunc,
        args: *mut Value,
    ) -> Result<(), String> {
        let program = self.program;
        let info = program.info(func_id);
        let d = self;
        for (i, p) in Program::params(func).iter().enumerate() {
            // What a function value or future passed here must have been issued as.
            d.param = Origin {
                type_hash: info.param_hashes.get(i).copied().unwrap_or(0),
                sig: info
                    .param_sigs
                    .get(i)
                    .copied()
                    .flatten()
                    .map_or(ptr::null(), ptr::from_ref),
            };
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
}

/// Decodes the arguments of a call through a function value: `u32 count`,
/// then `count` self-describing values, into `args[skip..skip + count]`.
/// Each is checked against the value's declared parameter type (`sig`, which
/// must be exact: see [`FnSig::checked`]).
///
/// # Safety
/// As [`decode_arguments`]; `args` has `skip + param_count` GC-scanned slots.
#[allow(
    clippy::too_many_arguments,
    reason = "the library's tables, the call's context, and the call's own inputs"
)]
pub unsafe fn decode_callable_arguments(
    program: &Program,
    handles: &HandleTable,
    host: &HostCtx,
    worker: &mut OSWorker,
    sig: &FnSig,
    bytes: &[u8],
    args: *mut Value,
    skip: usize,
) -> Result<(), String> {
    let mut d = Decoder::new(
        program,
        handles,
        host,
        false,
        worker,
        bytes,
        Shape::Callable(std::ptr::from_ref(sig)),
    );
    // SAFETY: forwarded contract.
    let r = unsafe { d.callable_arguments(sig, args, skip) };
    d.report_unkept_tokens(r.is_err());
    r
}

impl Decoder<'_, '_, '_> {
    /// The body of [`decode_callable_arguments`].
    unsafe fn callable_arguments(
        &mut self,
        sig: &FnSig,
        args: *mut Value,
        skip: usize,
    ) -> Result<(), String> {
        let d = self;
        let params = sig_params(sig);
        let count = d.r.u32()? as usize;
        if count != params.len() {
            return Err(format!(
                "this function value takes {} arguments, got {count}",
                params.len()
            ));
        }
        for (i, &ty) in params.iter().enumerate() {
            if ty.is_null() {
                return Err(format!("argument {i}: the parameter type is not known"));
            }
            let dv = d
                .read_dyn_as(ty, 0)
                .map_err(|e| format!("argument {i}: {e}"))?;
            // SAFETY: forwarded contract.
            let v = unsafe { d.build(&dv, ty, 0) }.map_err(|e| format!("argument {i}: {e}"))?;
            // SAFETY: `skip + i < skip + expected`; nothing allocated since `v` was built.
            unsafe { *args.add(skip + i) = v };
        }
        if d.r.remaining() != 0 {
            return Err(format!(
                "{} trailing bytes after the last argument",
                d.r.remaining()
            ));
        }
        Ok(())
    }
}

/// The layout of the bytes a decoder reads, for the scan of refused bytes.
#[derive(Clone, Copy)]
enum Shape {
    Export(u32),
    /// A static signature.
    Callable(*const FnSig),
    /// A reply's status and the declared type its value is read against.
    Reply(u32, *const TypeObject),
}

/// Where values made from host bytes report: the event sink (for the drop
/// notices of host functions and host values) and the call whose bytes
/// these are (host functions route their host calls by it; host values name
/// it in their drop event), and when the bytes were accepted (for the
/// handles they name).
pub struct HostCtx {
    pub sink: Arc<EventSink>,
    pub call: u64,
    /// When the bytes were accepted: a handle whose release is pending
    /// resolves only for bytes accepted before the release.
    pub at: Accepted,
}

/// Decodes one self-describing value (a host function's reply) on `worker`,
/// which must be running a task, as a value of the exact type `ty` (the
/// declared return or throws type the compiled caller assumes). No trailing bytes.
#[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
pub fn decode_result_value(
    program: &Program,
    handles: &HandleTable,
    host: &HostCtx,
    worker: &mut OSWorker,
    bytes: &[u8],
    ty: *const TypeObject,
) -> Result<Value, String> {
    let mut d = Decoder::new(
        program,
        handles,
        host,
        false,
        worker,
        bytes,
        Shape::Reply(0, ty),
    );
    let r = (|| {
        let dv = d.read_dyn_as(ty, 0)?;
        if d.r.remaining() != 0 {
            return Err(format!("{} trailing bytes", d.r.remaining()));
        }
        // SAFETY: a running worker; the caller stores the value before allocating again.
        unsafe { d.build(&dv, ty, 0) }
    })();
    d.report_unkept_tokens(r.is_err());
    r
}

/// A host error the library could not accept (a contract violation), with
/// what it knows of the host's exception.
#[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
pub struct HostErrorRefused {
    pub why: String,
    pub class_name: Option<String>,
    pub language: Option<String>,
}

/// Decodes a host error reply (`baml.errors.HostCallable` in the typed form)
/// on `worker`, which must be running a task, into an instance of that class
/// checked against the declared throws type `throws` (it must accept the
/// class: that class, a union that has it, or `unknown`). No trailing bytes.
#[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
pub fn decode_host_error(
    program: &Program,
    handles: &HandleTable,
    host: &HostCtx,
    worker: &mut OSWorker,
    bytes: &[u8],
    throws: *const TypeObject,
) -> Result<Value, HostErrorRefused> {
    let mut d = Decoder::new(
        program,
        handles,
        host,
        false,
        worker,
        bytes,
        Shape::Reply(2, std::ptr::null()),
    );
    let refused = |why: String| HostErrorRefused {
        why,
        class_name: None,
        language: None,
    };
    let r = (|| {
        let class = program.host_callable;
        if class.is_null() {
            return Err(refused(
                "the host replied with a host error, and this library has no \
                 `baml.errors.HostCallable`"
                    .to_string(),
            ));
        }
        let dv = d
            .read_instance_dyn(class, 0)
            .map_err(|e| refused(format!("the host error does not parse: {e}")))?;
        if d.r.remaining() != 0 {
            return Err(refused(format!(
                "{} trailing bytes after the host error",
                d.r.remaining()
            )));
        }
        // The host's own description, for the violation's fields.
        let field = |name: &str| -> Option<String> {
            let Dyn::Instance(_, values) = &dv else {
                return None;
            };
            // SAFETY: static class object and field names.
            let descs = class_fields(unsafe { &*class });
            descs.iter().zip(values).find_map(|(fd, v)| match v {
                Dyn::Str(s) if unsafe { static_str(fd.name_ptr, fd.name_len) } == name => {
                    Some((*s).to_string())
                }
                _ => None,
            })
        };
        if !throws_accept_host_callable(throws, class) {
            return Err(HostErrorRefused {
                why: format!(
                    "the host raised an error ({}), and the function type's throws type does \
                     not accept `baml.errors.HostCallable`",
                    field("class_name").unwrap_or_default()
                ),
                class_name: field("class_name"),
                language: field("language"),
            });
        }
        // SAFETY: a running worker; the caller stores the value before allocating again.
        unsafe { d.build(&dv, throws, 0) }.map_err(|e| HostErrorRefused {
            why: format!("the host error does not fit the declared throws type: {e}"),
            class_name: field("class_name"),
            language: field("language"),
        })
    })();
    d.report_unkept_tokens(r.is_err());
    r
}

/// Decodes a host function's panic reply (one self-describing value) on
/// `worker`, which must be running a task: a string, marked as a panic, or
/// an instance of a listed `baml.panics` class (instances of those classes
/// carry the panic mark from their class). Anything else is refused.
#[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
pub fn decode_panic_reply(
    program: &Program,
    handles: &HandleTable,
    host: &HostCtx,
    worker: &mut OSWorker,
    bytes: &[u8],
) -> Result<Value, String> {
    let mut d = Decoder::new(
        program,
        handles,
        host,
        false,
        worker,
        bytes,
        Shape::Reply(3, std::ptr::null()),
    );
    let r = (|| {
        // A panic the library reports as an unlisted instance (tag 13: a
        // runtime panic the runtime raised as a marked message string) is
        // taken back in that form and raised as the runtime raised it, so a
        // host passes on a panic it received unchanged.
        let marked_string = |d: &mut Decoder<'_, '_, '_>, s: &str| {
            let v = d.worker.alloc_string(s);
            if let Some(p) = v.as_ptr() {
                let hdr = p.cast::<bex2_heap_types::value::ObjectHeader>();
                // SAFETY: a fresh string object starting with its header;
                // nothing allocated since.
                unsafe { *hdr = (*hdr).with_panic() };
            }
            v
        };
        if d.r.peek_u8() == Some(dyn_tag::UNLISTED_INSTANCE) {
            let msg = d.read_runtime_panic()?;
            if d.r.remaining() != 0 {
                return Err(format!("{} trailing bytes", d.r.remaining()));
            }
            return Ok(marked_string(&mut d, &msg));
        }
        let dv = d.read_dyn(0)?;
        if d.r.remaining() != 0 {
            return Err(format!("{} trailing bytes", d.r.remaining()));
        }
        match &dv {
            Dyn::Str(s) => Ok(marked_string(&mut d, s)),
            // SAFETY: a listed class object (checked when read).
            Dyn::Instance(c, _) if unsafe { (**c).is_panic } != 0 => {
                // SAFETY: a running worker; the caller stores the value
                // before allocating again.
                unsafe { d.build_dynamic(&dv, 0) }
            }
            other => Err(format!(
                "a panic must be a string or an instance of a `baml.panics` class, found {}",
                value_text(other)
            )),
        }
    })();
    d.report_unkept_tokens(r.is_err());
    r
}

/// Whether a declared throws type takes a `baml.errors.HostCallable`: no
/// declared throws (`unknown` at run time), that class, or a union with it.
fn throws_accept_host_callable(throws: *const TypeObject, class: *const ClassObject) -> bool {
    let Some(t) = ty_ref(throws) else {
        return false;
    };
    match t.kind {
        TypeKind::Unknown => !is_erased(t),
        TypeKind::Class => ptr::eq(t.class, class),
        TypeKind::Optional | TypeKind::Union => flatten(t).members.iter().any(|&m| {
            ty_ref(m).is_some_and(|m| m.kind == TypeKind::Class && ptr::eq(m.class, class))
        }),
        _ => false,
    }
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
    /// A handle, with the tag and class (for an instance) of its value when read.
    Handle(u64, u32, *const ClassObject),
    /// A host function id, and the exact signature it is called with.
    HostFn(usize, *const FnSig),
    Enum(*const ClassObject, u32),
    /// A union value the host gave with its member index (tag 16), read in
    /// that member's typed form.
    Member(u32, Box<Dyn<'a>>),
    /// A host value (tag 17): the index of its token in `Decoder::tokens`.
    HostValue(usize),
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
            Dyn::Handle(..) => "handle",
            Dyn::HostFn(..) => "host function",
            Dyn::Member(..) => "union member",
            Dyn::HostValue(_) => "host value",
        }
    }
}

struct Decoder<'p, 'w, 'a> {
    program: &'p Program,
    handles: &'p HandleTable,
    host: &'p HostCtx,
    /// Host functions are accepted (exported functions' arguments only).
    host_fns: bool,
    worker: &'w mut OSWorker,
    /// The whole input (for the scan of refused bytes).
    bytes: &'a [u8],
    r: Reader<'a>,
    /// The declared type of the top-level parameter being decoded: function
    /// values and futures carry no type at run time, so one is accepted only
    /// as a whole parameter whose type equals the one it was issued under.
    param: Origin,
    /// Every host value token read, and whether its object was made. A token
    /// read but not kept (the bytes were refused, or a repeated map key's
    /// value was dropped) is reported dropped at the end, so the host's count
    /// for it balances.
    tokens: Vec<(u64, bool)>,
    /// Every host function id read, and whether its closure was made (the
    /// same rule as `tokens`, with `HOST_FN_DROPPED`).
    fns: Vec<(u64, bool)>,
    /// The layout of the input, for the scan of refused bytes.
    shape: Shape,
    /// The tokens were reported (else `Drop` reports them: a Rust panic
    /// while decoding unwinds through it).
    reported: bool,
}

impl Drop for Decoder<'_, '_, '_> {
    fn drop(&mut self) {
        // Normally reported already; after a Rust panic in the decoder, as
        // refused bytes (the objects it made are dropped by the collector).
        self.report_unkept_tokens(true);
    }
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

impl<'p, 'w, 'a> Decoder<'p, 'w, 'a> {
    fn new(
        program: &'p Program,
        handles: &'p HandleTable,
        host: &'p HostCtx,
        host_fns: bool,
        worker: &'w mut OSWorker,
        bytes: &'a [u8],
        shape: Shape,
    ) -> Self {
        Self {
            program,
            handles,
            host,
            host_fns,
            worker,
            bytes,
            r: Reader::new(bytes),
            param: Origin::UNKNOWN,
            tokens: Vec::new(),
            fns: Vec::new(),
            shape,
            reported: false,
        }
    }

    /// Reports every token read whose object was not made (see `tokens`).
    /// When the bytes were refused (`failed`), also every token after the
    /// point where decoding stopped, found by a scan of the whole input (it
    /// reads the same layout, so its first tokens are the ones read here).
    fn report_unkept_tokens(&mut self, failed: bool) {
        if std::mem::replace(&mut self.reported, true) {
            return;
        }
        let found = if failed {
            match self.shape {
                Shape::Export(id) => scan::export_arg_tokens(self.program, id, self.bytes),
                Shape::Callable(sig) => {
                    // SAFETY: a static signature.
                    let params = unsafe { sig.as_ref() }.map(sig_params);
                    scan::callable_arg_tokens(self.program, params, self.bytes)
                }
                Shape::Reply(status, ty) => {
                    scan::reply_tokens(self.program, status, ty, self.bytes)
                }
            }
        } else {
            scan::Found::default()
        };
        debug_assert!(
            std::thread::panicking()
                || found.tokens.len() < self.tokens.len()
                || found
                    .tokens
                    .iter()
                    .zip(&self.tokens)
                    .all(|(a, (b, _))| a == b),
            "the scan reads the decoder's layout"
        );
        let (sink, call) = (&self.host.sink, self.host.call);
        for &(token, kept) in &self.tokens {
            if !kept {
                report_unkept(sink, token, call);
            }
        }
        for &token in found.tokens.iter().skip(self.tokens.len()) {
            report_unkept(sink, token, call);
        }
        // Host function ids the same way: one made into a closure gets its
        // `HOST_FN_DROPPED` from the collector, any other at once.
        for &(id, made) in &self.fns {
            if !made {
                report_unkept_fn(sink, id, call);
            }
        }
        for &id in found.fns.iter().skip(self.fns.len()) {
            report_unkept_fn(sink, id, call);
        }
        self.tokens.clear();
        self.fns.clear();
    }

    /// Reads a host value (tag 17 and its token), records the token and
    /// returns its index in `tokens`.
    fn read_host_value(&mut self) -> Result<usize, String> {
        match self.r.u8()? {
            dyn_tag::HOST_VALUE => {}
            other => {
                return Err(format!(
                    "expected a host value (tag {}), found tag {other}",
                    dyn_tag::HOST_VALUE
                ));
            }
        }
        self.read_token()
    }

    fn read_token(&mut self) -> Result<usize, String> {
        let token = self.r.u64()?;
        self.tokens.push((token, false));
        Ok(self.tokens.len() - 1)
    }

    /// Makes the `baml.host.Value` object for token `idx` (once).
    fn make_host_value(&mut self, idx: usize) -> Result<Value, String> {
        let class = self.program.host_value;
        let (token, made) = self.tokens[idx];
        if class.is_null() {
            return Err("this library has no `baml.host.Value`".to_string());
        }
        if made {
            return Err("a host value was used twice".to_string());
        }
        self.tokens[idx].1 = true;
        // SAFETY: a running worker; `class` is the program's host value class;
        // the caller stores the value before allocating again.
        Ok(unsafe { new_host_value(self.worker, &self.host.sink, class, token, self.host.call) })
    }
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
            // the one member's typed form, or the member form (tag 16: one
            // index into the flat members), or the self-describing value.
            // SAFETY: as above.
            let flat = flatten(unsafe { &*ty });
            if flat.members.is_empty() || (flat.nullable && !self.r.present()?) {
                return Ok(Value::NULL);
            }
            if let [only] = flat.members.as_slice() {
                // SAFETY: forwarded contract.
                return unsafe { self.decode(*only, depth + 1) };
            }
            if self.r.peek_u8() == Some(dyn_tag::MEMBER) {
                self.enter(depth)?;
                let (_, member) = self.read_member_type(&flat.members)?;
                // SAFETY: forwarded contract.
                return unsafe { self.decode(member, depth + 1) };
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
                check_bigint_literal(t, neg, &limbs)?;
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
            TypeKind::Function | TypeKind::Future => {
                let d = self.read_typed_dyn(ty, depth)?;
                // SAFETY: forwarded contract.
                unsafe { self.build(&d, ty, depth) }
            }
            TypeKind::Type => Err("a type cannot cross the boundary".to_string()),
            TypeKind::Never => Err("no value has type `never`".to_string()),
        }
    }

    /// Reads tag 16 and a member index of union `t`; returns the index and
    /// that member's type.
    /// Reads tag 16 and its index into a union's flat `members` (two or more).
    fn read_member_type(
        &mut self,
        members: &[*const TypeObject],
    ) -> Result<(u32, *const TypeObject), String> {
        let _ = self.r.u8()?;
        let idx = self.r.u32()?;
        let m = members.get(idx as usize).copied().ok_or_else(|| {
            format!(
                "union member {idx} does not exist (the union has {})",
                members.len()
            )
        })?;
        if m.is_null() {
            return Err(format!("union member {idx} has no type object"));
        }
        Ok((idx, m))
    }

    /// Reads a `u64` handle and records what its value is (on the worker).
    fn read_handle(&mut self) -> Result<Dyn<'a>, String> {
        let id = self.r.u64()?;
        self.handle_dyn(id)
    }

    /// What handle `id`'s value is (on the worker).
    fn handle_dyn(&self, id: u64) -> Result<Dyn<'a>, String> {
        let v = self
            .handles
            .get(id, self.host.at)
            .ok_or_else(|| format!("unknown or released handle {id:#x}"))?;
        let class = if v.type_id() == tag::INSTANCE {
            // SAFETY: a live instance (the worker is running) with a static class.
            unsafe { (*v.as_ptr_unchecked().cast::<InstanceObject>()).class }
        } else {
            ptr::null()
        };
        Ok(Dyn::Handle(id, v.type_id(), class))
    }

    /// Reads a function or future handle at `depth`: only a whole parameter
    /// (depth 0) whose declared type is the one the handle was issued under.
    fn read_typed_handle(&mut self, depth: usize, what: &str) -> Result<Dyn<'a>, String> {
        let id = self.r.u64()?;
        let (_, origin) = self
            .handles
            .get_with_origin(id, self.host.at)
            .ok_or_else(|| format!("unknown or released handle {id:#x}"))?;
        if depth != 0 {
            return Err(format!(
                "a {what} can only be passed as a whole parameter of its exact type"
            ));
        }
        let same = origin.type_hash != 0 && origin.type_hash == self.param.type_hash;
        // A parameter whose function type declares no throws (`unknown` at
        // run time: compiled code checks a caught value before using it as
        // anything) takes a function value of any throws type; every other
        // throws type must be the same.
        // SAFETY: non-null signatures are static `.rodata`.
        let loose = unsafe {
            let (p, o) = (self.param.sig, origin.sig);
            !p.is_null()
                && !o.is_null()
                && !(*p).throws.is_null()
                && (*(*p).throws).kind == TypeKind::Unknown
                && (*p).loose_hash != 0
                && (*p).loose_hash == (*o).loose_hash
        };
        if !same && !loose {
            return Err(format!(
                "the {what} was not issued with this parameter's exact type"
            ));
        }
        self.handle_dyn(id)
    }

    /// Reads a host function id (`u64`) at `depth`.
    fn read_host_fn(&mut self, depth: usize) -> Result<Dyn<'a>, String> {
        let id = self.r.u64()?;
        // Recorded: an id read and not made a closure is reported dropped.
        self.fns.push((id, false));
        let idx = self.fns.len() - 1;
        if !cfg!(target_arch = "aarch64") {
            return Err("host functions need task switching, which this platform lacks".into());
        }
        if !self.host_fns {
            return Err("a host function cannot be passed here".into());
        }
        // The library checks every reply against the declared result type, so
        // that type must be exact.
        let sig = self.param.sig;
        // SAFETY: a non-null signature is static `.rodata`.
        if depth != 0 || sig.is_null() || unsafe { (*sig).checked } != 1 {
            return Err(
                "a host function can only be passed as a whole parameter whose function type \
                 is exact (no type parameters, function values or futures)"
                    .into(),
            );
        }
        Ok(Dyn::HostFn(idx, sig))
    }

    /// The value of a handle read earlier (it may have been released since).
    fn handle_value(&self, id: u64) -> Result<Value, String> {
        self.handles
            .get(id, self.host.at)
            .ok_or_else(|| format!("handle {id:#x} was released while the call started"))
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
        if is_host_value_class(class) {
            // The typed form of a host value is tag 17 and its token.
            let idx = self.read_host_value()?;
            return self.make_host_value(idx);
        }
        // SAFETY: static class object.
        let cls = unsafe { &*class };
        if is_opaque_class(cls) {
            // The typed form of an opaque object is its handle.
            let d = self.read_handle()?;
            if !matches!(d, Dyn::Handle(_, t, c) if t == tag::INSTANCE && ptr::eq(c, class)) {
                return Err(format!(
                    "the handle does not name a `{}`",
                    class_name(class)
                ));
            }
            let Dyn::Handle(id, ..) = d else {
                unreachable!()
            };
            return self.handle_value(id);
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

    /// Reads a panic in the tag 13 form the library reports runtime panics in
    /// (class name, then named fields) and returns the runtime's message
    /// string for it. Only a listed `baml.panics` class with exactly the
    /// fields the library reports for it (`DivisionByZero` with none,
    /// `StackOverflow` with `message`) is taken.
    fn read_runtime_panic(&mut self) -> Result<String, String> {
        self.enter(0)?;
        let _ = self.r.u8()?;
        let name = self.r.str()?;
        let (n, _) = self.r.count()?;
        let mut fields: Vec<(&'a str, &'a str)> = Vec::new();
        for _ in 0..n {
            let field = self.r.str()?;
            match self.read_dyn(1)? {
                Dyn::Str(s) => fields.push((field, s)),
                other => {
                    return Err(format!(
                        "field `{field}` of a `{name}` panic: expected a string, found {}",
                        other.kind()
                    ));
                }
            }
        }
        let class = self
            .program
            .class_named(name)
            .filter(|&c| self.program.type_id_of(c).is_some())
            .ok_or_else(|| format!("`{name}` is not a listed class"))?;
        // SAFETY: a static class object of the program.
        if unsafe { (*class).is_panic } == 0 {
            return Err(format!("`{name}` is not a `baml.panics` class"));
        }
        crate::encode::runtime_panic_message(name, &fields).ok_or_else(|| {
            format!(
                "a `{name}` panic with fields {:?} is not one the library reports in this \
                 form (send it as an instance, tag 10)",
                fields.iter().map(|(f, _)| *f).collect::<Vec<_>>()
            )
        })
    }

    /// Reads one self-describing value whose declared type is `ty` (a host
    /// function's result or thrown value, an argument of a call through a
    /// function value). Like [`Self::read_dyn`], but at every position whose
    /// declared type is a union with two or more flat members, at any depth
    /// the self-describing form reaches (list and tuple items, map keys and
    /// values; class fields are typed already), it also takes the member
    /// form (tag 16, then the member's typed form). Where the type is
    /// `unknown` or not a union, tag 16 stays refused.
    fn read_dyn_as(&mut self, ty: *const TypeObject, depth: usize) -> Result<Dyn<'a>, String> {
        let Some(t) = ty_ref(ty) else {
            return self.read_dyn(depth);
        };
        if is_erased(t) {
            return self.read_dyn(depth);
        }
        let next = self.r.peek_u8();
        match t.kind {
            TypeKind::Optional | TypeKind::Union => {
                let flat = flatten(t);
                match flat.members.as_slice() {
                    ms @ [_, _, ..] if next == Some(dyn_tag::MEMBER) => {
                        if depth >= MAX_DEPTH {
                            return Err(format!("value is nested deeper than {MAX_DEPTH} levels"));
                        }
                        let ms = ms.to_vec();
                        self.enter(depth)?;
                        let (idx, member) = self.read_member_type(&ms)?;
                        let inner = self.read_typed_dyn(member, depth + 1)?;
                        Ok(Dyn::Member(idx, Box::new(inner)))
                    }
                    // `T?`: null, or a value of `T` (guided by `T`).
                    [only] if next != Some(dyn_tag::NULL) => self.read_dyn_as(*only, depth),
                    _ => self.read_dyn(depth),
                }
            }
            TypeKind::Array if matches!(next, Some(dyn_tag::LIST | dyn_tag::TUPLE)) => {
                self.enter(depth)?;
                let tag = self.r.u8()?;
                let elem = arg(t, 0);
                let (n, cap) = self.r.count()?;
                let mut items = Vec::with_capacity(cap);
                for _ in 0..n {
                    items.push(self.read_dyn_as(elem, depth + 1)?);
                }
                Ok(if tag == dyn_tag::LIST {
                    Dyn::List(items)
                } else {
                    Dyn::Tuple(items)
                })
            }
            TypeKind::Tuple if matches!(next, Some(dyn_tag::LIST | dyn_tag::TUPLE)) => {
                self.enter(depth)?;
                let tag = self.r.u8()?;
                let types = type_args(t);
                let (n, cap) = self.r.count()?;
                let mut items = Vec::with_capacity(cap);
                for i in 0..n {
                    // Past the declared items the value does not fit; `build` says so.
                    let ty = types.get(i).copied().unwrap_or(ptr::null());
                    items.push(self.read_dyn_as(ty, depth + 1)?);
                }
                Ok(if tag == dyn_tag::LIST {
                    Dyn::List(items)
                } else {
                    Dyn::Tuple(items)
                })
            }
            TypeKind::Map if next == Some(dyn_tag::MAP) => {
                self.enter(depth)?;
                let _ = self.r.u8()?;
                let (kt, vt) = (arg(t, 0), arg(t, 1));
                let (n, cap) = self.r.count()?;
                let mut entries = Vec::with_capacity(cap / 2);
                for _ in 0..n {
                    let k = self.read_dyn_as(kt, depth + 1)?;
                    let v = self.read_dyn_as(vt, depth + 1)?;
                    entries.push((k, v));
                }
                Ok(Dyn::Map(entries))
            }
            _ => self.read_dyn(depth),
        }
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
                if is_host_value_class(class) {
                    return Err(format!(
                        "a host value is sent as tag {} and its token, not as an instance",
                        dyn_tag::HOST_VALUE
                    ));
                }
                // SAFETY: static class object.
                let cls = unsafe { &*class };
                if cls.is_enum != 0 {
                    return Err(format!("type id {id} is an enum, not a class"));
                }
                if is_opaque_class(cls) {
                    let d = self.read_handle()?;
                    if !matches!(d, Dyn::Handle(_, t, c) if t == tag::INSTANCE && ptr::eq(c, class))
                    {
                        return Err(format!(
                            "the handle does not name a `{}`",
                            class_name(class)
                        ));
                    }
                    return Ok(d);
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
            dyn_tag::HANDLE => {
                let d = self.read_handle()?;
                let kind = self.r.u8()?;
                if kind > handle_kind::OBJECT {
                    return Err(format!("invalid handle kind {kind}"));
                }
                // Function values and futures carry no type to check here.
                if matches!(d, Dyn::Handle(_, tg, _) if tg == tag::FUTURE || tag::is_callable_tag(tg))
                {
                    return Err(
                        "a function value or future can only be passed as a whole parameter of \
                         its exact type"
                            .to_string(),
                    );
                }
                d
            }
            dyn_tag::HOST_FUNCTION => self.read_host_fn(depth)?,
            dyn_tag::HOST_VALUE => Dyn::HostValue(self.read_token()?),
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
                // The flat view, as in `decode`; `build` picks the member, or
                // takes the one the member form named.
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
                if self.r.peek_u8() == Some(dyn_tag::MEMBER) {
                    self.enter(depth)?;
                    let (idx, member) = self.read_member_type(&flat.members)?;
                    let inner = self.read_typed_dyn(member, depth + 1)?;
                    return Ok(Dyn::Member(idx, Box::new(inner)));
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
                check_bigint_literal(t, neg, &limbs)?;
                Dyn::Bigint(neg, limbs)
            }
            TypeKind::Class => return self.read_class_dyn(t.class, depth),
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
            TypeKind::Function => match self.r.u8()? {
                FUNCTION_ARG_HANDLE => {
                    let d = self.read_typed_handle(depth, "function value")?;
                    if !matches!(d, Dyn::Handle(_, tg, _) if tag::is_callable_tag(tg)) {
                        return Err("the handle does not name a function".to_string());
                    }
                    d
                }
                FUNCTION_ARG_HOST => self.read_host_fn(depth)?,
                other => return Err(format!("invalid function argument kind {other}")),
            },
            TypeKind::Future => {
                let d = self.read_typed_handle(depth, "future")?;
                if !matches!(d, Dyn::Handle(_, tg, _) if tg == tag::FUTURE) {
                    return Err("the handle does not name a future".to_string());
                }
                d
            }
            TypeKind::Type => return Err("a type cannot cross the boundary".to_string()),
            TypeKind::Never => return Err("no value has type `never`".to_string()),
            TypeKind::Union | TypeKind::Optional | TypeKind::Unknown | TypeKind::Interface => {
                unreachable!()
            }
        })
    }

    /// Reads an instance of `class` in the typed form (depth already
    /// entered): a handle for an opaque class, tag 17 and a token for a host
    /// value, else the fields.
    fn read_class_dyn(
        &mut self,
        class: *const ClassObject,
        depth: usize,
    ) -> Result<Dyn<'a>, String> {
        if class.is_null() {
            return Err("class type without a class object".to_string());
        }
        if is_host_value_class(class) {
            return Ok(Dyn::HostValue(self.read_host_value()?));
        }
        // SAFETY: static class object.
        let cls = unsafe { &*class };
        if is_opaque_class(cls) {
            let d = self.read_handle()?;
            if !matches!(d, Dyn::Handle(_, tg, c) if tg == tag::INSTANCE && ptr::eq(c, class)) {
                return Err(format!(
                    "the handle does not name a `{}`",
                    class_name(class)
                ));
            }
            return Ok(d);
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
        Ok(Dyn::Instance(class, values))
    }

    /// Reads a whole instance of `class` in the typed form (a host error).
    fn read_instance_dyn(
        &mut self,
        class: *const ClassObject,
        depth: usize,
    ) -> Result<Dyn<'a>, String> {
        self.enter(depth)?;
        self.read_class_dyn(class, depth)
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
        // A union value given with its member index into the flat members:
        // build it as that member (read only where the declared type is a
        // union, possibly optional, with two or more flat members).
        if let Dyn::Member(idx, inner) = d {
            return match kind {
                TypeKind::Optional | TypeKind::Union => {
                    // SAFETY: static type object.
                    let flat = flatten(unsafe { &*ty });
                    match flat.members.get(*idx as usize) {
                        // SAFETY: forwarded contract.
                        Some(&member) => unsafe { self.build(inner, member, depth + 1) },
                        None => Err(format!("union member {idx} does not exist")),
                    }
                }
                _ => Err("a union member index where the type is not a union".to_string()),
            };
        }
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
                // SAFETY (every arm): forwarded contract.
                match (d, t.kind) {
                    (Dyn::HostValue(idx), TypeKind::Class) if is_host_value_class(t.class) => {
                        self.make_host_value(*idx)
                    }
                    (Dyn::Instance(class, fields), TypeKind::Class) if ptr::eq(*class, t.class) => unsafe {
                        self.build_instance(*class, fields, depth)
                    },
                    // Conversion: a map with the class's field names.
                    (Dyn::Map(entries), TypeKind::Class) => unsafe {
                        self.build_instance_from_map(t.class, entries, depth)
                    },
                    (Dyn::List(items) | Dyn::Tuple(items), TypeKind::Array) => unsafe {
                        self.build_list(items, arg(t, 0), depth)
                    },
                    (Dyn::List(items) | Dyn::Tuple(items), TypeKind::Tuple) => unsafe {
                        self.build_tuple(items, Some(type_args(t)), depth)
                    },
                    (Dyn::Map(entries), TypeKind::Map) => unsafe {
                        self.build_map(entries, Some((arg(t, 0), arg(t, 1))), depth)
                    },
                    // Conversions of scalars.
                    (Dyn::Int(i), TypeKind::Float) => exact_float(*i)
                        .map(Value::float)
                        .ok_or_else(|| format!("the int {i} has no exact float")),
                    (Dyn::Int(i), TypeKind::Bigint) if int_fits_bigint_literal(*i, t) => {
                        Ok(self.worker.alloc_bigint_i128(i128::from(*i)))
                    }
                    (Dyn::Str(name), TypeKind::Enum) => enum_by_name(t.class, name),
                    _ if own_type_matches(d, t) => unsafe { self.build_dynamic(d, depth) },
                    _ => Err(mismatch(&describe_kind(t))),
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
            Dyn::Handle(id, ..) => self.handle_value(*id)?,
            // SAFETY: forwarded contract.
            Dyn::Member(_, inner) => unsafe { self.build_dynamic(inner, depth + 1)? },
            Dyn::HostFn(idx, sig) => {
                if !self.host_fns {
                    return Err("a host function cannot be passed here".to_string());
                }
                let host = self.host;
                let (id, made) = self.fns[*idx];
                if made {
                    return Err("a host function was used twice".to_string());
                }
                self.fns[*idx].1 = true;
                crate::hostfn::new_host_closure(self.worker, &host.sink, id, host.call, *sig)
            }
            Dyn::HostValue(idx) => self.make_host_value(*idx)?,
        })
    }

    unsafe fn build_instance(
        &mut self,
        class: *const ClassObject,
        fields: &[Dyn<'a>],
        depth: usize,
    ) -> Result<Value, String> {
        if is_host_value_class(class) {
            return Err("a host value is sent as tag 17 and its token".to_string());
        }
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

    /// Builds an instance of `class` from a map whose keys are its field names.
    /// A missing field that accepts `null` is read as `null`; a missing
    /// required field or an unknown key is refused.
    unsafe fn build_instance_from_map(
        &mut self,
        class: *const ClassObject,
        entries: &[(Dyn<'a>, Dyn<'a>)],
        depth: usize,
    ) -> Result<Value, String> {
        if class.is_null() {
            return Err("class type without a class object".to_string());
        }
        // SAFETY: static class object.
        let cls = unsafe { &*class };
        if is_opaque_class(cls) || is_host_value_class(class) {
            return Err(format!("a map cannot become a `{}`", class_name(class)));
        }
        self.refuse_generic(cls, class)?;
        let descs = class_fields(cls);
        map_keys_are_fields(entries, descs)
            .map_err(|k| format!("`{}` has no field `{k}`", class_name(class)))?;
        let mark = self.worker.root_mark();
        // SAFETY: valid class object.
        let inst = unsafe { self.worker.alloc_instance(class) };
        let r_inst = self.worker.push_root(inst);
        let generic = cls.generic_count as usize;
        for (i, fd) in descs.iter().enumerate() {
            // SAFETY: static field name.
            let name = unsafe { static_str(fd.name_ptr, fd.name_len) };
            let found = entries
                .iter()
                .find(|(k, _)| matches!(k, Dyn::Str(s) if *s == name));
            let v = match found {
                // SAFETY: forwarded contract.
                Some((_, value)) => match unsafe { self.build(value, fd.ty, depth + 1) } {
                    Ok(v) => v,
                    Err(e) => {
                        self.worker.pop_roots_to(mark);
                        return Err(format!("field `{name}`: {e}"));
                    }
                },
                None if accepts_null(fd.ty) => Value::NULL,
                None => {
                    self.worker.pop_roots_to(mark);
                    return Err(format!("missing field `{name}`"));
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
            _ => pick_member(d, members, depth)?.0,
        };
        // SAFETY: forwarded contract.
        unsafe { self.build(d, member, depth + 1) }
    }
}

/// How a value's shape stands to a union member, best first. The same ranks
/// as today's SDK (`bridge_encode`, `plan.rs`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Rank {
    /// The value knows its type and the member is it.
    Identity,
    /// The member is the structural type of the value's shape (a list under `T[]`).
    Natural,
    /// The member cannot be judged here (`unknown`, an interface): the value
    /// goes as it is, which beats changing it.
    Open,
    /// The member takes the value only by a conversion (int to float or
    /// bigint, string to enum variant, map to class).
    Conversion,
}

fn ty_ref(ty: *const TypeObject) -> Option<&'static TypeObject> {
    // SAFETY: every type pointer comes from the program's static tables.
    (!ty.is_null()).then(|| unsafe { &*ty })
}

/// The rank of member `m` for value `d`, or `None` when the shape can never
/// fit it.
fn rank(d: &Dyn<'_>, m: *const TypeObject, depth: usize) -> Option<Rank> {
    let Some(t) = ty_ref(m) else {
        return Some(Rank::Open);
    };
    if depth > MAX_DEPTH {
        return None;
    }
    match (d, t.kind) {
        (_, TypeKind::Unknown | TypeKind::Interface) => Some(Rank::Open),
        // A value that names its member: that member decides.
        (Dyn::Member(idx, inner), TypeKind::Optional | TypeKind::Union) => {
            let m = flatten(t).members.get(*idx as usize).copied()?;
            rank(inner, m, depth + 1)
        }
        (_, TypeKind::Optional | TypeKind::Union) => {
            let flat = flatten(t);
            if matches!(d, Dyn::Null) && (flat.nullable || flat.members.is_empty()) {
                return Some(Rank::Identity);
            }
            flat.members
                .iter()
                .filter_map(|&x| rank(d, x, depth + 1))
                .min()
        }
        (Dyn::Null, TypeKind::Null)
        | (Dyn::Bool(_), TypeKind::Bool | TypeKind::LiteralBool)
        | (Dyn::Int(_), TypeKind::Int | TypeKind::LiteralInt)
        | (Dyn::Float(_), TypeKind::Float)
        | (Dyn::Str(_), TypeKind::String | TypeKind::LiteralString)
        | (Dyn::Bytes(_), TypeKind::Bytes) => Some(Rank::Identity),
        (Dyn::Bigint(neg, limbs), TypeKind::Bigint) => check_bigint_literal(t, *neg, limbs)
            .ok()
            .map(|()| Rank::Identity),
        (Dyn::Int(i), TypeKind::Bigint) => {
            int_fits_bigint_literal(*i, t).then_some(Rank::Conversion)
        }
        (Dyn::Int(i), TypeKind::Float) => exact_float(*i).map(|_| Rank::Conversion),
        (Dyn::Str(_), TypeKind::Enum) => Some(Rank::Conversion),
        (Dyn::Enum(c, _), TypeKind::Enum) | (Dyn::Instance(c, _), TypeKind::Class)
            if ptr::eq(*c, t.class) =>
        {
            Some(Rank::Identity)
        }
        (Dyn::List(_) | Dyn::Tuple(_), TypeKind::Array) => Some(Rank::Natural),
        (Dyn::List(items) | Dyn::Tuple(items), TypeKind::Tuple) if items.len() == t.args_len => {
            Some(Rank::Natural)
        }
        (Dyn::Map(_), TypeKind::Map) => Some(Rank::Natural),
        (Dyn::Map(_), TypeKind::Class) => Some(Rank::Conversion),
        (Dyn::Handle(_, tg, c), TypeKind::Class)
            if *tg == tag::INSTANCE && ptr::eq(*c, t.class) =>
        {
            Some(Rank::Identity)
        }
        (Dyn::Handle(_, tg, _), TypeKind::Future) if *tg == tag::FUTURE => Some(Rank::Identity),
        (Dyn::Handle(_, tg, _), TypeKind::Function) if tag::is_callable_tag(*tg) => {
            Some(Rank::Natural)
        }
        (Dyn::HostFn(..), TypeKind::Function) => Some(Rank::Natural),
        (Dyn::HostValue(_), TypeKind::Class) if is_host_value_class(t.class) => {
            Some(Rank::Identity)
        }
        _ => None,
    }
}

/// Whether `d` fits type `ty` all the way down, without building anything,
/// and how many omitted fields it reads as `null` on the way (map to class
/// conversions). `None`: it does not fit.
fn fits(d: &Dyn<'_>, ty: *const TypeObject, depth: usize) -> Option<usize> {
    let Some(t) = ty_ref(ty) else { return Some(0) };
    if depth >= MAX_DEPTH {
        return None;
    }
    let all = |items: &[Dyn<'_>], ty: *const TypeObject| -> Option<usize> {
        items.iter().map(|x| fits(x, ty, depth + 1)).sum()
    };
    match (d, t.kind) {
        (_, TypeKind::Unknown | TypeKind::Interface) => Some(0),
        (Dyn::Member(idx, inner), TypeKind::Optional | TypeKind::Union) => {
            let m = flatten(t).members.get(*idx as usize).copied()?;
            fits(inner, m, depth + 1)
        }
        (_, TypeKind::Optional | TypeKind::Union) => {
            let flat = flatten(t);
            if matches!(d, Dyn::Null) && (flat.nullable || flat.members.is_empty()) {
                return Some(0);
            }
            match flat.members.as_slice() {
                [] => None,
                [only] => fits(d, *only, depth + 1),
                members => pick_member(d, members, depth + 1).ok().map(|(_, o)| o),
            }
        }
        (Dyn::Instance(c, fields), TypeKind::Class) if ptr::eq(*c, t.class) => {
            // SAFETY: static class object.
            let descs = class_fields(unsafe { &**c });
            fields
                .iter()
                .zip(descs)
                .map(|(f, fd)| fits(f, fd.ty, depth + 1))
                .sum()
        }
        (Dyn::Map(entries), TypeKind::Class) => {
            if t.class.is_null() {
                return None;
            }
            // SAFETY: static class object.
            let cls = unsafe { &*t.class };
            // The builder refuses these (generic classes: no type arguments).
            if is_opaque_class(cls) || is_host_value_class(t.class) || cls.generic_count != 0 {
                return None;
            }
            let descs = class_fields(cls);
            map_keys_are_fields(entries, descs).ok()?;
            let mut omitted = 0;
            for fd in descs {
                // SAFETY: static field name.
                let name = unsafe { static_str(fd.name_ptr, fd.name_len) };
                match entries
                    .iter()
                    .find(|(k, _)| matches!(k, Dyn::Str(s) if *s == name))
                {
                    Some((_, v)) => omitted += fits(v, fd.ty, depth + 1)?,
                    None if accepts_null(fd.ty) => omitted += 1,
                    None => return None,
                }
            }
            Some(omitted)
        }
        (Dyn::List(items) | Dyn::Tuple(items), TypeKind::Array) => all(items, arg(t, 0)),
        (Dyn::List(items) | Dyn::Tuple(items), TypeKind::Tuple) => {
            let types = type_args(t);
            if items.len() != types.len() {
                return None;
            }
            items
                .iter()
                .zip(types)
                .map(|(x, &ty)| fits(x, ty, depth + 1))
                .sum()
        }
        (Dyn::Map(entries), TypeKind::Map) => {
            let (kt, vt) = (arg(t, 0), arg(t, 1));
            entries
                .iter()
                .map(|(k, v)| Some(fits(k, kt, depth + 1)? + fits(v, vt, depth + 1)?))
                .sum()
        }
        (Dyn::Int(i), TypeKind::Float) => exact_float(*i).map(|_| 0),
        (Dyn::Int(i), TypeKind::Bigint) => int_fits_bigint_literal(*i, t).then_some(0),
        (Dyn::Str(name), TypeKind::Enum) => enum_by_name(t.class, name).ok().map(|_| 0),
        _ if own_type_matches(d, t) => Some(0),
        _ => None,
    }
}

/// Identifies the type a member gives the value, so two members that would
/// build the same value count as one (`null` under `int? | string?`).
fn planned(d: &Dyn<'_>, m: *const TypeObject, depth: usize) -> usize {
    match ty_ref(m) {
        Some(t) if matches!(t.kind, TypeKind::Optional | TypeKind::Union) && depth < MAX_DEPTH => {
            let flat = flatten(t);
            if matches!(d, Dyn::Null) && (flat.nullable || flat.members.is_empty()) {
                return 1;
            }
            match flat.members.as_slice() {
                [only] => planned(d, *only, depth + 1),
                members => match pick_member(d, members, depth + 1) {
                    Ok((inner, _)) => planned(d, inner, depth + 1),
                    Err(_) => m as usize,
                },
            }
        }
        Some(t) if t.kind == TypeKind::Null => 1,
        _ => m as usize,
    }
}

/// Whether `m` is the value's natural type, the type its shape states (as
/// today's SDK, `bridge_encode`'s `natural` and `equivalent`): a scalar's own
/// type, a class or enum instance's own class, and for a list (or a map's
/// values) the union of its elements' natural types: `[1]` is an `int[]`,
/// `[1, "a"]` an `(int | string)[]`. So `[1]` is natural for neither
/// `float[]` nor `(int | string)[]`, and the rule then finds them ambiguous,
/// whatever their order. An empty container states no element type (none is
/// natural for it), except beside siblings that do (`[[], [1]]` is `int[][]`).
fn natural(d: &Dyn<'_>, m: *const TypeObject, depth: usize) -> bool {
    let Some(t) = ty_ref(m) else { return false };
    if depth >= MAX_DEPTH {
        return false;
    }
    match (d, t.kind) {
        // A value that names its member: that member's type, if natural.
        (Dyn::Member(idx, inner), TypeKind::Optional | TypeKind::Union) => flatten(t)
            .members
            .get(*idx as usize)
            .is_some_and(|&m| natural(inner, m, depth + 1)),
        // No single value's natural type is a union.
        (_, TypeKind::Optional | TypeKind::Union) => false,
        (Dyn::List(items), TypeKind::Array) => elements_natural(items.iter(), arg(t, 0), depth),
        (Dyn::Tuple(items), TypeKind::Tuple) => {
            let types = type_args(t);
            items.len() == types.len()
                && items
                    .iter()
                    .zip(types)
                    .all(|(x, &ty)| natural(x, ty, depth + 1))
        }
        (Dyn::Map(entries), TypeKind::Map) => {
            entries
                .iter()
                .all(|(k, _)| natural(k, arg(t, 0), depth + 1))
                && elements_natural(entries.iter().map(|(_, v)| v), arg(t, 1), depth)
        }
        (
            Dyn::Bool(_)
            | Dyn::Int(_)
            | Dyn::Float(_)
            | Dyn::Str(_)
            | Dyn::Bytes(_)
            | Dyn::Bigint(..)
            | Dyn::Null,
            TypeKind::Bool
            | TypeKind::Int
            | TypeKind::Float
            | TypeKind::String
            | TypeKind::Bytes
            | TypeKind::Bigint
            | TypeKind::Null,
        )
        | (
            Dyn::Instance(..)
            | Dyn::Enum(..)
            | Dyn::Handle(..)
            | Dyn::HostFn(..)
            | Dyn::HostValue(_),
            _,
        ) => own_type_matches(d, t),
        _ => false,
    }
}

/// Whether element type `elem` is the union of the natural types of `items`
/// (each item's natural type is a member, every member is some item's, and
/// null is in it exactly when an item is null). Empty containers take what
/// their siblings state; all of them empty states nothing.
fn elements_natural<'x, 'a: 'x>(
    items: impl Iterator<Item = &'x Dyn<'a>> + Clone,
    elem: *const TypeObject,
    depth: usize,
) -> bool {
    let is_hole = |x: &Dyn<'_>| match x {
        Dyn::List(v) | Dyn::Tuple(v) => v.is_empty(),
        Dyn::Map(e) => e.is_empty(),
        _ => false,
    };
    if items.clone().all(is_hole) {
        return false;
    }
    let Some(t) = ty_ref(elem) else { return false };
    if !matches!(t.kind, TypeKind::Optional | TypeKind::Union) {
        return items
            .filter(|x| !is_hole(x))
            .all(|x| natural(x, elem, depth + 1));
    }
    let flat = flatten(t);
    let mut used = vec![false; flat.members.len()];
    let mut saw_null = false;
    for x in items.filter(|x| !is_hole(x)) {
        if matches!(x, Dyn::Null) {
            saw_null = true;
            continue;
        }
        match flat.members.iter().position(|&m| natural(x, m, depth + 1)) {
            Some(i) => used[i] = true,
            None => return false,
        }
    }
    saw_null == flat.nullable && used.iter().all(|&u| u)
}

/// The union rule of today's SDK (`bridge_encode`, `plan.rs`, `union` and
/// `tiebreak`): rank the members by how the value's shape stands to them
/// (identity, natural shape, open, conversion) and take the best rank in which
/// any member fits all the way down. Within that rank, members that build the
/// same type count as one; among distinct types the value's natural type wins;
/// then the member that reads the fewest omitted fields as `null`; otherwise
/// the value is ambiguous and refused. Returns the member and its omissions.
fn pick_member(
    d: &Dyn<'_>,
    members: &[*const TypeObject],
    depth: usize,
) -> Result<(*const TypeObject, usize), String> {
    if depth >= MAX_DEPTH {
        return Err(format!("value is nested deeper than {MAX_DEPTH} levels"));
    }
    let mut ranked: Vec<(Rank, usize, *const TypeObject)> = members
        .iter()
        .enumerate()
        .filter_map(|(i, &m)| rank(d, m, depth).map(|r| (r, i, m)))
        .collect();
    ranked.sort_by_key(|(r, i, _)| (*r, *i));
    let mut idx = 0;
    while idx < ranked.len() {
        let r = ranked[idx].0;
        let mut fit: Vec<(*const TypeObject, usize)> = Vec::new();
        while idx < ranked.len() && ranked[idx].0 == r {
            let m = ranked[idx].2;
            idx += 1;
            if let Some(omitted) = fits(d, m, depth + 1) {
                fit.push((m, omitted));
            }
        }
        if fit.is_empty() {
            continue;
        }
        // A list (tag 7) is a list and a tuple (tag 9) a tuple: under `int[] |
        // (int, int)` each takes its own member through `natural` below, as
        // today's Python SDK does (`bridge_encode`'s `lists_are_not_tuples`).
        // Today's JavaScript SDK lets a tuple member take an array first,
        // because JavaScript has no tuples; the format can say which is
        // meant (tag 9, or tag 16), so the library does not guess.
        let mut distinct: Vec<(usize, *const TypeObject, usize)> = Vec::new();
        for &(m, omitted) in &fit {
            let key = planned(d, m, depth + 1);
            if !distinct.iter().any(|(k, ..)| *k == key) {
                distinct.push((key, m, omitted));
            }
        }
        if let [(_, m, omitted)] = distinct.as_slice() {
            return Ok((*m, *omitted));
        }
        if let Some((_, m, omitted)) = distinct.iter().find(|(_, m, _)| natural(d, *m, depth + 1)) {
            return Ok((*m, *omitted));
        }
        let fewest = distinct.iter().map(|(.., o)| *o).min().unwrap_or(0);
        let cheapest: Vec<_> = distinct.iter().filter(|(.., o)| *o == fewest).collect();
        if let [(_, m, omitted)] = cheapest.as_slice() {
            return Ok((*m, *omitted));
        }
        // Today's SDK's wording (`bridge_encode`'s `Ambiguous`), then how a
        // host names the member in this format.
        return Err(format!(
            "{} fits more than one of {}; the host names the member it means with tag 16 \
             (its index in this list, then the value in that member's typed form)",
            value_text(d),
            members_text(members)
        ));
    }
    Err(format!("a {} is not one of the union's members", d.kind()))
}

/// A short description of a value, as today's SDK writes it in refusals
/// (`list of length 0`); never the value itself.
fn value_text(d: &Dyn<'_>) -> String {
    match d {
        Dyn::List(items) => format!("list of length {}", items.len()),
        Dyn::Tuple(items) => format!("tuple of length {}", items.len()),
        Dyn::Map(entries) => format!("map of {} entries", entries.len()),
        Dyn::Instance(c, _) | Dyn::Enum(c, _) => format!("a `{}`", class_name(*c)),
        Dyn::Member(_, inner) => value_text(inner),
        other => other.kind().to_string(),
    }
}

/// A union's members in BAML syntax, `string[] | int[]`.
fn members_text(members: &[*const TypeObject]) -> String {
    members
        .iter()
        .map(|&m| type_text(m, 0))
        .collect::<Vec<_>>()
        .join(" | ")
}

/// A type in BAML syntax (`map<string, int>`, `(int, string)`, `Person?`).
fn type_text(ty: *const TypeObject, depth: usize) -> String {
    let Some(t) = ty_ref(ty) else {
        return "unknown".to_string();
    };
    if depth > 16 {
        return "...".to_string();
    }
    let arg = |i: usize| type_text(arg(t, i), depth + 1);
    match t.kind {
        TypeKind::Null => "null".to_string(),
        TypeKind::Bool => "bool".to_string(),
        TypeKind::Int => "int".to_string(),
        TypeKind::Float => "float".to_string(),
        TypeKind::String => "string".to_string(),
        TypeKind::Bytes => "uint8array".to_string(),
        TypeKind::Bigint => match bigint_literal(t) {
            Some(lit) => format!("{lit}n"),
            None => "bigint".to_string(),
        },
        TypeKind::Class | TypeKind::Enum if is_host_value_class(t.class) => {
            "root.host.Value".to_string()
        }
        TypeKind::Class | TypeKind::Enum => class_name(t.class),
        TypeKind::Array => {
            let inner = arg(0);
            if inner.contains(' ') {
                format!("({inner})[]")
            } else {
                format!("{inner}[]")
            }
        }
        TypeKind::Map => format!("map<{}, {}>", arg(0), arg(1)),
        TypeKind::Tuple => format!(
            "({})",
            (0..t.args_len).map(arg).collect::<Vec<_>>().join(", ")
        ),
        TypeKind::Optional | TypeKind::Union => {
            let flat = flatten(t);
            let inner = match flat.members.as_slice() {
                [] => return "null".to_string(),
                [one] => type_text(*one, depth + 1),
                ms => format!(
                    "({})",
                    ms.iter()
                        .map(|&m| type_text(m, depth + 1))
                        .collect::<Vec<_>>()
                        .join(" | ")
                ),
            };
            if flat.nullable {
                format!("{inner}?")
            } else {
                inner
            }
        }
        TypeKind::LiteralInt => (t.literal_payload as u64).cast_signed().to_string(),
        TypeKind::LiteralBool => (t.literal_payload != 0).to_string(),
        TypeKind::LiteralFloat => f64::from_bits(t.literal_payload as u64).to_string(),
        // SAFETY: literal strings are static bytes.
        TypeKind::LiteralString => format!("{:?}", unsafe {
            static_str(t.literal_payload as *const u8, t.literal_tag)
        }),
        TypeKind::Interface => "an interface".to_string(),
        TypeKind::Function => "a function".to_string(),
        TypeKind::Future => "future".to_string(),
        TypeKind::Unknown => "unknown".to_string(),
        TypeKind::Never => "never".to_string(),
        TypeKind::Type => "type".to_string(),
    }
}

/// Whether a type accepts `null` (an optional, `null`, `unknown`, or a union with one of those).
fn accepts_null(ty: *const TypeObject) -> bool {
    match ty_ref(ty) {
        None => true,
        Some(t) => match t.kind {
            TypeKind::Null | TypeKind::Optional | TypeKind::Unknown => true,
            TypeKind::Union => {
                let flat = flatten(t);
                flat.nullable || flat.members.iter().any(|&m| accepts_null(m))
            }
            _ => false,
        },
    }
}

/// Every key of a map that should become a class is a string naming a field.
fn map_keys_are_fields(entries: &[(Dyn<'_>, Dyn<'_>)], descs: &[FieldDesc]) -> Result<(), String> {
    for (k, _) in entries {
        let Dyn::Str(name) = k else {
            return Err(format!("<{}>", k.kind()));
        };
        // SAFETY: static field names.
        if !descs
            .iter()
            .any(|fd| unsafe { static_str(fd.name_ptr, fd.name_len) } == *name)
        {
            return Err((*name).to_string());
        }
    }
    Ok(())
}

/// The variant of enum `class` named `name`.
fn enum_by_name(class: *const ClassObject, name: &str) -> Result<Value, String> {
    if class.is_null() {
        return Err("enum type without an enum object".to_string());
    }
    // SAFETY: static enum class object.
    let variants = enum_variants(unsafe { &*class });
    for &v in variants {
        // SAFETY: static variant objects and names.
        if !v.is_null() && unsafe { static_str((*v).name_ptr, (*v).name_len) } == name {
            return Ok(Value::ptr(tag::ENUM_VARIANT, v.cast_mut().cast::<u8>()));
        }
    }
    Err(format!("`{}` has no variant `{name}`", class_name(class)))
}

/// Refuses a bigint that is not the value of bigint literal type `t` (any
/// bigint fits the plain `bigint` type).
fn check_bigint_literal(t: &TypeObject, negative: bool, limbs: &[u64]) -> Result<(), String> {
    match bigint_literal(t) {
        Some(lit) if !bigint_is_literal(lit, negative, limbs) => {
            Err(format!("expected the literal {lit}n, found another bigint"))
        }
        _ => Ok(()),
    }
}

/// An int as a float, when the float is exactly that int (as today's SDK,
/// `bridge_encode`'s `exact_float`): `2^53 + 1` has none, so it is refused
/// rather than rounded. `as i64` saturates, so `i64::MAX`, which rounds up to
/// `2^63`, would compare equal; the half-open bound rules that out.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn exact_float(i: i64) -> Option<f64> {
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    let f = i as f64;
    ((-LIMIT..LIMIT).contains(&f) && f as i64 == i).then_some(f)
}

/// Whether int `i` converts to the bigint type `t` (for a literal, `i` must be its value).
fn int_fits_bigint_literal(i: i64, t: &TypeObject) -> bool {
    bigint_literal(t).is_none_or(|lit| bigint_is_literal(lit, i < 0, &[i.unsigned_abs()]))
}

/// Whether `d`'s own type is exactly `t` (for literals, also the same value).
fn own_type_matches(d: &Dyn<'_>, t: &TypeObject) -> bool {
    match (d, t.kind) {
        (Dyn::Bigint(neg, limbs), TypeKind::Bigint) => check_bigint_literal(t, *neg, limbs).is_ok(),
        (Dyn::Null, TypeKind::Null)
        | (Dyn::Bool(_), TypeKind::Bool)
        | (Dyn::Int(_), TypeKind::Int)
        | (Dyn::Float(_), TypeKind::Float)
        | (Dyn::Str(_), TypeKind::String)
        | (Dyn::Bytes(_), TypeKind::Bytes)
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
        (Dyn::Handle(_, tg, c), TypeKind::Class) => *tg == tag::INSTANCE && ptr::eq(*c, t.class),
        (Dyn::Handle(_, tg, _), TypeKind::Function) => tag::is_callable_tag(*tg),
        (Dyn::HostFn(..), TypeKind::Function) => true,
        (Dyn::HostValue(_), TypeKind::Class) => is_host_value_class(t.class),
        (Dyn::Handle(_, tg, _), TypeKind::Future) => *tg == tag::FUTURE,
        _ => false,
    }
}

fn describe_kind(t: &TypeObject) -> String {
    match t.kind {
        TypeKind::Class | TypeKind::Enum => format!("`{}`", class_name(t.class)),
        TypeKind::Array => "list".to_string(),
        TypeKind::Bigint if let Some(lit) = bigint_literal(t) => format!("the literal {lit}n"),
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
