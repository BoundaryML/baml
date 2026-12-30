//! Bytes → BAML values (host to library).
//!
//! The library calls only
//! [`decode_arguments`], [`decode_callable_arguments`] and [`decode_reply`].
//!
//! Two steps:
//!
//! 1. **Read** the bytes into a `Dyn` tree against the declared [`Ty`]: no
//!    heap allocation (strings and bytes borrow the input; handles are
//!    resolved and their kind recorded). Every length is checked against the
//!    bytes left, nesting is limited to [`MAX_DEPTH`], and the number of
//!    values is bounded by the input size (see [`Reader`]).
//! 2. **Build** the tree on the heap as the declared type, which is where the
//!    union rule picks members and every value is checked against its
//!    declared type. A value that does not fit is a refusal, never a crash.
//!
//! Heap access: `baml_native_rt` (`__glue`) where it has the operation, and
//! public `bex2_abi` / `bex2_heap` / `bex2_runtime::ops` API where it does
//! not (typed list and map allocation with a run-time element type,
//! `alloc_type` for that type, `alloc_instance` with type arguments for
//! generic classes, bigints from limbs). Every value made here is pushed on
//! the worker's root stack before the next allocation; the values left in
//! `args` are unrooted and handed to the trampoline with no allocation in
//! between. Nothing writes a heap slot except through an API that applies
//! the write barrier (`alloc_instance`, `array_push`, `map_set`, the
//! `native_rt` allocators).

use std::{borrow::Cow, sync::Arc};

use baml_type::RealizedTy;
use bex2_abi::{
    OSWorker, TAG_OBJ_ARRAY, TAG_OBJ_TUPLE, TAG_OBJ_TYPE, value_as_raw_ptr, value_layout,
};
use bex2_embed::heap::Worker;
use bex2_heap::instance_to_value;
use bex2_heap_types::{ClassObject, Object, ObjectLayout, ThinPtr, TypeObject, Value};

use crate::{
    encode::class_of,
    engine::Cx,
    format::{
        ARG_HANDLE, ARG_MIXED, ARG_OMITTED, ARG_PRESENT, FUNCTION_ARG_HANDLE, FUNCTION_ARG_HOST,
        MAX_DEPTH, Reader, VALUE_HANDLE, VALUE_INLINE, dyn_tag, handle_kind,
    },
    handles::{Accepted, HandleTable, Origin},
    hostfn::{REPLY_HOST_ERROR, REPLY_PANIC, REPLY_RETURNED, REPLY_THREW},
    hostvalue,
    program::{FnTy, FuncId, Lit, Program, RuntimeType, Ty, TypeId, TypeKind},
    scan::{
        self, flat_view, host_callable, is_host_value_type, is_mixed_handle_bearing, substitute,
    },
};

/// What every decode of one call reads: the program, the handle table,
/// the call the bytes belong to (host closures and host values made from
/// them record it, for host calls and drop events), when the bytes were
/// accepted (a handle whose release is pending resolves only for bytes
/// accepted before the release), and whether host closures created during
/// this decode operate in Bridge3 `ref_mode` (passing `*Ref` args and
/// accepting mixed replies).
pub struct Inputs<'a> {
    pub program: &'a Program,
    pub handles: &'a HandleTable,
    pub call: u64,
    pub at: Accepted,
    pub ref_mode: bool,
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
    if needs_deep_stack(bytes) {
        return on_deep_stack(|| decode_arguments(inputs, cx, func, bytes, args));
    }
    inputs.handles.attach_from_worker(cx.worker());
    // Host calls from this call's task (and the tasks it spawns) name it.
    crate::hostfn::tag_running_call(cx, inputs.call);
    let Some(f) = inputs.program.function(func) else {
        return Err(format!("no function with id {func}"));
    };
    if f.params
        .iter()
        .any(|p| may_carry_host_values(inputs.program, &p.ty, 0))
    {
        inputs.handles.open_call_host_values(inputs.call);
    }
    let mut d = Decoder::new(inputs, cx, bytes, true, Shape::Export(func));
    let mark = d.w().root_mark();
    let r = (|| {
        let mut slots: Vec<Option<usize>> = Vec::with_capacity(f.params.len());
        for p in &f.params {
            let name = &p.name;
            let marker =
                d.r.u8()
                    .map_err(|_| format!("missing required argument `{name}`"))?;
            match marker {
                ARG_OMITTED if p.has_default => slots.push(None),
                ARG_OMITTED => return Err(format!("missing required argument `{name}`")),
                ARG_PRESENT => {
                    let v = if is_direct_typed(inputs.program, &p.ty) {
                        d.decode_typed_direct(&p.ty, 0)
                            .map_err(|e| format!("argument `{name}`: {e}"))?
                    } else {
                        let dv = d
                            .read_typed_dyn(&p.ty, 0, false)
                            .map_err(|e| format!("argument `{name}`: {e}"))?;
                        d.build(&dv, &p.ty, 0)
                            .map_err(|e| format!("argument `{name}`: {e}"))?
                    };
                    slots.push(Some(d.w().push_root(v)));
                }
                ARG_HANDLE => {
                    let dv = d
                        .read_arg_handle(&p.ty)
                        .map_err(|e| format!("argument `{name}`: {e}"))?;
                    let v = d
                        .build(&dv, &p.ty, 0)
                        .map_err(|e| format!("argument `{name}`: {e}"))?;
                    slots.push(Some(d.w().push_root(v)));
                }
                ARG_MIXED => {
                    let dv = d
                        .read_typed_dyn(&p.ty, 0, true)
                        .map_err(|e| format!("argument `{name}`: {e}"))?;
                    let v = d
                        .build(&dv, &p.ty, 0)
                        .map_err(|e| format!("argument `{name}`: {e}"))?;
                    slots.push(Some(d.w().push_root(v)));
                }
                other => {
                    return Err(format!(
                        "argument `{name}`: invalid presence byte {other} (expected 0..=3)"
                    ));
                }
            }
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

/// Decodes the arguments of a call through a function value (target kind
/// 1): a `u32` count, then self-describing values checked against `fn_ty`.
pub fn decode_callable_arguments(
    inputs: &Inputs<'_>,
    cx: &mut Cx,
    fn_ty: &FnTy,
    bytes: &[u8],
    args: &mut Vec<Value>,
) -> Result<(), String> {
    if needs_deep_stack(bytes) {
        return on_deep_stack(|| decode_callable_arguments(inputs, cx, fn_ty, bytes, args));
    }
    inputs.handles.attach_from_worker(cx.worker());
    crate::hostfn::tag_running_call(cx, inputs.call);
    if fn_ty
        .params
        .iter()
        .any(|t| may_carry_host_values(inputs.program, t, 0))
    {
        inputs.handles.open_call_host_values(inputs.call);
    }
    let mut d = Decoder::new(inputs, cx, bytes, true, Shape::Callable(fn_ty.clone()));
    let mark = d.w().root_mark();
    let r = (|| {
        let count = d.r.u32()? as usize;
        if count != fn_ty.params.len() {
            return Err(format!(
                "this function value takes {} arguments, got {count}",
                fn_ty.params.len()
            ));
        }
        let mut slots = Vec::with_capacity(count);
        for (i, ty) in fn_ty.params.iter().enumerate() {
            let dv = d
                .read_dyn_as(ty, 0)
                .map_err(|e| format!("argument {i}: {e}"))?;
            let v = d
                .build(&dv, ty, 0)
                .map_err(|e| format!("argument {i}: {e}"))?;
            slots.push(d.w().push_root(v));
        }
        if d.r.remaining() != 0 {
            return Err(format!(
                "{} trailing bytes after the last argument",
                d.r.remaining()
            ));
        }
        let w = d.w();
        args.clear();
        args.extend(slots.iter().map(|i| w.get_root(*i)));
        Ok(())
    })();
    d.w().pop_roots_to(mark);
    d.report_unkept(r.is_err());
    r
}

/// Decodes a single value of declared type `ty` encoded in Bridge3 mixed mode
/// (`VALUE_INLINE` / `VALUE_HANDLE` before handle-bearing types). Used by
/// `baml_lib_field_set`, `baml_lib_list_{set,insert,push}`, and
/// `baml_lib_map_{has,get,set,delete}`.
pub fn decode_value_mixed(
    inputs: &Inputs<'_>,
    cx: &mut Cx,
    ty: &Ty,
    bytes: &[u8],
) -> Result<Value, String> {
    if needs_deep_stack(bytes) {
        return on_deep_stack(|| decode_value_mixed(inputs, cx, ty, bytes));
    }
    inputs.handles.attach_from_worker(cx.worker());
    let mut d = Decoder::new(inputs, cx, bytes, false, Shape::None);
    let r = (|| {
        let dv = d.read_typed_dyn(ty, 0, true)?;
        if d.r.remaining() != 0 {
            return Err(format!("{} trailing bytes after value", d.r.remaining()));
        }
        d.build(&dv, ty, 0)
    })();
    d.report_unkept(r.is_err());
    r
}

/// Decodes an inline allocation payload for `ty` (fields of a class/generic,
/// elements of a list/tuple, entries of a map, or bytes/string/bigint body),
/// with all nested children encoded in Bridge3 mixed mode (`VALUE_INLINE` /
/// `VALUE_HANDLE`). Used by `baml_lib_alloc` and `baml_lib_alloc_typed`.
pub fn decode_alloc_inline(
    inputs: &Inputs<'_>,
    cx: &mut Cx,
    ty: &Ty,
    bytes: &[u8],
) -> Result<Value, String> {
    if needs_deep_stack(bytes) {
        return on_deep_stack(|| decode_alloc_inline(inputs, cx, ty, bytes));
    }
    inputs.handles.attach_from_worker(cx.worker());
    let mut d = Decoder::new(inputs, cx, bytes, false, Shape::None);
    let r = (|| {
        let dv = d.read_typed_inline_body(ty, 0, true)?;
        if d.r.remaining() != 0 {
            return Err(format!(
                "{} trailing bytes after allocation payload",
                d.r.remaining()
            ));
        }
        d.build(&dv, ty, 0)
    })();
    d.report_unkept(r.is_err());
    r
}

/// Decodes a host function's reply (`status`, `bytes`) against the
/// function type BAML code declared: status 0 a returned value (checked
/// against the result type), 1 a thrown value (against the throws type), 2
/// a host error (`baml.errors.HostCallable` in the typed form; allowed
/// where the throws type takes that class), 3 a panic (a string, a listed
/// `baml.panics` instance, or a runtime panic in the tag 13 form the
/// library reports it in). Anything else is an error (a contract violation
/// for the caller to report).
pub fn decode_reply(
    inputs: &Inputs<'_>,
    cx: &mut Cx,
    fn_ty: &FnTy,
    status: u32,
    bytes: &[u8],
) -> Result<Reply, String> {
    if needs_deep_stack(bytes) {
        return on_deep_stack(|| decode_reply(inputs, cx, fn_ty, status, bytes));
    }
    let mut d = Decoder::new(inputs, cx, bytes, true, Shape::Reply(status, fn_ty.clone()));
    let r = (|| match status {
        REPLY_RETURNED => d.reply_value(&fn_ty.ret).map(Reply::Returned),
        REPLY_THREW => {
            if fn_ty.throws == Ty::Never {
                return Err("the function type declares `throws never`".to_string());
            }
            d.reply_value(&fn_ty.throws).map(Reply::Threw)
        }
        REPLY_HOST_ERROR => d.host_error(&fn_ty.throws).map(Reply::Threw),
        REPLY_PANIC => d.panic_reply().map(Reply::Threw),
        other => Err(format!("unknown reply status {other}")),
    })();
    d.report_unkept(r.is_err());
    r
}

// ----------------------------------------------------------------------------
// Depth and the task stack
// ----------------------------------------------------------------------------
//
// The decoder, the encoder and the scanner recurse once per nesting level of
// the value (at most 256, the format's limit). A BAML task's stack is small
// (256 KiB by default) and a debug build's frames are large, so a value nested
// a few dozen levels deep would overflow it. Deep work runs instead on a
// large stack of this thread's own (16 MiB, demand-paged, a guard page
// below), entered with the crate's stack switch: the decoder and the scanner
// when the input is longer than `DEEP_INPUT` bytes (a shorter one cannot nest
// more than 16 levels: every level costs at least 4 bytes), the encoder when
// it reaches depth `DEEP_DEPTH`. Nothing parks while it runs, so the task
// cannot move to another thread meanwhile; the collector walks compiled
// frames through their anchors, never the Rust frames, so the stack the Rust
// code runs on does not matter to it. Only targets that switch tasks run
// code on task stacks: elsewhere every call runs inline on a 4 MiB guest
// stack.

/// Inputs longer than this decode (and scan) on the deep stack.
const DEEP_INPUT: usize = 64;
/// The encoder moves to the deep stack at this depth.
pub(crate) const DEEP_DEPTH: usize = 16;
/// Size of a thread's deep stack.
const DEEP_STACK: usize = 16 * 1024 * 1024;

thread_local! {
    static DEEP: std::cell::RefCell<Option<bex2_scheduler::BexTaskStack>> =
        const { std::cell::RefCell::new(None) };
    static ON_DEEP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether decoding (or scanning) `bytes` should move to the deep stack.
pub(crate) fn needs_deep_stack(bytes: &[u8]) -> bool {
    crate::engine::TASK_SWITCHING && bytes.len() > DEEP_INPUT && !ON_DEEP.with(std::cell::Cell::get)
}

/// Whether the code runs on a stack too small for deep work (see above).
pub(crate) fn off_deep_stack() -> bool {
    crate::engine::TASK_SWITCHING && !ON_DEEP.with(std::cell::Cell::get)
}

/// Runs `f` on this thread's deep stack (allocated on first use). A panic in
/// `f` panics again here, on the caller's stack.
pub(crate) fn on_deep_stack<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
    {
        let top = DEEP.with(|d| {
            d.borrow_mut()
                .get_or_insert_with(|| bex2_scheduler::BexTaskStack::allocate(DEEP_STACK))
                .stack_hi()
        });
        let mut f = Some(f);
        let mut out = None;
        let mut run = || {
            ON_DEEP.with(|o| o.set(true));
            if let Some(f) = f.take() {
                out = Some(f());
            }
        };
        // SAFETY: this thread's own stack, used by nothing else while `f`
        // runs (re-entry stays on it: `ON_DEEP`).
        let ok = unsafe { bex2_embed::inline::run_on_stack(top, &mut run) };
        ON_DEEP.with(|o| o.set(false));
        match out {
            Some(r) if ok => r,
            _ => panic!("the library panicked on its deep stack"),
        }
    }
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    f()
}

/// The layout of the bytes a decoder reads, for the scan of refused bytes.
enum Shape {
    Export(FuncId),
    Callable(FnTy),
    Reply(u32, FnTy),
    /// Direct single-value decode (`decode_value_mixed` / `decode_alloc_inline`).
    None,
}

/// What a handle's value is, recorded when the handle is read (including
/// reified runtime type metadata for H8 invariance validation).
#[derive(Clone, Debug, PartialEq, Eq)]
enum HKind {
    Function,
    Future,
    /// An instance (plain or Rust-backed) of the class at this address, plus its
    /// reified runtime type arguments (empty for non-generic classes).
    Instance(usize, Vec<RealizedTy<bex2_heap_types::TypeHead>>),
    /// An `ArrayObject` with its reified element type.
    List(RealizedTy<bex2_heap_types::TypeHead>),
    /// A `MapObject` with its reified `(key, value)` types.
    Map(
        RealizedTy<bex2_heap_types::TypeHead>,
        RealizedTy<bex2_heap_types::TypeHead>,
    ),
    /// A `TupleObject` with its reified element types.
    Tuple(Vec<RealizedTy<bex2_heap_types::TypeHead>>),
    Bytes,
    String,
    BigInt,
    Other,
}

/// A value read from the bytes, before it is built on the heap.
#[derive(Debug)]
enum Dyn<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(Text<'a>),
    Bytes(&'a [u8]),
    Bigint(bool, Vec<u64>),
    List(Vec<Dyn<'a>>),
    Map(Vec<(Dyn<'a>, Dyn<'a>)>),
    Tuple(Vec<Dyn<'a>>),
    /// An instance of listed class `id` (with the type arguments it was read
    /// under, for a generic class), its fields read in the typed form.
    Instance(TypeId, Vec<Ty>, Vec<Dyn<'a>>),
    Handle(u64, HKind),
    /// A host function id (index into `Decoder::fns`), and its exact type.
    HostFn(usize, FnTy),
    Enum(TypeId, u32),
    /// A union value the host gave with its member index (tag 16), read in
    /// that member's typed form.
    Member(u32, Box<Dyn<'a>>),
    /// A host value (tag 17): the index of its token in `Decoder::tokens`.
    HostValue(usize),
    /// A `reflect.Type` value, read from its description (tag 18, or the
    /// typed form of `type`).
    TypeVal(Ty),
}

/// A string in the tree: borrowed from the input, or a literal type's own
/// string (shared with the type, so reading it copies nothing).
#[derive(Debug)]
enum Text<'a> {
    Borrowed(&'a str),
    Shared(Arc<str>),
}

impl std::ops::Deref for Text<'_> {
    type Target = str;
    fn deref(&self) -> &str {
        match self {
            Text::Borrowed(s) => s,
            Text::Shared(s) => s,
        }
    }
}

impl PartialEq<String> for Text<'_> {
    fn eq(&self, other: &String) -> bool {
        **self == **other
    }
}

impl Text<'_> {
    fn into_owned(self) -> String {
        match self {
            Text::Borrowed(s) => s.to_string(),
            Text::Shared(s) => s.to_string(),
        }
    }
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
            Dyn::TypeVal(_) => "type",
        }
    }
}

struct Decoder<'a, 'c> {
    program: &'a Program,
    handles: &'a HandleTable,
    call: u64,
    at: Accepted,
    cx: &'c mut Cx,
    /// The whole input (for the scan of refused bytes).
    bytes: &'a [u8],
    r: Reader<'a>,
    /// Host functions are accepted (exported functions' arguments only).
    host_fns: bool,
    /// Whether host closures created during this decode run in Bridge3 `ref_mode`
    /// (passing `*Ref` args and accepting mixed replies).
    ref_mode: bool,
    /// Every host value token read, and whether its object was made. A token
    /// read but not kept is reported dropped at the end, so the host's count
    /// for it balances.
    tokens: Vec<(u64, bool)>,
    /// Every host function id read, and whether its closure was made.
    fns: Vec<(u64, bool)>,
    /// Every handle id read, in byte order (for the scanner cross-check).
    handles_read: Vec<u64>,
    shape: Shape,
    reported: bool,
    /// Reused for the values an instance or a list is allocated from (read
    /// from the root stack just before the allocation), so building one
    /// needs no vector of its own.
    scratch: Vec<Value>,
    /// Run-time type objects made in this call, by type: one per list or
    /// map type rather than one per value. Each slot is an external root of
    /// the worker from when it is filled until the decoder is dropped.
    types: TypeCache,
    /// When `true` (only during pass-through `REPLY_PANIC` fallback), union
    /// fields of a listed panic instance are read in the library's output
    /// union form (`u32 member_index` + typed member, without `dyn_tag::MEMBER`),
    /// so panics with union fields (e.g. `DivisionByZero.dividend: int | bigint`)
    /// round-trip verbatim when a host forwards raw `PANICKED` bytes.
    output_unions: bool,
}

/// Up to [`TypeCache::SLOTS`] type objects, each rooted through its slot.
struct TypeCache {
    keys: Vec<Ty>,
    /// Heap memory, so a slot's address stays put when the decoder moves;
    /// made on the first type object cached, so a call that makes none
    /// pays nothing.
    slots: Option<Box<[Value; TypeCache::SLOTS]>>,
    /// The worker's external-root mark before the first slot was rooted.
    mark: Option<usize>,
}

impl TypeCache {
    const SLOTS: usize = 8;

    fn new() -> Self {
        Self {
            keys: Vec::new(),
            slots: None,
            mark: None,
        }
    }
}

impl Drop for Decoder<'_, '_> {
    fn drop(&mut self) {
        // Normally reported already; after a Rust panic in the decoder, as
        // refused bytes.
        self.report_unkept(true);
        // The cached type objects' roots.
        if let Some(mark) = self.types.mark {
            self.cx.worker().pop_external_roots_to(mark);
        }
    }
}

/// Maximum type-graph nodes visited when checking direct-decode eligibility so
/// shared DAG-shaped class graphs never incur exponential traversal time.
const DIRECT_TYPED_BUDGET: usize = 256;

/// True when a typed value of `ty` can be decoded straight into BAML heap
/// [`Value`]s without building an intermediate [`Dyn`] tree: no unions,
/// interfaces, `unknown`, host values, handles, recursive aliases, or generic
/// class arguments anywhere inside `ty`.
fn is_direct_typed(program: &Program, ty: &Ty) -> bool {
    let mut budget = DIRECT_TYPED_BUDGET;
    is_direct_typed_bounded(program, ty, 0, &mut budget)
}

fn is_direct_typed_bounded(program: &Program, ty: &Ty, depth: usize, budget: &mut usize) -> bool {
    if depth >= MAX_DEPTH || *budget == 0 {
        return false;
    }
    *budget -= 1;
    match ty {
        Ty::Int | Ty::Float | Ty::Bool | Ty::Null | Ty::String | Ty::Bytes | Ty::Enum(_) => true,
        Ty::Alias(_, body) => is_direct_typed_bounded(program, body, depth + 1, budget),
        Ty::Optional(inner) => {
            let (members, _) = flat_view(ty);
            matches!(members, [only] if is_direct_typed_bounded(program, only, depth + 1, budget))
                && !matches!(inner.as_ref(), Ty::Optional(_) | Ty::Union(_) | Ty::Null)
        }
        Ty::List(elem) => is_direct_typed_bounded(program, elem, depth + 1, budget),
        Ty::Class(id) => {
            if is_host_value_type(program, *id) {
                return false;
            }
            let def = program.type_def(*id);
            matches!(def.runtime, RuntimeType::Class(_))
                && match &def.kind {
                    TypeKind::Class { fields } => fields
                        .iter()
                        .all(|f| is_direct_typed_bounded(program, &f.ty, depth + 1, budget)),
                    _ => false,
                }
        }
        _ => false,
    }
}

/// True when a value of type `ty` can be or bring in a `baml.host.Value`:
/// one itself, `unknown` or an interface (any value), a function value (a
/// host function's reply), or a class with such a field, at any depth
/// (classes followed `MAX_CLASS_DEPTH` deep, then assumed to). A call with
/// such a parameter gets a table so a token arriving twice within it is one
/// object.
fn may_carry_host_values(program: &Program, ty: &Ty, depth: usize) -> bool {
    const MAX_CLASS_DEPTH: usize = 8;
    let any = |ts: &[Ty]| ts.iter().any(|t| may_carry_host_values(program, t, depth));
    let fields = |id: TypeId| {
        depth >= MAX_CLASS_DEPTH
            || program
                .fields(id)
                .iter()
                .any(|f| may_carry_host_values(program, &f.ty, depth + 1))
    };
    match ty {
        Ty::HostValue
        | Ty::Unknown
        | Ty::Interface(_)
        | Ty::AliasRef(_)
        | Ty::Function(_)
        | Ty::Future(..)
        | Ty::Erased
        | Ty::TypeParam(_)
        | Ty::Projection(..) => true,
        Ty::Alias(_, body) => may_carry_host_values(program, body, depth),
        Ty::List(i) | Ty::Optional(i) => may_carry_host_values(program, i, depth),
        Ty::Map(k, v) => {
            may_carry_host_values(program, k, depth) || may_carry_host_values(program, v, depth)
        }
        Ty::Tuple(ts) | Ty::Union(ts) => any(ts),
        Ty::Generic(id, ts) => any(ts) || fields(*id),
        Ty::Class(id) => fields(*id),
        _ => false,
    }
}

fn nested() -> String {
    format!("value is nested deeper than {MAX_DEPTH} levels")
}

fn refuse_erased() -> String {
    "this position has a type the compiled code does not know at run time (a type \
     parameter, a recursive type alias, or a resource, prompt or associated type), so the \
     library cannot check a value for it"
        .to_string()
}

impl<'a, 'c> Decoder<'a, 'c> {
    fn new(
        inputs: &Inputs<'a>,
        cx: &'c mut Cx,
        bytes: &'a [u8],
        host_fns: bool,
        shape: Shape,
    ) -> Self {
        Self {
            program: inputs.program,
            handles: inputs.handles,
            call: inputs.call,
            at: inputs.at,
            cx,
            bytes,
            r: Reader::new(bytes),
            host_fns,
            ref_mode: inputs.ref_mode,
            tokens: Vec::new(),
            fns: Vec::new(),
            handles_read: Vec::new(),
            shape,
            reported: false,
            scratch: Vec::new(),
            types: TypeCache::new(),
            output_unions: false,
        }
    }

    /// The values of root slots `start..start + n`, in the reused buffer.
    /// The caller puts the buffer back with `self.scratch = buf`.
    fn root_values(&mut self, start: usize, n: usize) -> Vec<Value> {
        let mut buf = std::mem::take(&mut self.scratch);
        buf.clear();
        let w = self.w();
        buf.extend((start..start + n).map(|i| w.get_root(i)));
        buf
    }

    fn w(&mut self) -> &mut OSWorker {
        self.cx.worker()
    }

    /// Reports every token (and host function id) read whose object was not
    /// made. When the bytes were refused (`failed`), also every one after
    /// the point where decoding stopped, found by a scan of the whole input
    /// (it reads the same layout, so its first ids are the ones read here).
    fn report_unkept(&mut self, failed: bool) {
        if std::mem::replace(&mut self.reported, true) {
            return;
        }
        if !failed {
            self.cross_check();
        }
        let found = if failed {
            match &self.shape {
                Shape::Export(id) => scan::export_args(self.program, *id, self.bytes),
                Shape::Callable(f) => scan::callable_args(self.program, f, self.bytes),
                Shape::Reply(status, f) => {
                    scan::reply_mode(self.program, f, *status, self.bytes, self.ref_mode)
                }
                Shape::None => scan::Found::default(),
            }
        } else {
            scan::Found::default()
        };
        debug_assert!(
            std::thread::panicking()
                || found.host_values.len() < self.tokens.len()
                || found
                    .host_values
                    .iter()
                    .zip(&self.tokens)
                    .all(|(a, (b, _))| a == b),
            "the scan reads the decoder's layout"
        );
        let call = self.call;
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

    fn enter(&mut self, depth: usize) -> Result<(), String> {
        if depth >= MAX_DEPTH {
            return Err(nested());
        }
        self.r.charge()
    }

    /// Debug builds: the scanner walks accepted bytes exactly as the decoder
    /// read them (same tags, same union rule), so on bytes the decoder took
    /// whole it must find the same host value tokens, host function ids and
    /// handles, in the same order.
    fn cross_check(&self) {
        if !cfg!(debug_assertions) || std::thread::panicking() {
            return;
        }
        let found = match &self.shape {
            Shape::Export(id) => scan::export_args(self.program, *id, self.bytes),
            Shape::Callable(f) => scan::callable_args(self.program, f, self.bytes),
            Shape::Reply(status, f) => {
                scan::reply_mode(self.program, f, *status, self.bytes, self.ref_mode)
            }
            Shape::None => return,
        };
        let tokens: Vec<u64> = self.tokens.iter().map(|t| t.0).collect();
        let fns: Vec<u64> = self.fns.iter().map(|t| t.0).collect();
        assert_eq!(
            found.host_values, tokens,
            "scanner and decoder disagree on host values"
        );
        assert_eq!(
            found.host_fns, fns,
            "scanner and decoder disagree on host functions"
        );
        assert_eq!(
            found.handles, self.handles_read,
            "scanner and decoder disagree on handles"
        );
    }

    // ------------------------------------------------------------------
    // Replies
    // ------------------------------------------------------------------

    /// One self-describing value read against `ty`, no trailing bytes.
    fn reply_value(&mut self, ty: &Ty) -> Result<Value, String> {
        let dv = self.read_dyn_as(ty, 0)?;
        if self.r.remaining() != 0 {
            return Err(format!("{} trailing bytes", self.r.remaining()));
        }
        self.build(&dv, ty, 0)
    }

    /// A host error: `baml.errors.HostCallable` in the typed form, thrown
    /// where the declared throws type takes that class.
    fn host_error(&mut self, throws: &Ty) -> Result<Value, String> {
        let Some(id) = host_callable(self.program) else {
            return Err(
                "the host replied with a host error, and this library has no \
                 `baml.errors.HostCallable`"
                    .to_string(),
            );
        };
        self.enter(0)?;
        let dv = self
            .read_class_dyn(id, &[], 0, false)
            .map_err(|e| format!("the host error does not parse: {e}"))?;
        if self.r.remaining() != 0 {
            return Err(format!(
                "{} trailing bytes after the host error",
                self.r.remaining()
            ));
        }
        let field = |name: &str| -> Option<String> {
            let Dyn::Instance(_, _, values) = &dv else {
                return None;
            };
            self.program
                .fields(id)
                .iter()
                .zip(values)
                .find_map(|(f, v)| match v {
                    Dyn::Str(s) if f.name == name => Some(s.to_string()),
                    _ => None,
                })
        };
        let accepts = match throws {
            Ty::Unknown => true,
            Ty::Class(c) => *c == id,
            Ty::Optional(_) | Ty::Union(_) => flat_view(throws).0.contains(&Ty::Class(id)),
            _ => false,
        };
        if !accepts {
            return Err(format!(
                "the host raised an error ({}{}), and the function type's throws type does not \
                 accept `baml.errors.HostCallable`",
                field("class_name").unwrap_or_default(),
                field("language")
                    .map(|l| format!(", {l}"))
                    .unwrap_or_default(),
            ));
        }
        self.build(&dv, &Ty::Class(id), 0)
            .map_err(|e| format!("the host error does not fit: {e}"))
    }

    /// A panic reply: a string (raised marked as a panic), an instance of a
    /// listed `baml.panics` class, or a runtime panic in the tag 13 form the
    /// library reports, raised as the runtime raised it.
    fn panic_reply(&mut self) -> Result<Value, String> {
        if self.r.peek_u8() == Some(dyn_tag::UNLISTED_INSTANCE) {
            let msg = self.read_runtime_panic()?;
            if self.r.remaining() != 0 {
                return Err(format!("{} trailing bytes", self.r.remaining()));
            }
            return Ok(self.w().alloc_string_val(&msg).with_panic());
        }
        let dv = match self.read_dyn(0) {
            Ok(dv) if self.r.remaining() == 0 => dv,
            first_res if self.bytes.first() == Some(&dyn_tag::INSTANCE) => {
                // Retry in output-union mode for verbatim pass-through of a
                // library-encoded panic class with a union field (such as
                // `baml.panics.DivisionByZero { dividend: int | bigint }`).
                self.r = Reader::new(self.bytes);
                self.tokens.clear();
                self.fns.clear();
                self.handles_read.clear();
                self.output_unions = true;
                let retry = self.read_dyn(0);
                self.output_unions = false;
                match retry {
                    Ok(dv) if self.r.remaining() == 0 => dv,
                    _ => {
                        let dv = first_res?;
                        if self.r.remaining() != 0 {
                            return Err(format!("{} trailing bytes", self.r.remaining()));
                        }
                        dv
                    }
                }
            }
            first_res => {
                let dv = first_res?;
                if self.r.remaining() != 0 {
                    return Err(format!("{} trailing bytes", self.r.remaining()));
                }
                dv
            }
        };
        match &dv {
            Dyn::Str(s) => Ok(self.w().alloc_string_val(s).with_panic()),
            Dyn::Instance(id, ..) if self.is_panic_class(*id) => {
                Ok(self.build_dynamic(&dv, 0)?.with_panic())
            }
            other => Err(format!(
                "a panic must be a string or an instance of a `baml.panics` class, found {}",
                value_text(self.program, other)
            )),
        }
    }

    fn is_panic_class(&self, id: TypeId) -> bool {
        match self.program.type_def(id).runtime {
            RuntimeType::Class(c) => unsafe { c.as_ref() }
                .kind()
                .contains(bex2_heap_types::ClassKind::PANIC),
            _ => false,
        }
    }

    /// Reads a panic in the tag 13 form the library reports runtime panics
    /// in and returns the runtime's message string for it.
    fn read_runtime_panic(&mut self) -> Result<String, String> {
        self.enter(0)?;
        let _ = self.r.u8()?;
        let name = self.r.str()?;
        let (n, _) = self.r.count()?;
        let mut fields: Vec<(&str, String)> = Vec::new();
        for _ in 0..n {
            let field = self.r.str()?;
            let v = self.read_dyn(1)?;
            // The fields the library reports: `index` and `length` are
            // ints, `message` and `key` strings.
            let int_field = matches!(field, "index" | "length");
            let text = match v {
                Dyn::Str(s) if !int_field => s.into_owned(),
                Dyn::Int(i) if int_field => i.to_string(),
                other => {
                    return Err(format!(
                        "field `{field}` of a `{name}` panic: expected {}, found {}",
                        if int_field { "an int" } else { "a string" },
                        other.kind()
                    ));
                }
            };
            fields.push((field, text));
        }
        let listed = self
            .program
            .types
            .iter()
            .position(|t| t.qualified_name == name)
            .is_some_and(|i| self.is_panic_class(i as TypeId));
        if !listed && !name.starts_with("baml.panics.") {
            return Err(format!("`{name}` is not a `baml.panics` class"));
        }
        let refs: Vec<(&str, &str)> = fields.iter().map(|(f, v)| (*f, v.as_str())).collect();
        crate::encode::runtime_panic_message(name, &refs).ok_or_else(|| {
            format!(
                "a `{name}` panic with fields {:?} is not one the library reports in this form \
                 (send it as an instance, tag 10)",
                fields.iter().map(|(f, _)| *f).collect::<Vec<_>>()
            )
        })
    }

    // ------------------------------------------------------------------
    // Reading (no heap allocation)
    // ------------------------------------------------------------------

    fn read_token(&mut self) -> Result<usize, String> {
        let token = self.r.u64()?;
        self.tokens.push((token, false));
        Ok(self.tokens.len() - 1)
    }

    /// Tag 17 and a token (the typed form of a host value).
    fn read_host_value(&mut self) -> Result<usize, String> {
        match self.r.u8()? {
            dyn_tag::HOST_VALUE => self.read_token(),
            other => Err(format!(
                "expected a host value (tag {}), found tag {other}",
                dyn_tag::HOST_VALUE
            )),
        }
    }

    /// Reads tag 16 and a union member's number (its canonical position
    /// among the flat `members`, two or more). Returns the member's index in
    /// `members` (the order written, which the rest of the decoder uses).
    fn read_member<'m>(&mut self, members: &'m [Ty]) -> Result<(u32, &'m Ty), String> {
        let _ = self.r.u8()?;
        let idx = self.r.u32()?;
        let written = self
            .program
            .canonical_order(members)
            .get(idx as usize)
            .copied()
            .ok_or_else(|| {
                format!(
                    "union member {idx} does not exist (the union has {})",
                    members.len()
                )
            })?;
        Ok((written as u32, &members[written]))
    }

    /// What handle `id`'s value is (on the worker).
    fn handle_dyn(&self, id: u64) -> Result<Dyn<'a>, String> {
        let (v, _) = self
            .handles
            .resolve(id, self.at)
            .ok_or_else(|| format!("unknown or released handle {id:#x}"))?;
        Ok(Dyn::Handle(id, handle_kind_of(v)))
    }

    fn read_handle(&mut self) -> Result<Dyn<'a>, String> {
        let id = self.r.u64()?;
        self.handles_read.push(id);
        self.handle_dyn(id)
    }

    /// An opaque object's handle, checked to name an instance of `id`'s class.
    fn read_object_handle(&mut self, id: TypeId) -> Result<Dyn<'a>, String> {
        let d = self.read_handle()?;
        let want = match self.program.type_def(id).runtime {
            RuntimeType::Class(c) => c.addr().as_ptr() as usize,
            _ => 0,
        };
        if !matches!(d, Dyn::Handle(_, HKind::Instance(c, _)) if c == want) {
            return Err(format!(
                "the handle does not name a `{}`",
                self.program.type_def(id).qualified_name
            ));
        }
        Ok(d)
    }

    /// Reads a top-level `ARG_HANDLE` (`u64`) for declared type `ty`.
    /// Function and future handles are checked against their `Origin::Typed`.
    fn read_arg_handle(&mut self, ty: &Ty) -> Result<Dyn<'a>, String> {
        let mut inner = ty;
        loop {
            match inner {
                Ty::Alias(_, body) => inner = body,
                Ty::Optional(t) => inner = t,
                _ => break,
            }
        }
        match inner {
            Ty::Function(_) => self.read_typed_handle(inner, HKind::Function, "function value"),
            Ty::Future(..) => self.read_typed_handle(inner, HKind::Future, "future"),
            _ => self.read_handle(),
        }
    }

    /// Reads a `reflect.Type` value's description (`len`, UTF-8 JSON in the
    /// form `describe` writes types and `baml_lib_instantiate` reads them).
    fn read_type_description(&mut self) -> Result<Ty, String> {
        let text = self.r.str()?;
        let json: serde_json::Value = serde_json::from_str(text)
            .map_err(|e| format!("a type description is not JSON: {e}"))?;
        self.program
            .ty_from_describe(&json)
            .map_err(|e| format!("a type description: {e}"))
    }

    /// The `reflect.Type` value of described type `t` (a type object; on the
    /// runtime's current base it is allocated, on later ones interned).
    fn type_value(&mut self, t: &Ty) -> Result<Value, String> {
        let realized = self.program.realized(t).ok_or_else(|| {
            format!(
                "the type `{}` has no run-time form (a type parameter or an erased type)",
                type_text(self.program, t, 0)
            )
        })?;
        let obj = self.w().alloc_type(None, realized);
        // SAFETY: a fresh type object.
        Ok(unsafe { Value::object(TAG_OBJ_TYPE, obj.cast::<Object>()) })
    }

    /// Reads a function or future handle in a typed position (a whole
    /// parameter, a field, an element, a member) whose declared type is
    /// `ty`: accepted when the handle was issued under that type.
    fn read_typed_handle(&mut self, ty: &Ty, want: HKind, what: &str) -> Result<Dyn<'a>, String> {
        let id = self.r.u64()?;
        self.handles_read.push(id);
        let (v, origin) = self
            .handles
            .resolve(id, self.at)
            .ok_or_else(|| format!("unknown or released handle {id:#x}"))?;
        if handle_kind_of(v) != want {
            return Err(format!("the handle does not name a {what}"));
        }
        let ok = match &origin {
            Origin::Typed(issued) => {
                issued == ty
                    || match (issued, ty) {
                        // A parameter whose function type declares no throws
                        // (`unknown` at run time) takes a function value of
                        // any throws type; compiled code checks such a caught
                        // value before using it.
                        (Ty::Function(a), Ty::Function(b)) => {
                            b.throws == Ty::Unknown && a.params == b.params && a.ret == b.ret
                        }
                        _ => false,
                    }
            }
            _ => false,
        };
        if !ok {
            return Err(format!(
                "the {what} was not issued with the exact type declared here"
            ));
        }
        self.handle_dyn(id)
    }

    /// Reads a host function id (`u64`) in a typed position declared as
    /// `fn_ty`, at any depth (`None` where the value is self-describing:
    /// refused there).
    fn read_host_fn(&mut self, fn_ty: Option<&FnTy>) -> Result<Dyn<'a>, String> {
        let id = self.r.u64()?;
        // Recorded: an id read and not made a closure is reported dropped.
        self.fns.push((id, false));
        let idx = self.fns.len() - 1;
        if !crate::engine::TASK_SWITCHING {
            return Err("host functions need task switching, which this platform lacks".into());
        }
        if !self.host_fns {
            return Err("a host function cannot be passed here".into());
        }
        let Some(fn_ty) = fn_ty else {
            return Err(
                "a host function can only be passed where a function type is declared (not \
                 under `unknown`)"
                    .into(),
            );
        };
        if !fn_ty_exact(fn_ty) {
            return Err(
                "a host function can only be passed where the declared function type is exact \
                 (no type parameters, function values or futures)"
                    .into(),
            );
        }
        Ok(Dyn::HostFn(idx, fn_ty.clone()))
    }

    /// Reads one self-describing value whose declared type is `ty`: like
    /// [`Self::read_dyn`], but at every position whose declared type is a
    /// union with two or more flat members, at any depth the self-describing
    /// form reaches (list and tuple items, map keys and values), it also
    /// takes the member form (tag 16, then the member's typed form).
    fn read_dyn_as(&mut self, ty: &Ty, depth: usize) -> Result<Dyn<'a>, String> {
        match ty {
            Ty::Alias(_, body) => return self.read_dyn_as(body, depth),
            // Self-describing and plain, as `describe` says `unknown` there.
            Ty::AliasRef(_) => return self.read_dyn(depth),
            _ => {}
        }
        let next = self.r.peek_u8();
        match ty {
            Ty::Optional(_) | Ty::Union(_) => {
                let (members, _) = flat_view(ty);
                match members {
                    ms @ [_, _, ..] if next == Some(dyn_tag::MEMBER) => {
                        self.enter(depth)?;
                        let (idx, member) = self.read_member(ms)?;
                        let member = member.clone();
                        let inner = self.read_typed_dyn(&member, depth + 1, self.ref_mode)?;
                        Ok(Dyn::Member(idx, Box::new(inner)))
                    }
                    // `T?`: null, or a value of `T` (guided by `T`).
                    [only] if next != Some(dyn_tag::NULL) => {
                        let only = only.clone();
                        self.read_dyn_as(&only, depth)
                    }
                    _ => self.read_dyn(depth),
                }
            }
            Ty::List(elem) if matches!(next, Some(dyn_tag::LIST | dyn_tag::TUPLE)) => {
                self.enter(depth)?;
                let tag = self.r.u8()?;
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
            Ty::Tuple(types) if matches!(next, Some(dyn_tag::LIST | dyn_tag::TUPLE)) => {
                self.enter(depth)?;
                let tag = self.r.u8()?;
                let (n, cap) = self.r.count()?;
                let mut items = Vec::with_capacity(cap);
                for i in 0..n {
                    // Past the declared items the value does not fit; `build` says so.
                    items.push(self.read_dyn_as(types.get(i).unwrap_or(&Ty::Unknown), depth + 1)?);
                }
                Ok(if tag == dyn_tag::LIST {
                    Dyn::List(items)
                } else {
                    Dyn::Tuple(items)
                })
            }
            Ty::Map(kt, vt) if next == Some(dyn_tag::MAP) => {
                self.enter(depth)?;
                let _ = self.r.u8()?;
                let (n, cap) = self.r.count()?;
                let mut entries = Vec::with_capacity(cap / 2);
                for _ in 0..n {
                    let k = self.read_dyn_as(kt, depth + 1)?;
                    let v = self.read_dyn_as(vt, depth + 1)?;
                    entries.push((k, v));
                }
                Ok(Dyn::Map(entries))
            }
            // A function type or a future is declared here (a host
            // function's result, an argument of a call through a function
            // value): a handle is checked against it as in the typed form,
            // and a host function is made under it.
            Ty::Function(_) | Ty::Future(..)
                if matches!(next, Some(dyn_tag::HANDLE | dyn_tag::REF_HANDLE)) =>
            {
                self.enter(depth)?;
                let tag = self.r.u8()?;
                let d = if matches!(ty, Ty::Function(_)) {
                    self.read_typed_handle(ty, HKind::Function, "function value")?
                } else {
                    self.read_typed_handle(ty, HKind::Future, "future")?
                };
                let kind = self.r.u8()?;
                if kind > handle_kind::TUPLE {
                    return Err(format!("invalid handle kind {kind}"));
                }
                if tag == dyn_tag::REF_HANDLE {
                    let _ = self.r.u32()?;
                }
                Ok(d)
            }
            Ty::Function(fn_ty) if next == Some(dyn_tag::HOST_FUNCTION) => {
                self.enter(depth)?;
                let _ = self.r.u8()?;
                self.read_host_fn(Some(fn_ty))
            }
            _ => self.read_dyn(depth),
        }
    }

    /// Reads one self-describing value.
    fn read_dyn(&mut self, depth: usize) -> Result<Dyn<'a>, String> {
        self.enter(depth)?;
        let at = self.r.position();
        let t = self.r.u8()?;
        Ok(match t {
            dyn_tag::NULL => Dyn::Null,
            dyn_tag::BOOL => Dyn::Bool(self.r.bool()?),
            dyn_tag::INT => Dyn::Int(self.r.i64()?),
            dyn_tag::FLOAT => Dyn::Float(self.r.f64()?),
            dyn_tag::STRING => Dyn::Str(Text::Borrowed(self.r.str()?)),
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
                if id as usize >= self.program.types.len() {
                    return Err(format!("unknown type id {id}"));
                }
                if is_host_value_type(self.program, id) {
                    return Err(format!(
                        "a host value is sent as tag {} and its token, not as an instance",
                        dyn_tag::HOST_VALUE
                    ));
                }
                match self.program.type_def(id).kind {
                    TypeKind::Class { .. } | TypeKind::Opaque => {}
                    _ => return Err(format!("type id {id} is not a class")),
                }
                return self.read_class_dyn(id, &[], depth, false);
            }
            dyn_tag::ENUM => {
                let id = self.r.u32()?;
                if id as usize >= self.program.types.len() {
                    return Err(format!("unknown type id {id}"));
                }
                let idx = self.r.u32()?;
                self.check_variant(id, idx)?;
                Dyn::Enum(id, idx)
            }
            dyn_tag::HANDLE | dyn_tag::REF_HANDLE => {
                let d = self.read_handle()?;
                let kind = self.r.u8()?;
                if kind > handle_kind::TUPLE {
                    return Err(format!("invalid handle kind {kind}"));
                }
                if t == dyn_tag::REF_HANDLE {
                    let _ = self.r.u32()?;
                }
                // Function values and futures carry no type to check here
                // (a self-describing position, `unknown` included): they
                // cross back only where a function or future type is declared.
                if matches!(d, Dyn::Handle(_, HKind::Function | HKind::Future)) {
                    return Err(
                        "a function value or future can only be passed where its function or \
                         future type is declared (under `unknown` it carries no type)"
                            .to_string(),
                    );
                }
                d
            }
            dyn_tag::HOST_FUNCTION => self.read_host_fn(None)?,
            dyn_tag::HOST_VALUE => Dyn::HostValue(self.read_token()?),
            dyn_tag::TYPE => Dyn::TypeVal(self.read_type_description()?),
            dyn_tag::UNLISTED_INSTANCE | dyn_tag::UNLISTED_ENUM => {
                return Err(
                    "a host cannot send a value of a type that is not in the export table"
                        .to_string(),
                );
            }
            dyn_tag::MEMBER => {
                return Err(
                    "a union member (tag 16) where the declared type is not a union of two or \
                     more members"
                        .to_string(),
                );
            }
            other => return Err(format!("unknown value tag {other} at offset {at}")),
        })
    }

    fn check_variant(&self, id: TypeId, idx: u32) -> Result<(), String> {
        let def = self.program.type_def(id);
        let TypeKind::Enum { variants } = &def.kind else {
            return Err(format!("type id {id} is not an enum"));
        };
        if idx as usize >= variants.len() {
            return Err(format!(
                "variant index {idx} is out of range for enum `{}` ({} variants)",
                def.qualified_name,
                variants.len()
            ));
        }
        Ok(())
    }

    /// Tree-free direct decode for non-union typed shapes (`is_direct_typed`):
    /// reads bytes directly into BAML [`Value`]s without allocating an
    /// intermediate [`Dyn`] tree or `Vec<Dyn>`.
    fn decode_typed_direct(&mut self, ty: &Ty, depth: usize) -> Result<Value, String> {
        match ty {
            Ty::Alias(_, body) => return self.decode_typed_direct(body, depth),
            Ty::Optional(inner) => {
                if depth >= MAX_DEPTH {
                    return Err(nested());
                }
                if !self.r.present()? {
                    return Ok(Value::NULL);
                }
                return self.decode_typed_direct(inner, depth + 1);
            }
            _ => {}
        }
        self.enter(depth)?;
        match ty {
            Ty::Null => Ok(Value::NULL),
            Ty::Bool => Ok(Value::boolean(self.r.bool()?)),
            Ty::Int => Ok(Value::int(self.r.i64()?)),
            Ty::Float => Ok(Value::float(self.r.f64()?)),
            Ty::String => {
                let s = self.r.str()?;
                Ok(self.w().alloc_string_val(s))
            }
            Ty::Bytes => {
                let b = self.r.blob()?;
                Ok(self.w().alloc_bytes_val(b))
            }
            Ty::Enum(id) => {
                let idx = self.r.u32()?;
                self.check_variant(*id, idx)?;
                self.enum_value(*id, idx)
            }
            Ty::List(elem) => self.decode_list_direct(elem, depth),
            Ty::Class(id) => self.decode_class_direct(*id, depth),
            _ => unreachable!("is_direct_typed only permits direct non-union shapes"),
        }
    }

    fn decode_list_direct(&mut self, elem: &Ty, depth: usize) -> Result<Value, String> {
        let (n, cap) = self.r.count()?;
        if n > 0 && depth + 1 >= MAX_DEPTH {
            return Err(format!("[0]: {}", nested()));
        }
        // Bulk scalar list fast path: decode immediate `int`/`float`/`bool`
        // straight into `self.scratch` without per-element GC root pushes.
        if matches!(elem, Ty::Int | Ty::Float | Ty::Bool) {
            let elem_bytes = if matches!(elem, Ty::Bool) { 1 } else { 8 };
            if n.saturating_mul(elem_bytes) > self.r.remaining() {
                return Err("unexpected end of buffer".to_string());
            }
            let mark = self.w().root_mark();
            let r = (|| {
                let ty = self.type_object(elem).map(|v| self.w().push_root(v));
                let mut values = std::mem::take(&mut self.scratch);
                values.clear();
                values.reserve(n);
                match elem {
                    Ty::Int => {
                        for _ in 0..n {
                            self.r.charge()?;
                            values.push(Value::int(self.r.i64()?));
                        }
                    }
                    Ty::Float => {
                        for _ in 0..n {
                            self.r.charge()?;
                            values.push(Value::float(self.r.f64()?));
                        }
                    }
                    _ => {
                        for i in 0..n {
                            self.r.charge()?;
                            let b = self.r.bool().map_err(|e| format!("[{i}]: {e}"))?;
                            values.push(Value::boolean(b));
                        }
                    }
                }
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
            return r;
        }

        let mark = self.w().root_mark();
        let r = (|| {
            let ty = self.type_object(elem).map(|v| self.w().push_root(v));
            let first = self.w().root_mark();
            let _ = cap;
            for i in 0..n {
                let v = self
                    .decode_typed_direct(elem, depth + 1)
                    .map_err(|e| format!("[{i}]: {e}"))?;
                self.w().push_root(v);
            }
            let values = self.root_values(first, n);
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

    fn decode_class_direct(&mut self, id: TypeId, depth: usize) -> Result<Value, String> {
        let program = self.program;
        let def = program.type_def(id);
        let RuntimeType::Class(class) = def.runtime else {
            return Err("class without a run-time object".to_string());
        };
        let fields = program.fields(id);
        let mark = self.w().root_mark();
        let r = (|| {
            for f in fields {
                let v = self
                    .decode_typed_direct(&f.ty, depth + 1)
                    .map_err(|e| format!("field `{}`: {e}", f.name))?;
                self.w().push_root(v);
            }
            self.alloc_instance(class, mark, 0, fields.len())
        })();
        self.w().pop_roots_to(mark);
        r
    }

    /// Reads a value of declared type `ty` in the typed (or mixed) form.
    fn read_typed_dyn(&mut self, ty: &Ty, depth: usize, mixed: bool) -> Result<Dyn<'a>, String> {
        match ty {
            Ty::Alias(_, body) => return self.read_typed_dyn(body, depth, mixed),
            Ty::AliasRef(_) => return self.read_dyn(depth),
            Ty::Unknown => return self.read_dyn(depth),
            Ty::Interface(_) => return self.read_dyn(depth),
            Ty::Erased | Ty::Projection(..) | Ty::TypeParam(_) => return Err(refuse_erased()),
            Ty::Optional(_) | Ty::Union(_) => {
                // The flat view: a presence byte when null is in the type,
                // then the one member's typed form, or the member form (tag
                // 16), or the self-describing value.
                if depth >= MAX_DEPTH {
                    return Err(nested());
                }
                let (members, nullable) = flat_view(ty);
                if members.is_empty() || (nullable && !self.r.present()?) {
                    return Ok(Dyn::Null);
                }
                if let [only] = members {
                    return self.read_typed_dyn(only, depth + 1, mixed);
                }
                if self.output_unions {
                    self.enter(depth)?;
                    let idx = self.r.u32()?;
                    let order = self.program.canonical_order(members);
                    let written = *order.get(idx as usize).ok_or_else(|| {
                        format!(
                            "union member index {idx} is out of range (union has {} members)",
                            members.len()
                        )
                    })?;
                    let inner = self.read_typed_dyn(&members[written], depth + 1, mixed)?;
                    return Ok(Dyn::Member(written as u32, Box::new(inner)));
                }
                if self.r.peek_u8() == Some(dyn_tag::MEMBER) {
                    self.enter(depth)?;
                    let (idx, member) = self.read_member(members)?;
                    let inner = self.read_typed_dyn(member, depth + 1, mixed)?;
                    return Ok(Dyn::Member(idx, Box::new(inner)));
                }
                return self.read_dyn(depth);
            }
            _ => {}
        }
        self.enter(depth)?;
        if mixed && is_mixed_handle_bearing(self.program, ty) {
            match self.r.u8()? {
                VALUE_HANDLE => return self.read_handle(),
                VALUE_INLINE => {}
                other => {
                    return Err(format!(
                        "invalid mixed value discriminator {other} (expected 0 or 1)"
                    ));
                }
            }
        }
        self.read_typed_inline_entered(ty, depth, mixed)
    }

    /// Reads the inline body of `ty` (without an outer `VALUE_INLINE` byte),
    /// recursing into nested children using `mixed`.
    fn read_typed_inline_body(
        &mut self,
        ty: &Ty,
        depth: usize,
        mixed: bool,
    ) -> Result<Dyn<'a>, String> {
        match ty {
            Ty::Alias(_, body) => return self.read_typed_inline_body(body, depth, mixed),
            Ty::Optional(_) | Ty::Union(_) => return self.read_typed_dyn(ty, depth, mixed),
            Ty::Unknown | Ty::Interface(_) | Ty::AliasRef(_) => return self.read_dyn(depth),
            Ty::Erased | Ty::Projection(..) | Ty::TypeParam(_) => return Err(refuse_erased()),
            _ => {}
        }
        self.enter(depth)?;
        self.read_typed_inline_entered(ty, depth, mixed)
    }

    fn read_typed_inline_entered(
        &mut self,
        ty: &Ty,
        depth: usize,
        mixed: bool,
    ) -> Result<Dyn<'a>, String> {
        Ok(match ty {
            Ty::Int => Dyn::Int(self.r.i64()?),
            Ty::Float => Dyn::Float(self.r.f64()?),
            Ty::Bool => Dyn::Bool(self.r.bool()?),
            Ty::Null => Dyn::Null,
            Ty::Literal(Lit::Int(i)) => Dyn::Int(*i),
            Ty::Literal(Lit::Bool(b)) => Dyn::Bool(*b),
            Ty::Literal(Lit::Float(f)) => Dyn::Float(f.parse().unwrap_or(f64::NAN)),
            Ty::Literal(Lit::String(s)) => Dyn::Str(Text::Shared(Arc::clone(s))),
            Ty::Literal(Lit::Bigint(lit)) => {
                let (neg, limbs) = self.r.bigint()?;
                if !bigint_is_literal(lit, neg, &limbs) {
                    return Err(format!("expected the literal {lit}n, found another bigint"));
                }
                Dyn::Bigint(neg, limbs)
            }
            Ty::String => Dyn::Str(Text::Borrowed(self.r.str()?)),
            Ty::Bytes => Dyn::Bytes(self.r.blob()?),
            Ty::Bigint => {
                let (neg, limbs) = self.r.bigint()?;
                Dyn::Bigint(neg, limbs)
            }
            Ty::Class(id) => return self.read_class_dyn(*id, &[], depth, mixed),
            Ty::Generic(id, args) => return self.read_class_dyn(*id, args, depth, mixed),
            Ty::Opaque(id) => {
                if is_host_value_type(self.program, *id) {
                    Dyn::HostValue(self.read_host_value()?)
                } else {
                    self.read_object_handle(*id)?
                }
            }
            Ty::HostValue => Dyn::HostValue(self.read_host_value()?),
            Ty::Enum(id) => {
                let idx = self.r.u32()?;
                self.check_variant(*id, idx)?;
                Dyn::Enum(*id, idx)
            }
            Ty::EnumVariant(id, v) => {
                let idx = self.r.u32()?;
                if idx != *v {
                    return Err(format!(
                        "expected variant {v} of `{}`, found variant {idx}",
                        self.program.type_def(*id).qualified_name
                    ));
                }
                Dyn::Enum(*id, idx)
            }
            Ty::List(elem) => {
                let (n, cap) = self.r.count()?;
                let mut items = Vec::with_capacity(cap);
                for _ in 0..n {
                    items.push(self.read_typed_dyn(elem, depth + 1, mixed)?);
                }
                Dyn::List(items)
            }
            Ty::Map(kt, vt) => {
                let (n, cap) = self.r.count()?;
                let mut entries = Vec::with_capacity(cap / 2);
                for _ in 0..n {
                    let k = self.read_typed_dyn(kt, depth + 1, mixed)?;
                    let v = self.read_typed_dyn(vt, depth + 1, mixed)?;
                    entries.push((k, v));
                }
                Dyn::Map(entries)
            }
            Ty::Tuple(items) => {
                let mut values = Vec::with_capacity(items.len());
                for it in items {
                    values.push(self.read_typed_dyn(it, depth + 1, mixed)?);
                }
                Dyn::Tuple(values)
            }
            Ty::Function(fn_ty) => match self.r.u8()? {
                FUNCTION_ARG_HANDLE => {
                    self.read_typed_handle(ty, HKind::Function, "function value")?
                }
                FUNCTION_ARG_HOST => self.read_host_fn(Some(fn_ty))?,
                other => return Err(format!("invalid function argument kind {other}")),
            },
            Ty::Future(..) => self.read_typed_handle(ty, HKind::Future, "future")?,
            Ty::Type => Dyn::TypeVal(self.read_type_description()?),
            Ty::Never => return Err("no value has type `never`".to_string()),
            Ty::Unknown
            | Ty::Erased
            | Ty::Projection(..)
            | Ty::TypeParam(_)
            | Ty::Interface(_)
            | Ty::Optional(_)
            | Ty::Union(_)
            | Ty::Alias(..)
            | Ty::AliasRef(_) => unreachable!("handled before the typed form"),
        })
    }

    /// Reads an instance of listed type `id` (with type arguments `args`) in
    /// the typed (or mixed) form (depth already entered): a handle for an opaque
    /// class, tag 17 and a token for a host value, else the fields.
    fn read_class_dyn(
        &mut self,
        id: TypeId,
        args: &[Ty],
        depth: usize,
        mixed: bool,
    ) -> Result<Dyn<'a>, String> {
        if is_host_value_type(self.program, id) {
            return Ok(Dyn::HostValue(self.read_host_value()?));
        }
        let program = self.program;
        let def = program.type_def(id);
        match &def.kind {
            TypeKind::Opaque => self.read_object_handle(id),
            TypeKind::Class { fields } => {
                self.refuse_generic(id, args)?;
                let mut values = Vec::with_capacity(fields.len().min(self.r.remaining()));
                for f in fields {
                    let fty: Cow<'_, Ty> = if args.is_empty() {
                        Cow::Borrowed(&f.ty)
                    } else {
                        Cow::Owned(substitute(&f.ty, args))
                    };
                    let v = self
                        .read_typed_dyn(&fty, depth + 1, mixed)
                        .map_err(|e| format!("field `{}`: {e}", f.name))?;
                    values.push(v);
                }
                Ok(Dyn::Instance(id, args.to_vec(), values))
            }
            _ => Err(format!("`{}` is not a class", def.qualified_name)),
        }
    }

    /// Refuses an instance of a generic class read without its type
    /// arguments: compiled code reads them from the instance.
    fn refuse_generic(&self, id: TypeId, args: &[Ty]) -> Result<(), String> {
        let def = self.program.type_def(id);
        if def.type_params as usize == args.len() {
            return Ok(());
        }
        Err(format!(
            "`{}` is a generic class: an instance needs its type arguments, which only a \
             parameter of an instantiated type gives",
            def.qualified_name
        ))
    }

    // ------------------------------------------------------------------
    // Building (allocates; every value rooted before the next allocation)
    // ------------------------------------------------------------------

    /// Builds `d` on the heap as a value of declared type `ty`.
    fn build(&mut self, d: &Dyn<'a>, ty: &Ty, depth: usize) -> Result<Value, String> {
        if depth >= MAX_DEPTH {
            return Err(nested());
        }
        // A recursive alias: the value is checked against the alias itself
        // at every depth, a self-describing tag taken at its word.
        match ty {
            Ty::Alias(i, body) => {
                alias_tuple_check(self.program, d, *i, body)?;
                return self.build(d, body, depth);
            }
            Ty::AliasRef(i) => {
                let program = self.program;
                let body = program.alias_body(*i);
                alias_tuple_check(program, d, *i, body)?;
                // Read where `describe` says `unknown`: no level of its own.
                let (members, nullable) = flat_view(body);
                if matches!(d, Dyn::Null) && (nullable || members.is_empty()) {
                    return Ok(Value::NULL);
                }
                let member = match members {
                    [] => {
                        return Err(format!(
                            "expected a `{}` value, found {}",
                            program.alias_name(*i),
                            value_text(program, d)
                        ));
                    }
                    [only] => only,
                    _ => match pick_member(program, d, members, depth) {
                        Ok((m, _)) => m,
                        Err(e) => match closest_member(program, d, members, depth, &e) {
                            Some(m) => m,
                            None => {
                                return Err(format!(
                                    "not a `{}` value: {e}",
                                    program.alias_name(*i)
                                ));
                            }
                        },
                    },
                };
                return self.build(d, member, depth);
            }
            _ => {}
        }
        // A union value given with its member index into the flat members.
        if let Dyn::Member(idx, inner) = d {
            return match ty {
                Ty::Optional(_) | Ty::Union(_) => match flat_view(ty).0.get(*idx as usize) {
                    Some(member) => self.build(inner, member, depth + 1),
                    None => Err(format!("union member {idx} does not exist")),
                },
                _ => Err("a union member index where the type is not a union".to_string()),
            };
        }
        let program = self.program;
        let mismatch = |want: String| format!("expected {want}, found {}", value_text(program, d));
        match ty {
            Ty::Unknown => self.build_dynamic(d, depth),
            Ty::Interface(id) => self.build_interface(d, *id, depth),
            Ty::Erased | Ty::Projection(..) | Ty::TypeParam(_) => Err(refuse_erased()),
            Ty::Optional(_) | Ty::Union(_) => {
                let (members, nullable) = flat_view(ty);
                if matches!(d, Dyn::Null) && (nullable || members.is_empty()) {
                    return Ok(Value::NULL);
                }
                let member = match members {
                    [] => return Err(mismatch("null".to_string())),
                    [only] => only,
                    _ => match pick_member(program, d, members, depth) {
                        Ok((m, _)) => m,
                        Err(e) => closest_member(program, d, members, depth, &e).ok_or(e)?,
                    },
                };
                self.build(d, member, depth + 1)
            }
            Ty::Class(id) | Ty::Generic(id, _) if is_host_value_type(program, *id) => match d {
                Dyn::HostValue(idx) => self.make_host_value(*idx),
                _ => Err(mismatch("a host value".to_string())),
            },
            Ty::Opaque(id) if is_host_value_type(program, *id) => match d {
                Dyn::HostValue(idx) => self.make_host_value(*idx),
                _ => Err(mismatch("a host value".to_string())),
            },
            Ty::HostValue => match d {
                Dyn::HostValue(idx) => self.make_host_value(*idx),
                _ => Err(mismatch("a host value".to_string())),
            },
            Ty::Class(id) | Ty::Generic(id, _) => {
                let args: &[Ty] = match ty {
                    Ty::Generic(_, a) => a,
                    _ => &[],
                };
                match d {
                    Dyn::Handle(h, hk) if handle_matches_ty(program, hk, ty) => {
                        self.handle_value(*h)
                    }
                    Dyn::Instance(c, got_args, fields) if c == id => {
                        if !got_args.is_empty() && got_args.as_slice() != args {
                            return Err(mismatch(format!("`{}`", type_text(program, ty, 0))));
                        }
                        self.build_instance(*id, args, fields, depth)
                    }
                    // Conversion: a map with the class's field names.
                    Dyn::Map(entries) => self.build_instance_from_map(*id, args, entries, depth),
                    _ => Err(mismatch(format!("`{}`", type_text(program, ty, 0)))),
                }
            }
            Ty::Opaque(id) => match d {
                Dyn::Handle(h, HKind::Instance(c, _))
                    if matches!(program.type_def(*id).runtime,
                        RuntimeType::Class(k) if k.addr().as_ptr() as usize == *c) =>
                {
                    self.handle_value(*h)
                }
                _ => Err(mismatch(format!(
                    "`{}`",
                    program.type_def(*id).qualified_name
                ))),
            },
            Ty::List(elem) => match d {
                Dyn::Handle(h, hk) if handle_matches_ty(program, hk, ty) => self.handle_value(*h),
                Dyn::List(items) | Dyn::Tuple(items) => self.build_list(items, Some(elem), depth),
                _ => Err(mismatch(type_text(program, ty, 0))),
            },
            Ty::Tuple(types) => match d {
                Dyn::Handle(h, hk) if handle_matches_ty(program, hk, ty) => self.handle_value(*h),
                Dyn::List(items) | Dyn::Tuple(items) => self.build_tuple(items, Some(types), depth),
                _ => Err(mismatch(type_text(program, ty, 0))),
            },
            Ty::Map(kt, vt) => match d {
                Dyn::Handle(h, hk) if handle_matches_ty(program, hk, ty) => self.handle_value(*h),
                Dyn::Map(entries) => self.build_map(entries, Some((kt, vt)), depth),
                _ => Err(mismatch(type_text(program, ty, 0))),
            },
            // The common scalars directly (what `own_type_matches` then
            // `build_dynamic` would do, with the same message on a mismatch).
            Ty::Int => match d {
                Dyn::Int(i) => Ok(Value::int(*i)),
                _ => Err(mismatch(kind_text(program, ty))),
            },
            Ty::Bool => match d {
                Dyn::Bool(b) => Ok(Value::boolean(*b)),
                _ => Err(mismatch(kind_text(program, ty))),
            },
            Ty::String => match d {
                Dyn::Handle(h, HKind::String) => self.handle_value(*h),
                Dyn::Str(s) => Ok(self.w().alloc_string_val(s)),
                _ => Err(mismatch(kind_text(program, ty))),
            },
            Ty::Bytes => match d {
                Dyn::Handle(h, HKind::Bytes) => self.handle_value(*h),
                Dyn::Bytes(b) => Ok(self.w().alloc_bytes_val(b)),
                _ => Err(mismatch(kind_text(program, ty))),
            },
            Ty::Float => match d {
                Dyn::Float(f) => Ok(Value::float(*f)),
                Dyn::Int(i) => exact_float(*i)
                    .map(Value::float)
                    .ok_or_else(|| format!("the int {i} has no exact float")),
                _ => Err(mismatch("float".to_string())),
            },
            Ty::Bigint => match d {
                Dyn::Handle(h, HKind::BigInt) => self.handle_value(*h),
                Dyn::Bigint(neg, limbs) => Ok(self.alloc_bigint(*neg, limbs)),
                Dyn::Int(i) => Ok(self.alloc_bigint(*i < 0, &[i.unsigned_abs()])),
                _ => Err(mismatch("bigint".to_string())),
            },
            Ty::Literal(Lit::Bigint(lit)) => match d {
                Dyn::Bigint(neg, limbs) if bigint_is_literal(lit, *neg, limbs) => {
                    Ok(self.alloc_bigint(*neg, limbs))
                }
                Dyn::Int(i) if bigint_is_literal(lit, *i < 0, &[i.unsigned_abs()]) => {
                    Ok(self.alloc_bigint(*i < 0, &[i.unsigned_abs()]))
                }
                _ => Err(mismatch(format!("the literal {lit}n"))),
            },
            Ty::Enum(id) => match d {
                Dyn::Enum(e, idx) if e == id => self.enum_value(*id, *idx),
                Dyn::Str(name) => {
                    let idx = enum_by_name(program, *id, name)?;
                    self.enum_value(*id, idx)
                }
                _ => Err(mismatch(format!(
                    "`{}`",
                    program.type_def(*id).qualified_name
                ))),
            },
            Ty::EnumVariant(id, v) => match d {
                Dyn::Enum(e, idx) if e == id && idx == v => self.enum_value(*id, *idx),
                Dyn::Str(name) if enum_by_name(program, *id, name).ok() == Some(*v) => {
                    self.enum_value(*id, *v)
                }
                _ => Err(mismatch(type_text(program, ty, 0))),
            },
            Ty::Function(_) => match d {
                Dyn::Handle(h, HKind::Function) => self.handle_value(*h),
                Dyn::HostFn(..) => self.build_dynamic(d, depth),
                _ => Err(mismatch("a function".to_string())),
            },
            Ty::Future(..) => match d {
                Dyn::Handle(h, HKind::Future) => self.handle_value(*h),
                _ => Err(mismatch("future".to_string())),
            },
            Ty::Type => match d {
                Dyn::TypeVal(t) => self.type_value(t),
                _ => Err(mismatch("type".to_string())),
            },
            Ty::Never => Err("no value has type `never`".to_string()),
            _ if own_type_matches(program, d, ty) => self.build_dynamic(d, depth),
            _ => Err(mismatch(kind_text(program, ty))),
        }
    }

    /// Builds `d` with no declared type (its own type decides).
    fn build_dynamic(&mut self, d: &Dyn<'a>, depth: usize) -> Result<Value, String> {
        if depth >= MAX_DEPTH {
            return Err(nested());
        }
        Ok(match d {
            Dyn::Null => Value::NULL,
            Dyn::Bool(b) => Value::boolean(*b),
            Dyn::Int(i) => Value::int(*i),
            Dyn::Float(f) => Value::float(*f),
            Dyn::Str(s) => self.w().alloc_string_val(s),
            Dyn::Bytes(b) => self.w().alloc_bytes_val(b),
            Dyn::Bigint(neg, limbs) => self.alloc_bigint(*neg, limbs),
            Dyn::List(items) => self.build_list(items, None, depth)?,
            Dyn::Map(entries) => self.build_map(entries, None, depth)?,
            Dyn::Tuple(items) => self.build_tuple(items, None, depth)?,
            Dyn::Instance(id, args, fields) => self.build_instance(*id, args, fields, depth)?,
            Dyn::Enum(id, idx) => self.enum_value(*id, *idx)?,
            Dyn::Handle(id, _) => self.handle_value(*id)?,
            Dyn::Member(_, inner) => self.build_dynamic(inner, depth + 1)?,
            Dyn::HostFn(idx, fn_ty) => {
                if !self.host_fns {
                    return Err("a host function cannot be passed here".to_string());
                }
                let (id, made) = self.fns[*idx];
                if made {
                    return Err("a host function was used twice".to_string());
                }
                self.fns[*idx].1 = true;
                let call = self.call;
                let ref_mode = self.ref_mode;
                crate::hostfn::new_host_closure(self.cx, call, id, fn_ty, ref_mode)?
            }
            Dyn::HostValue(idx) => self.make_host_value(*idx)?,
            Dyn::TypeVal(t) => self.type_value(t)?,
        })
    }

    /// The value of a handle read earlier.
    fn handle_value(&self, id: u64) -> Result<Value, String> {
        self.handles
            .resolve(id, self.at)
            .map(|(v, _)| v)
            .ok_or_else(|| format!("handle {id:#x} was released while the call started"))
    }

    /// Makes the `baml.host.Value` object for token `idx` (once).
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
        // A token this call already made an object for (an earlier
        // argument, item, field or host function reply): the same object.
        // This occurrence stays not made, so it is given back to the host
        // at the end of the decode like any token not kept: one release per
        // occurrence, as before.
        if let Some(v) = self.handles.call_host_value(call, token) {
            return Ok(v);
        }
        self.tokens[idx].1 = true;
        hostvalue::set_host_value_class(class);
        let v = hostvalue::new_host_value_of(
            self.cx,
            class.addr().as_ptr().cast::<u8>().cast_const(),
            call,
            token,
        );
        let canonical = self.handles.remember_call_host_value(call, token, v);
        Ok(canonical)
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

    /// A run-time type object for `ty` (rooted by the caller), or `None`
    /// when `ty` is `unknown` or has no run-time form here.
    /// A self-describing value under an interface type: built as its own
    /// type, then checked to implement the interface (the runtime's `is`).
    #[allow(clippy::many_single_char_names)]
    fn build_interface(&mut self, d: &Dyn<'a>, id: TypeId, depth: usize) -> Result<Value, String> {
        let Some(realized) = self.program.realized(&Ty::Interface(id)) else {
            return Err(refuse_erased());
        };
        let v = self.build_dynamic(d, depth)?;
        let w = self.w();
        let mark = w.root_mark();
        let r = w.push_root(v);
        let t = w.alloc_type(None, realized);
        let v = w.get_root(r);
        // SAFETY: a live value and a fresh type object; the check reads both.
        let ok =
            unsafe { bex2_runtime::ops::is_type(w, v, t.addr().as_ptr().cast::<TypeObject>()) };
        let v = w.get_root(r);
        w.pop_roots_to(mark);
        if ok {
            Ok(v)
        } else {
            Err(format!(
                "a {} does not implement `{}`",
                d.kind(),
                self.program.type_def(id).qualified_name
            ))
        }
    }

    /// The run-time type object for `ty`, made once per call and type (a
    /// type object is immutable, so values of one type can share it). The
    /// caller roots the value as before; the cache keeps its own root.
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
        // SAFETY: a fresh type object.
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
            // SAFETY: the slot is in the decoder's boxed array, which lives
            // until `Drop` pops this root; nothing else on this worker
            // leaves an external root pushed between two of these pushes
            // (the heap's own pushes are popped before it returns).
            unsafe { w.push_external_value_root(slot) };
            self.types.keys.push(ty.clone());
        }
        Some(v)
    }

    fn build_instance(
        &mut self,
        id: TypeId,
        args: &[Ty],
        fields: &[Dyn<'a>],
        depth: usize,
    ) -> Result<Value, String> {
        let program = self.program;
        let def = program.type_def(id);
        let RuntimeType::Class(class) = def.runtime else {
            return Err("class without a run-time object".to_string());
        };
        self.refuse_generic(id, args)?;
        let descs = program.fields(id);
        if descs.len() != fields.len() {
            return Err(format!("`{}` field count mismatch", def.qualified_name));
        }
        let mark = self.w().root_mark();
        let r = (|| {
            // The type arguments, then the fields, on consecutive root
            // slots from `mark` (a nested build pops back to its own mark).
            for a in args {
                let v = self
                    .type_object(a)
                    .unwrap_or_else(|| self.unknown_type_value());
                self.w().push_root(v);
            }
            for (f, fv) in descs.iter().zip(fields) {
                let fty: Cow<'_, Ty> = if args.is_empty() {
                    Cow::Borrowed(&f.ty)
                } else {
                    Cow::Owned(substitute(&f.ty, args))
                };
                let v = self
                    .build(fv, &fty, depth + 1)
                    .map_err(|e| format!("field `{}`: {e}", f.name))?;
                self.w().push_root(v);
            }
            self.alloc_instance(class, mark, args.len(), descs.len())
        })();
        self.w().pop_roots_to(mark);
        r
    }

    /// The runtime's `unknown` type object as a value.
    fn unknown_type_value(&mut self) -> Value {
        let t = self.w().sentinels().unknown_type;
        // SAFETY: a permanent type object.
        unsafe { Value::object(TAG_OBJ_TYPE, t.cast::<Object>()) }
    }

    /// Allocates an instance of `class` from its type arguments and fields,
    /// rooted on `n_ta + n_fields` consecutive root slots from `start` (the
    /// type arguments first).
    fn alloc_instance(
        &mut self,
        class: ThinPtr<ClassObject>,
        start: usize,
        n_ta: usize,
        n_fields: usize,
    ) -> Result<Value, String> {
        // SAFETY: a valid class object of the program.
        let (want_ta, want_fields) = unsafe {
            let c = class.as_ref();
            (usize::from(*c.type_args()), usize::from(*c.field_count()))
        };
        if want_ta != n_ta || want_fields != n_fields {
            return Err(format!(
                "class shape mismatch ({want_ta} type arguments and {want_fields} fields expected)"
            ));
        }
        let top = self.w().root_mark();
        debug_assert_eq!(top, start + n_ta + n_fields);
        let buf = self.root_values(start, n_ta + n_fields);
        let (ta, fs) = buf.split_at(n_ta);
        // SAFETY: `alloc_instance` roots `ta` and `fs` across its allocation
        // and writes the slots of the fresh object (card-marking an old one).
        let inst = unsafe { self.w().alloc_instance(class, ta, fs) };
        self.scratch = buf;
        // SAFETY: a fresh instance.
        Ok(unsafe { instance_to_value(inst) })
    }

    /// Builds an instance of `id` from a map whose keys are its field names.
    /// A missing field that accepts `null` is read as `null`; a missing
    /// required field or an unknown key is refused.
    fn build_instance_from_map(
        &mut self,
        id: TypeId,
        args: &[Ty],
        entries: &[(Dyn<'a>, Dyn<'a>)],
        depth: usize,
    ) -> Result<Value, String> {
        let program = self.program;
        let def = program.type_def(id);
        let TypeKind::Class { fields } = &def.kind else {
            return Err(format!("a map cannot become a `{}`", def.qualified_name));
        };
        let RuntimeType::Class(class) = def.runtime else {
            return Err("class without a run-time object".to_string());
        };
        self.refuse_generic(id, args)?;
        map_keys_are_fields(entries, fields)
            .map_err(|k| format!("`{}` has no field `{k}`", def.qualified_name))?;
        let mark = self.w().root_mark();
        let r = (|| {
            for a in args {
                let v = self
                    .type_object(a)
                    .unwrap_or_else(|| self.unknown_type_value());
                self.w().push_root(v);
            }
            for f in fields {
                let fty = substitute(&f.ty, args);
                let found = entries
                    .iter()
                    .rev()
                    .find(|(k, _)| matches!(k, Dyn::Str(s) if *s == f.name));
                let v = match found {
                    Some((_, value)) => self
                        .build(value, &fty, depth + 1)
                        .map_err(|e| format!("field `{}`: {e}", f.name))?,
                    None if accepts_null(&fty) => Value::NULL,
                    None => return Err(format!("missing field `{}`", f.name)),
                };
                self.w().push_root(v);
            }
            self.alloc_instance(class, mark, args.len(), fields.len())
        })();
        self.w().pop_roots_to(mark);
        r
    }

    fn build_list(
        &mut self,
        items: &[Dyn<'a>],
        elem: Option<&Ty>,
        depth: usize,
    ) -> Result<Value, String> {
        let mark = self.w().root_mark();
        let r = (|| {
            let ty = match elem {
                Some(t) => self.type_object(t).map(|v| self.w().push_root(v)),
                None => None,
            };
            // The elements on consecutive root slots from `first`.
            let first = self.w().root_mark();
            for (i, item) in items.iter().enumerate() {
                let x = match elem {
                    Some(t) => self.build(item, t, depth + 1),
                    None => self.build_dynamic(item, depth + 1),
                }
                .map_err(|e| format!("[{i}]: {e}"))?;
                self.w().push_root(x);
            }
            let top = self.w().root_mark();
            debug_assert_eq!(top, first + items.len());
            let values = self.root_values(first, items.len());
            let w = self.w();
            let ty_ptr = match ty {
                Some(r) => type_ptr(w.get_root(r)),
                None => w.sentinels().unknown_type,
            };
            // One allocation of the whole list: the heap roots the type and
            // the elements across it and card-marks the storage if it is
            // old, instead of one locked `array_push` per element.
            let arr = w.alloc_array(ty_ptr, &values);
            self.scratch = values;
            // SAFETY: a fresh array object.
            Ok(unsafe { Value::object(TAG_OBJ_ARRAY, arr.cast::<Object>()) })
        })();
        self.w().pop_roots_to(mark);
        r
    }

    fn build_map(
        &mut self,
        entries: &[(Dyn<'a>, Dyn<'a>)],
        kv: Option<(&Ty, &Ty)>,
        depth: usize,
    ) -> Result<Value, String> {
        let mark = self.w().root_mark();
        let r = (|| {
            let (kt, vt) = match kv {
                Some((k, v)) => {
                    let kr = self.type_object(k).map(|x| self.w().push_root(x));
                    let vr = self.type_object(v).map(|x| self.w().push_root(x));
                    (kr, vr)
                }
                None => (None, None),
            };
            // Key and value of entry `i` on root slots `first + 2i` and
            // `first + 2i + 1`.
            let first = self.w().root_mark();
            for (i, (k, v)) in entries.iter().enumerate() {
                let key = match kv {
                    Some((t, _)) => self.build(k, t, depth + 1),
                    None => self.build_dynamic(k, depth + 1),
                }
                .map_err(|e| format!("map key {i}: {e}"))?;
                self.w().push_root(key);
                let val = match kv {
                    Some((_, t)) => self.build(v, t, depth + 1),
                    None => self.build_dynamic(v, depth + 1),
                }
                .map_err(|e| format!("map value {i}: {e}"))?;
                self.w().push_root(val);
            }
            let top = self.w().root_mark();
            debug_assert_eq!(top, first + 2 * entries.len());
            let w = self.w();
            let unknown = w.sentinels().unknown_type;
            let kp = kt.map_or(unknown, |r| type_ptr(w.get_root(r)));
            let vp = vt.map_or(unknown, |r| type_ptr(w.get_root(r)));
            let map = w.alloc_map_val(entries.len(), kp, vp);
            let r_map = w.push_root(map);
            for i in 0..entries.len() {
                let (rk, rv) = (first + 2 * i, first + 2 * i + 1);
                let (cur, k, v) = (w.get_root(r_map), w.get_root(rk), w.get_root(rv));
                // SAFETY: a live map; `map_set` roots its arguments while it
                // allocates and writes through the barrier.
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

    fn build_tuple(
        &mut self,
        items: &[Dyn<'a>],
        types: Option<&[Ty]>,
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
        let mark = self.w().root_mark();
        let r = (|| {
            let mut roots = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                let v = match types {
                    Some(t) => self.build(item, &t[i], depth + 1),
                    None => self.build_dynamic(item, depth + 1),
                }
                .map_err(|e| format!("tuple item {i}: {e}"))?;
                roots.push(self.w().push_root(v));
            }
            // Each slot's type, as compiled code gives a tuple it builds: the
            // declared item type, or, where the tuple arrived self-described
            // (or the declared type names nothing concrete), the item's own
            // run-time type. `reflect.Type.of_value` reads these.
            let mut slot_types = Vec::with_capacity(items.len());
            for (i, &rv) in roots.iter().enumerate() {
                let ty = match types.map(|t| &t[i]) {
                    Some(Ty::Unknown) => None,
                    Some(t) => match self.type_object(t) {
                        Some(tv) => Some(tv),
                        None => Some(self.type_of_value(rv)),
                    },
                    None => Some(self.type_of_value(rv)),
                };
                slot_types.push(ty.map(|tv| self.w().push_root(tv)));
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
            // `alloc_tuple_typed` roots the pairs while it allocates and
            // copies them into the fresh object.
            let tup = w.alloc_tuple(&elems);
            // SAFETY: a fresh tuple object.
            Ok(unsafe { Value::object(TAG_OBJ_TUPLE, tup.cast::<Object>()) })
        })();
        self.w().pop_roots_to(mark);
        r
    }

    /// The run-time type of rooted value `rv`, as a type object value
    /// (`reflect.Type.of_value`'s answer; `unknown` where it has none).
    fn type_of_value(&mut self, rv: usize) -> Value {
        let w = self.w();
        let v = w.get_root(rv);
        Worker::new(w).type_of_value(v)
    }
}

/// The type object behind a type value.
fn type_ptr(v: Value) -> ThinPtr<TypeObject> {
    // SAFETY: built by `type_object` (a type object value).
    unsafe { v.as_object().cast::<TypeObject>() }
}

/// What a handle's value is, including reified runtime type metadata for H8
/// invariance validation of generic classes, lists, maps, and tuples.
fn handle_kind_of(v: Value) -> HKind {
    // SAFETY: reads the header of a live value (the table roots it).
    match unsafe { value_layout(v) } {
        Some(
            ObjectLayout::Closure
            | ObjectLayout::BoundMethod
            | ObjectLayout::RawFunction
            | ObjectLayout::RealizedFunction
            | ObjectLayout::HostClosure,
        ) => HKind::Function,
        Some(ObjectLayout::Future) => HKind::Future,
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
        Some(ObjectLayout::Bytes) => HKind::Bytes,
        Some(ObjectLayout::String | ObjectLayout::SmallString | ObjectLayout::StringSlice) => {
            HKind::String
        }
        Some(ObjectLayout::BigInt) => HKind::BigInt,
        _ => HKind::Other,
    }
}

/// Exact-type invariance check for a handle of kind `hk` against declared type `ty` (H8).
fn handle_matches_ty(program: &Program, hk: &HKind, ty: &Ty) -> bool {
    match (hk, ty) {
        (HKind::Instance(c, args), Ty::Class(id)) => {
            *c == class_addr(program, *id) && args.is_empty()
        }
        (HKind::Instance(c, got_args), Ty::Generic(id, want_args)) => {
            *c == class_addr(program, *id)
                && got_args.len() == want_args.len()
                && got_args
                    .iter()
                    .zip(want_args)
                    .all(|(g, w)| program.realized(w).is_some_and(|rw| *g == rw))
        }
        (HKind::Instance(c, _), Ty::Opaque(id)) => *c == class_addr(program, *id),
        (HKind::List(got_elem), Ty::List(want_elem)) => {
            program.realized(want_elem).is_some_and(|w| *got_elem == w)
        }
        (HKind::Map(got_k, got_v), Ty::Map(want_k, want_v)) => {
            program.realized(want_k).is_some_and(|wk| *got_k == wk)
                && program.realized(want_v).is_some_and(|wv| *got_v == wv)
        }
        (HKind::Tuple(got_items), Ty::Tuple(want_items)) => {
            got_items.len() == want_items.len()
                && got_items
                    .iter()
                    .zip(want_items)
                    .all(|(g, w)| program.realized(w).is_some_and(|rw| *g == rw))
        }
        (HKind::Bytes, Ty::Bytes)
        | (HKind::String, Ty::String)
        | (HKind::BigInt, Ty::Bigint)
        | (HKind::Function, Ty::Function(_))
        | (HKind::Future, Ty::Future(..)) => true,
        _ => false,
    }
}

/// Whether a function type is exact: no type parameter, erased type,
/// function value or future anywhere in it (every host answer is checked
/// against it).
fn fn_ty_exact(f: &FnTy) -> bool {
    // A function type or a future inside is checked as a handle issued
    // under that type (or a host function made under it), so only type
    // parameters and erased types are left that cannot be checked.
    f.exact()
}

// ----------------------------------------------------------------------------
// The union rule (README "Union arguments"), on `Ty`
// ----------------------------------------------------------------------------

/// How a value's shape stands to a union member, best first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Rank {
    /// The value knows its type and the member is it.
    Identity,
    /// The member is the structural type of the value's shape (a list under `T[]`).
    Natural,
    /// The member cannot be judged here (`unknown`, an interface).
    Open,
    /// The member takes the value only by a conversion (int to float or
    /// bigint, string to enum variant, map to class).
    Conversion,
}

fn class_addr(program: &Program, id: TypeId) -> usize {
    match program.type_def(id).runtime {
        RuntimeType::Class(c) => c.addr().as_ptr() as usize,
        _ => 0,
    }
}

fn type_args_of(ty: &Ty) -> &[Ty] {
    match ty {
        Ty::Generic(_, a) => a,
        _ => &[],
    }
}

/// The rank of member `m` for value `d`, or `None` when the shape can never fit it.
#[allow(clippy::many_single_char_names)]
fn rank(program: &Program, d: &Dyn<'_>, m: &Ty, depth: usize) -> Option<Rank> {
    if depth > MAX_DEPTH {
        return None;
    }
    match m {
        Ty::Alias(i, body) => {
            return alias_tuple_check(program, d, *i, body)
                .ok()
                .and_then(|()| rank(program, d, body, depth + 1));
        }
        Ty::AliasRef(i) => {
            let body = program.alias_body(*i);
            return alias_tuple_check(program, d, *i, body)
                .ok()
                .and_then(|()| rank(program, d, body, depth + 1));
        }
        _ => {}
    }
    match (d, m) {
        (_, Ty::Unknown | Ty::Interface(_)) => Some(Rank::Open),
        (Dyn::Member(idx, inner), Ty::Optional(_) | Ty::Union(_)) => {
            let m = flat_view(m).0.get(*idx as usize)?;
            rank(program, inner, m, depth + 1)
        }
        (_, Ty::Optional(_) | Ty::Union(_)) => {
            let (members, nullable) = flat_view(m);
            if matches!(d, Dyn::Null) && (nullable || members.is_empty()) {
                return Some(Rank::Identity);
            }
            members
                .iter()
                .filter_map(|x| rank(program, d, x, depth + 1))
                .min()
        }
        (Dyn::HostValue(_), Ty::HostValue) => Some(Rank::Identity),
        (Dyn::TypeVal(_), Ty::Type) => Some(Rank::Identity),
        (Dyn::HostValue(_), Ty::Class(id) | Ty::Opaque(id)) if is_host_value_type(program, *id) => {
            Some(Rank::Identity)
        }
        (Dyn::Null, Ty::Null)
        | (Dyn::Bool(_), Ty::Bool | Ty::Literal(Lit::Bool(_)))
        | (Dyn::Int(_), Ty::Int | Ty::Literal(Lit::Int(_)))
        | (Dyn::Float(_), Ty::Float | Ty::Literal(Lit::Float(_)))
        | (Dyn::Str(_), Ty::String | Ty::Literal(Lit::String(_)))
        | (Dyn::Bytes(_), Ty::Bytes) => Some(Rank::Identity),
        (Dyn::Bigint(..), Ty::Bigint) => Some(Rank::Identity),
        (Dyn::Bigint(neg, limbs), Ty::Literal(Lit::Bigint(lit))) => {
            bigint_is_literal(lit, *neg, limbs).then_some(Rank::Identity)
        }
        (Dyn::Int(i), Ty::Literal(Lit::Bigint(lit))) => {
            bigint_is_literal(lit, *i < 0, &[i.unsigned_abs()]).then_some(Rank::Conversion)
        }
        (Dyn::Int(_), Ty::Bigint) => Some(Rank::Conversion),
        (Dyn::Int(i), Ty::Float) => exact_float(*i).map(|_| Rank::Conversion),
        (Dyn::Str(_), Ty::Enum(_) | Ty::EnumVariant(..)) => Some(Rank::Conversion),
        (Dyn::Enum(e, _), Ty::Enum(id)) if e == id => Some(Rank::Identity),
        (Dyn::Enum(e, i), Ty::EnumVariant(id, v)) if e == id && i == v => Some(Rank::Identity),
        (Dyn::Instance(c, args, _), Ty::Class(id) | Ty::Generic(id, _))
            if c == id && (args.is_empty() || args.as_slice() == type_args_of(m)) =>
        {
            Some(Rank::Identity)
        }
        (Dyn::List(_) | Dyn::Tuple(_), Ty::List(_)) => Some(Rank::Natural),
        (Dyn::List(items) | Dyn::Tuple(items), Ty::Tuple(ts)) if items.len() == ts.len() => {
            Some(Rank::Natural)
        }
        (Dyn::Map(_), Ty::Map(..)) => Some(Rank::Natural),
        (Dyn::Map(_), Ty::Class(_) | Ty::Generic(..)) => Some(Rank::Conversion),
        (Dyn::Handle(_, hk), _) if handle_matches_ty(program, hk, m) => match hk {
            HKind::Function => Some(Rank::Natural),
            _ => Some(Rank::Identity),
        },
        (Dyn::HostFn(..), Ty::Function(_)) => Some(Rank::Natural),
        _ => None,
    }
}

/// Maximum recursive matching steps performed for one top-level union pick so
/// deeply nested ambiguous map chains cannot blow up exponentially.
const UNION_MATCH_BUDGET: usize = 16_384;

enum MatchErr {
    Message(String),
    BudgetExceeded,
}

impl MatchErr {
    fn into_string(self) -> String {
        match self {
            Self::Message(s) => s,
            Self::BudgetExceeded => {
                "union matching exceeded work limit; the host names the member it means with tag 16"
                    .to_string()
            }
        }
    }
}

/// Whether `d` fits `ty` all the way down, without building anything, and
/// how many omitted fields it reads as `null` on the way (map to class
/// conversions). `Ok(None)`: it does not fit.
fn fits(
    program: &Program,
    d: &Dyn<'_>,
    ty: &Ty,
    depth: usize,
    budget: &mut usize,
) -> Result<Option<usize>, MatchErr> {
    if *budget == 0 {
        return Err(MatchErr::BudgetExceeded);
    }
    *budget -= 1;
    if depth >= MAX_DEPTH {
        return Ok(None);
    }
    match ty {
        Ty::Alias(i, body) => {
            if alias_tuple_check(program, d, *i, body).is_err() {
                return Ok(None);
            }
            return fits(program, d, body, depth + 1, budget);
        }
        Ty::AliasRef(i) => {
            let body = program.alias_body(*i);
            if alias_tuple_check(program, d, *i, body).is_err() {
                return Ok(None);
            }
            return fits(program, d, body, depth + 1, budget);
        }
        _ => {}
    }
    match (d, ty) {
        (_, Ty::Unknown | Ty::Interface(_)) => Ok(Some(0)),
        (_, Ty::Erased | Ty::Projection(..) | Ty::TypeParam(_)) => Ok(None),
        (Dyn::Member(idx, inner), Ty::Optional(_) | Ty::Union(_)) => {
            let Some(m) = flat_view(ty).0.get(*idx as usize) else {
                return Ok(None);
            };
            fits(program, inner, m, depth + 1, budget)
        }
        (_, Ty::Optional(_) | Ty::Union(_)) => {
            let (members, nullable) = flat_view(ty);
            if matches!(d, Dyn::Null) && (nullable || members.is_empty()) {
                return Ok(Some(0));
            }
            match members {
                [] => Ok(None),
                [only] => fits(program, d, only, depth + 1, budget),
                ms => match pick_member_bounded(program, d, ms, depth + 1, budget) {
                    Ok((_, o)) => Ok(Some(o)),
                    Err(MatchErr::BudgetExceeded) => Err(MatchErr::BudgetExceeded),
                    Err(MatchErr::Message(_)) => Ok(None),
                },
            }
        }
        (Dyn::Instance(c, args, fields), Ty::Class(id) | Ty::Generic(id, _))
            if c == id && (args.is_empty() || args.as_slice() == type_args_of(ty)) =>
        {
            let targs = type_args_of(ty);
            let mut total = 0;
            for (f, fd) in fields.iter().zip(program.fields(*c)) {
                let Some(n) = fits(program, f, &substitute(&fd.ty, targs), depth + 1, budget)?
                else {
                    return Ok(None);
                };
                total += n;
            }
            Ok(Some(total))
        }
        (Dyn::Map(entries), Ty::Class(id) | Ty::Generic(id, _)) => {
            if is_host_value_type(program, *id) {
                return Ok(None);
            }
            let def = program.type_def(*id);
            let TypeKind::Class { fields } = &def.kind else {
                return Ok(None);
            };
            let targs = type_args_of(ty);
            // The builder refuses these (generic classes without arguments).
            if def.type_params as usize != targs.len() {
                return Ok(None);
            }
            if map_keys_are_fields(entries, fields).is_err() {
                return Ok(None);
            }
            let mut omitted = 0;
            for f in fields {
                let fty = substitute(&f.ty, targs);
                match entries
                    .iter()
                    .rev()
                    .find(|(k, _)| matches!(k, Dyn::Str(s) if *s == f.name))
                {
                    Some((_, v)) => {
                        let Some(n) = fits(program, v, &fty, depth + 1, budget)? else {
                            return Ok(None);
                        };
                        omitted += n;
                    }
                    None if accepts_null(&fty) => omitted += 1,
                    None => return Ok(None),
                }
            }
            Ok(Some(omitted))
        }
        (Dyn::List(items) | Dyn::Tuple(items), Ty::List(elem)) => {
            let mut total = 0;
            for x in items {
                let Some(n) = fits(program, x, elem, depth + 1, budget)? else {
                    return Ok(None);
                };
                total += n;
            }
            Ok(Some(total))
        }
        (Dyn::List(items) | Dyn::Tuple(items), Ty::Tuple(types)) => {
            if items.len() != types.len() {
                return Ok(None);
            }
            let mut total = 0;
            for (x, t) in items.iter().zip(types) {
                let Some(n) = fits(program, x, t, depth + 1, budget)? else {
                    return Ok(None);
                };
                total += n;
            }
            Ok(Some(total))
        }
        (Dyn::Map(entries), Ty::Map(kt, vt)) => {
            let mut total = 0;
            for (k, v) in entries {
                let Some(kn) = fits(program, k, kt, depth + 1, budget)? else {
                    return Ok(None);
                };
                let Some(vn) = fits(program, v, vt, depth + 1, budget)? else {
                    return Ok(None);
                };
                total += kn + vn;
            }
            Ok(Some(total))
        }
        (Dyn::Int(i), Ty::Float) => Ok(exact_float(*i).map(|_| 0)),
        (Dyn::Int(_), Ty::Bigint) => Ok(Some(0)),
        (Dyn::Int(i), Ty::Literal(Lit::Bigint(lit))) => {
            Ok(bigint_is_literal(lit, *i < 0, &[i.unsigned_abs()]).then_some(0))
        }
        (Dyn::Str(name), Ty::Enum(id)) => Ok(enum_by_name(program, *id, name).ok().map(|_| 0)),
        (Dyn::Str(name), Ty::EnumVariant(id, v)) => {
            Ok((enum_by_name(program, *id, name).ok() == Some(*v)).then_some(0))
        }
        _ if own_type_matches(program, d, ty) => Ok(Some(0)),
        _ => Ok(None),
    }
}

/// Identifies the type a member gives the value, so two members that would
/// build the same value count as one (`null` under `int? | string?`).
fn planned(
    program: &Program,
    d: &Dyn<'_>,
    m: &Ty,
    depth: usize,
    budget: &mut usize,
) -> Result<String, MatchErr> {
    match m {
        Ty::Optional(_) | Ty::Union(_) if depth < MAX_DEPTH => {
            let (members, nullable) = flat_view(m);
            if matches!(d, Dyn::Null) && (nullable || members.is_empty()) {
                return Ok("null".to_string());
            }
            match members {
                [only] => planned(program, d, only, depth + 1, budget),
                ms => match pick_member_bounded(program, d, ms, depth + 1, budget) {
                    Ok((inner, _)) => planned(program, d, inner, depth + 1, budget),
                    Err(MatchErr::BudgetExceeded) => Err(MatchErr::BudgetExceeded),
                    Err(MatchErr::Message(_)) => Ok(format!("{m:?}")),
                },
            }
        }
        Ty::Null => Ok("null".to_string()),
        _ => Ok(format!("{m:?}")),
    }
}

/// Whether `m` is the value's natural type, the type its shape states: a
/// scalar's own type, a class or enum instance's own class, and for a list
/// (or a map's values) the union of its elements' natural types.
fn natural(program: &Program, d: &Dyn<'_>, m: &Ty, depth: usize) -> bool {
    if depth >= MAX_DEPTH {
        return false;
    }
    // No single value's natural type is an alias (a union).
    if matches!(m, Ty::Alias(..) | Ty::AliasRef(_)) {
        return false;
    }
    match (d, m) {
        (Dyn::Member(idx, inner), Ty::Optional(_) | Ty::Union(_)) => flat_view(m)
            .0
            .get(*idx as usize)
            .is_some_and(|m| natural(program, inner, m, depth + 1)),
        // No single value's natural type is a union.
        (_, Ty::Optional(_) | Ty::Union(_)) => false,
        (Dyn::List(items), Ty::List(elem)) => elements_natural(program, items.iter(), elem, depth),
        (Dyn::Tuple(items), Ty::Tuple(types)) => {
            items.len() == types.len()
                && items
                    .iter()
                    .zip(types)
                    .all(|(x, t)| natural(program, x, t, depth + 1))
        }
        (Dyn::Map(entries), Ty::Map(kt, vt)) => {
            entries
                .iter()
                .all(|(k, _)| natural(program, k, kt, depth + 1))
                && elements_natural(program, entries.iter().map(|(_, v)| v), vt, depth)
        }
        (
            Dyn::Bool(_)
            | Dyn::Int(_)
            | Dyn::Float(_)
            | Dyn::Str(_)
            | Dyn::Bytes(_)
            | Dyn::Bigint(..)
            | Dyn::Null,
            Ty::Bool | Ty::Int | Ty::Float | Ty::String | Ty::Bytes | Ty::Bigint | Ty::Null,
        )
        | (
            Dyn::Instance(..)
            | Dyn::Enum(..)
            | Dyn::Handle(..)
            | Dyn::HostFn(..)
            | Dyn::HostValue(_)
            | Dyn::TypeVal(_),
            _,
        ) => own_type_matches(program, d, m),
        _ => false,
    }
}

/// Whether element type `elem` is the union of the natural types of `items`.
/// Empty containers take what their siblings state; all of them empty
/// states nothing.
fn elements_natural<'x, 'a: 'x>(
    program: &Program,
    items: impl Iterator<Item = &'x Dyn<'a>> + Clone,
    elem: &Ty,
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
    if !matches!(elem, Ty::Optional(_) | Ty::Union(_)) {
        return items
            .filter(|x| !is_hole(x))
            .all(|x| natural(program, x, elem, depth + 1));
    }
    let (members, nullable) = flat_view(elem);
    let mut used = vec![false; members.len()];
    let mut saw_null = false;
    for x in items.filter(|x| !is_hole(x)) {
        if matches!(x, Dyn::Null) {
            saw_null = true;
            continue;
        }
        match members
            .iter()
            .position(|m| natural(program, x, m, depth + 1))
        {
            Some(i) => used[i] = true,
            None => return false,
        }
    }
    saw_null == nullable && used.iter().all(|&u| u)
}

/// The union rule of today's SDK: rank the members by how the value's shape
/// stands to them and take the best rank in which any member fits all the
/// way down. Within that rank, members that build the same type count as
/// one; among distinct types the value's natural type wins; then the member
/// that reads the fewest omitted fields as `null`; otherwise the value is
/// ambiguous and refused. Returns the member and its omissions.
fn pick_member<'m>(
    program: &Program,
    d: &Dyn<'_>,
    members: &'m [Ty],
    depth: usize,
) -> Result<(&'m Ty, usize), String> {
    let mut budget = UNION_MATCH_BUDGET;
    pick_member_bounded(program, d, members, depth, &mut budget).map_err(MatchErr::into_string)
}

fn pick_member_bounded<'m>(
    program: &Program,
    d: &Dyn<'_>,
    members: &'m [Ty],
    depth: usize,
    budget: &mut usize,
) -> Result<(&'m Ty, usize), MatchErr> {
    if depth >= MAX_DEPTH {
        return Err(MatchErr::Message(nested()));
    }
    let mut ranked: Vec<(Rank, usize, &Ty)> = members
        .iter()
        .enumerate()
        .filter_map(|(i, m)| rank(program, d, m, depth).map(|r| (r, i, m)))
        .collect();
    ranked.sort_by_key(|(r, i, _)| (*r, *i));
    let mut idx = 0;
    while idx < ranked.len() {
        let r = ranked[idx].0;
        let mut fit: Vec<(&Ty, usize)> = Vec::new();
        while idx < ranked.len() && ranked[idx].0 == r {
            let m = ranked[idx].2;
            idx += 1;
            if let Some(omitted) = fits(program, d, m, depth + 1, budget)? {
                fit.push((m, omitted));
            }
        }
        if fit.is_empty() {
            continue;
        }
        let mut distinct: Vec<(String, &Ty, usize)> = Vec::new();
        for &(m, omitted) in &fit {
            let key = planned(program, d, m, depth + 1, budget)?;
            if !distinct.iter().any(|(k, ..)| *k == key) {
                distinct.push((key, m, omitted));
            }
        }
        if let [(_, m, omitted)] = distinct.as_slice() {
            return Ok((m, *omitted));
        }
        if let Some((_, m, omitted)) = distinct
            .iter()
            .find(|(_, m, _)| natural(program, d, m, depth + 1))
        {
            return Ok((m, *omitted));
        }
        let fewest = distinct.iter().map(|(.., o)| *o).min().unwrap_or(0);
        let cheapest: Vec<_> = distinct.iter().filter(|(.., o)| *o == fewest).collect();
        if let [(_, m, omitted)] = cheapest.as_slice() {
            return Ok((m, *omitted));
        }
        return Err(MatchErr::Message(format!(
            "{} fits more than one of {}; the host names the member it means with tag 16 \
             (its index in this list, then the value in that member's typed form)",
            value_text(program, d),
            members
                .iter()
                .map(|m| type_text(program, m, 0))
                .collect::<Vec<_>>()
                .join(" | ")
        )));
    }
    Err(MatchErr::Message(format!(
        "a {} is not one of the union's members",
        d.kind()
    )))
}

/// When no member fits all the way down, the member whose shape the value
/// has (the best rank), so that building it reports the nested reason
/// (`[0]: a tuple is not a json value`) instead of "not one of the members".
/// `None` for an ambiguous value or one whose shape fits no member.
fn closest_member<'m>(
    program: &Program,
    d: &Dyn<'_>,
    members: &'m [Ty],
    depth: usize,
    why: &str,
) -> Option<&'m Ty> {
    if why.contains("fits more than one") || why.contains("work limit") {
        return None;
    }
    members
        .iter()
        .enumerate()
        .filter_map(|(i, m)| rank(program, d, m, depth).map(|r| (r, i, m)))
        .min_by_key(|(r, i, _)| (*r, *i))
        .map(|(_, _, m)| m)
}

/// A short description of a value (never the value itself).
fn value_text(program: &Program, d: &Dyn<'_>) -> String {
    match d {
        Dyn::List(items) => format!("list of length {}", items.len()),
        Dyn::Tuple(items) => format!("tuple of length {}", items.len()),
        Dyn::Map(entries) => format!("map of {} entries", entries.len()),
        Dyn::Instance(c, ..) | Dyn::Enum(c, _) => {
            format!("a `{}`", program.type_def(*c).qualified_name)
        }
        Dyn::Member(_, inner) => value_text(program, inner),
        other => other.kind().to_string(),
    }
}

/// A type in BAML syntax (`map<string, int>`, `(int, string)`, `Person?`).
pub fn type_text(program: &Program, ty: &Ty, depth: usize) -> String {
    if depth > 16 {
        return "...".to_string();
    }
    let t = |x: &Ty| type_text(program, x, depth + 1);
    let name = |id: TypeId| program.type_def(id).qualified_name.clone();
    match ty {
        Ty::Alias(i, _) | Ty::AliasRef(i) => program.alias_name(*i).to_string(),
        Ty::Null => "null".to_string(),
        Ty::Bool => "bool".to_string(),
        Ty::Int => "int".to_string(),
        Ty::Float => "float".to_string(),
        Ty::String => "string".to_string(),
        Ty::Bytes => "uint8array".to_string(),
        Ty::Bigint => "bigint".to_string(),
        Ty::Literal(Lit::Bigint(b)) => format!("{b}n"),
        Ty::Literal(Lit::Int(i)) => i.to_string(),
        Ty::Literal(Lit::Bool(b)) => b.to_string(),
        Ty::Literal(Lit::Float(f)) => f.clone(),
        Ty::Literal(Lit::String(s)) => format!("{s:?}"),
        Ty::Class(id) | Ty::Opaque(id) | Ty::Enum(id) | Ty::Interface(id) => name(*id),
        Ty::Generic(id, args) => format!(
            "{}<{}>",
            name(*id),
            args.iter().map(t).collect::<Vec<_>>().join(", ")
        ),
        Ty::EnumVariant(id, v) => {
            let vname = match &program.type_def(*id).kind {
                TypeKind::Enum { variants } => variants.get(*v as usize).cloned(),
                _ => None,
            };
            format!("{}.{}", name(*id), vname.unwrap_or_else(|| v.to_string()))
        }
        Ty::List(inner) => {
            let s = t(inner);
            if s.contains(' ') {
                format!("({s})[]")
            } else {
                format!("{s}[]")
            }
        }
        Ty::Map(k, v) => format!("map<{}, {}>", t(k), t(v)),
        Ty::Tuple(items) => format!("({})", items.iter().map(t).collect::<Vec<_>>().join(", ")),
        Ty::Optional(inner) => match &**inner {
            Ty::Union(ms) => format!("({})?", ms.iter().map(t).collect::<Vec<_>>().join(" | ")),
            other => format!("{}?", t(other)),
        },
        Ty::Union(ms) => format!("({})", ms.iter().map(t).collect::<Vec<_>>().join(" | ")),
        Ty::Function(_) => "a function".to_string(),
        Ty::Future(..) => "future".to_string(),
        Ty::HostValue => "root.host.Value".to_string(),
        Ty::Unknown => "unknown".to_string(),
        Ty::Never => "never".to_string(),
        Ty::Erased | Ty::Projection(..) | Ty::TypeParam(_) => "erased".to_string(),
        Ty::Type => "type".to_string(),
    }
}

fn kind_text(program: &Program, ty: &Ty) -> String {
    match ty {
        Ty::Literal(Lit::Bigint(b)) => format!("the literal {b}n"),
        Ty::Literal(_) => "a literal value".to_string(),
        Ty::List(_) => "list".to_string(),
        other => type_text(program, other, 0),
    }
}

/// Whether a type accepts `null`.
fn accepts_null(ty: &Ty) -> bool {
    match ty {
        Ty::Alias(_, body) => accepts_null(body),
        // Checked when the value is built.
        Ty::AliasRef(_) => true,
        _ => matches!(ty, Ty::Null | Ty::Optional(_) | Ty::Unknown),
    }
}

/// A self-describing tag is taken at its word: a tuple (tag 9) is not a
/// value of a recursive alias that has no tuple member (`json`'s lists are
/// lists).
fn alias_tuple_check(program: &Program, d: &Dyn<'_>, i: u32, body: &Ty) -> Result<(), String> {
    if matches!(d, Dyn::Tuple(_)) && !flat_view(body).0.iter().any(|m| matches!(m, Ty::Tuple(_))) {
        return Err(format!(
            "a tuple is not a `{}` value (a list is sent as a list, tag 7)",
            program.alias_name(i)
        ));
    }
    Ok(())
}

/// Every key of a map that should become a class is a string naming a field.
fn map_keys_are_fields(
    entries: &[(Dyn<'_>, Dyn<'_>)],
    fields: &[crate::program::Field],
) -> Result<(), String> {
    for (k, _) in entries {
        let Dyn::Str(name) = k else {
            return Err(format!("<{}>", k.kind()));
        };
        if !fields.iter().any(|f| f.name == **name) {
            return Err(name.to_string());
        }
    }
    Ok(())
}

/// The index of the variant of enum `id` named `name`.
fn enum_by_name(program: &Program, id: TypeId, name: &str) -> Result<u32, String> {
    let def = program.type_def(id);
    let TypeKind::Enum { variants } = &def.kind else {
        return Err(format!("`{}` is not an enum", def.qualified_name));
    };
    variants
        .iter()
        .position(|v| v == name)
        .map(|i| i as u32)
        .ok_or_else(|| format!("`{}` has no variant `{name}`", def.qualified_name))
}

/// Whether `d`'s own type is exactly `ty` (for literals, also the same value).
fn own_type_matches(program: &Program, d: &Dyn<'_>, ty: &Ty) -> bool {
    match (d, ty) {
        (Dyn::Bigint(neg, limbs), Ty::Literal(Lit::Bigint(lit))) => {
            bigint_is_literal(lit, *neg, limbs)
        }
        (Dyn::Null, Ty::Null)
        | (Dyn::Bool(_), Ty::Bool)
        | (Dyn::Int(_), Ty::Int)
        | (Dyn::Float(_), Ty::Float)
        | (Dyn::Str(_), Ty::String)
        | (Dyn::Bytes(_), Ty::Bytes)
        | (Dyn::Bigint(..), Ty::Bigint)
        | (Dyn::List(_), Ty::List(_))
        | (Dyn::Map(_), Ty::Map(..)) => true,
        (Dyn::Tuple(items), Ty::Tuple(ts)) => items.len() == ts.len(),
        (Dyn::Bool(b), Ty::Literal(Lit::Bool(l))) => b == l,
        (Dyn::Int(i), Ty::Literal(Lit::Int(l))) => i == l,
        (Dyn::Float(f), Ty::Literal(Lit::Float(l))) => {
            l.parse::<f64>().is_ok_and(|l| l.to_bits() == f.to_bits())
        }
        (Dyn::Str(s), Ty::Literal(Lit::String(l))) => **s == **l,
        (Dyn::Instance(c, args, _), Ty::Class(id) | Ty::Generic(id, _)) => {
            c == id && (args.is_empty() || args.as_slice() == type_args_of(ty))
        }
        (Dyn::Enum(e, _), Ty::Enum(id)) => e == id,
        (Dyn::Enum(e, i), Ty::EnumVariant(id, v)) => e == id && i == v,
        (Dyn::Handle(_, hk), _) => handle_matches_ty(program, hk, ty),
        (Dyn::HostFn(..), Ty::Function(_))
        | (Dyn::HostValue(_), Ty::HostValue)
        | (Dyn::TypeVal(_), Ty::Type) => true,
        (Dyn::HostValue(_), Ty::Class(id) | Ty::Opaque(id)) => is_host_value_type(program, *id),
        _ => false,
    }
}

/// An int as a float, when the float is exactly that int: `2^53 + 1` has
/// none, so it is refused rather than rounded.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn exact_float(i: i64) -> Option<f64> {
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    let f = i as f64;
    ((-LIMIT..LIMIT).contains(&f) && f as i64 == i).then_some(f)
}

/// Two's complement limbs (little-endian) of the bigint `(neg, magnitude)`.
fn twos_complement(neg: bool, mag: &[u64]) -> Vec<u64> {
    let mut l = mag.to_vec();
    while l.last() == Some(&0) {
        l.pop();
    }
    if l.is_empty() {
        return vec![0];
    }
    if l.last().is_some_and(|top| top >> 63 != 0) {
        l.push(0);
    }
    if neg {
        let mut carry = 1u64;
        for x in &mut l {
            let (v, c) = (!*x).overflowing_add(carry);
            *x = v;
            carry = u64::from(c);
        }
    }
    l
}

/// `(negative, magnitude limbs)` of a decimal literal (`"-12"`, `"5"`).
pub fn parse_decimal(s: &str) -> Option<(bool, Vec<u64>)> {
    let (neg, digits) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut limbs: Vec<u64> = vec![0];
    for b in digits.bytes() {
        let mut carry = u128::from(b - b'0');
        for l in &mut limbs {
            let v = u128::from(*l) * 10 + carry;
            *l = v as u64;
            carry = v >> 64;
        }
        if carry != 0 {
            limbs.push(carry as u64);
        }
    }
    while limbs.last() == Some(&0) {
        limbs.pop();
    }
    Some((neg && !limbs.is_empty(), limbs))
}

/// Whether the bigint `(neg, magnitude)` is the value of decimal literal `lit`.
pub fn bigint_is_literal(lit: &str, neg: bool, mag: &[u64]) -> bool {
    let Some((lneg, lmag)) = parse_decimal(lit) else {
        return false;
    };
    let mut m = mag.to_vec();
    while m.last() == Some(&0) {
        m.pop();
    }
    let neg = neg && !m.is_empty();
    lneg == neg && lmag == m
}

/// The type object pointer of a class, as the runtime compares it.
#[allow(dead_code)]
fn class_ptr(v: Value) -> usize {
    value_as_raw_ptr(v) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_literals_parse_and_compare() {
        assert_eq!(parse_decimal("0"), Some((false, vec![])));
        assert_eq!(parse_decimal("-5"), Some((true, vec![5])));
        assert_eq!(
            parse_decimal("18446744073709551616"),
            Some((false, vec![0, 1]))
        );
        assert!(bigint_is_literal("5", false, &[5, 0]));
        assert!(!bigint_is_literal("5", true, &[5]));
        assert!(bigint_is_literal("-0", false, &[]));
        assert!(parse_decimal("1x").is_none());
    }

    #[test]
    fn twos_complement_limbs() {
        assert_eq!(twos_complement(false, &[]), vec![0]);
        assert_eq!(twos_complement(false, &[5]), vec![5]);
        assert_eq!(twos_complement(true, &[1]), vec![u64::MAX]);
        assert_eq!(twos_complement(false, &[1 << 63]), vec![1 << 63, 0]);
        assert_eq!(twos_complement(true, &[1 << 63]), vec![1 << 63, u64::MAX]);
    }

    #[test]
    fn exact_floats_only() {
        assert_eq!(exact_float(3), Some(3.0));
        assert_eq!(exact_float((1 << 53) + 1), None);
        assert_eq!(exact_float(i64::MAX), None);
    }
}
